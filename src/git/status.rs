use color_eyre::Result;
use git2::{
    Delta, Diff, DiffFile, DiffFindOptions, DiffOptions, ErrorCode, Oid, Patch, Repository,
};

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: String,
    /// Where the file was, if it was renamed
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStatus {
    Staged(ChangeKind),
    Unstaged(ChangeKind),
    Conflict,
    Untracked,
    /// Changed by the commit being viewed
    Committed(ChangeKind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn sort_key(&self) -> u8 {
        match self {
            FileStatus::Conflict => 0,
            FileStatus::Unstaged(_) => 1,
            FileStatus::Staged(_) => 2,
            FileStatus::Untracked => 3,
            FileStatus::Committed(_) => 4,
        }
    }

    pub fn short_label(&self) -> &str {
        match self {
            FileStatus::Staged(k) | FileStatus::Unstaged(k) | FileStatus::Committed(k) => match k {
                ChangeKind::Modified => "M",
                ChangeKind::Added => "A",
                ChangeKind::Deleted => "D",
                ChangeKind::Renamed => "R",
            },
            FileStatus::Conflict => "C",
            FileStatus::Untracked => "?",
        }
    }

    pub fn section_name(&self) -> &str {
        match self {
            FileStatus::Conflict => "Merge Conflicts",
            FileStatus::Unstaged(_) => "Changes",
            FileStatus::Untracked => "Untracked",
            FileStatus::Staged(_) => "Staged Changes",
            FileStatus::Committed(_) => "Commit",
        }
    }
}

/// Finding renames compares each deleted file with each new one, at every
/// refresh. Git also stops looking when there are very many.
const MAX_RENAME_PAIRS: usize = 10_000;

/// Every file in the index, sorted by path. Submodules are left out.
pub fn tracked_files(repo: &Repository) -> Result<Vec<String>> {
    const SUBMODULE: u32 = 0o160000;
    let mut index = repo.index()?;
    index.read(false)?;
    let mut files: Vec<String> = index
        .iter()
        .filter(|e| e.mode != SUBMODULE)
        .map(|e| String::from_utf8_lossy(&e.path).into_owned())
        .collect();
    files.dedup(); // a conflicted file has up to three entries
    Ok(files)
}

/// The uncommitted changes. A file can be both staged and changed after that.
pub fn get_file_statuses(repo: &Repository) -> Result<Vec<FileEntry>> {
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree()?),
        // Before the first commit
        Err(e) if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(e) => return Err(e.into()),
    };
    let unstaged = repo.diff_index_to_workdir(None, Some(&mut diff_options()))?;
    let staged = repo.diff_tree_to_index(head.as_ref(), None, Some(&mut diff_options()))?;
    let mut entries = changed_files(unstaged, FileStatus::Unstaged)?;
    entries.extend(changed_files(staged, FileStatus::Staged)?);
    entries.sort_by(|a, b| {
        a.status
            .sort_key()
            .cmp(&b.status.sort_key())
            .then(a.path.cmp(&b.path))
    });
    // A conflict is in both diffs
    entries.dedup_by(|a, b| a.path == b.path && a.status == b.status);
    Ok(entries)
}

/// The files a commit changed, compared to its first parent.
pub fn get_commit_files(repo: &Repository, commit: Oid) -> Result<Vec<FileEntry>> {
    let commit = repo.find_commit(commit)?;
    let parent = commit.parent(0).ok().map(|p| p.tree()).transpose()?;
    let tree = commit.tree()?;
    let diff = repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut diff_options()))?;
    changed_files(diff, FileStatus::Committed)
}

fn diff_options() -> DiffOptions {
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_typechange(true);
    options
}

fn changed_files(mut diff: Diff, status: fn(ChangeKind) -> FileStatus) -> Result<Vec<FileEntry>> {
    let count = |kinds: &[Delta]| {
        diff.deltas()
            .filter(|d| kinds.contains(&d.status()))
            .count()
    };
    let pairs = count(&[Delta::Deleted]) * count(&[Delta::Added, Delta::Untracked]);
    if pairs <= MAX_RENAME_PAIRS {
        let mut find = DiffFindOptions::new();
        diff.find_similar(Some(find.renames(true).for_untracked(true)))?;
    }
    let path = |file: DiffFile| Some(String::from_utf8_lossy(file.path_bytes()?).into_owned());
    let mut entries = Vec::new();
    for (i, delta) in diff.deltas().enumerate() {
        let old_path = path(delta.old_file());
        let Some(path) = path(delta.new_file()).or(old_path.clone()) else {
            continue;
        };
        // Not of new files that git doesn't know: there can be very many to read
        let is_known = delta.status() != Delta::Untracked;
        let patch = is_known.then(|| Patch::from_diff(&diff, i).ok().flatten());
        let lines = patch.flatten().and_then(|p| p.line_stats().ok());
        let (_, insertions, deletions) = lines.unwrap_or_default();
        entries.push(FileEntry {
            path,
            old_path: old_path.filter(|_| delta.status() == Delta::Renamed),
            status: match delta.status() {
                Delta::Conflicted => FileStatus::Conflict,
                Delta::Untracked => FileStatus::Untracked,
                Delta::Added => status(ChangeKind::Added),
                Delta::Deleted => status(ChangeKind::Deleted),
                Delta::Renamed => status(ChangeKind::Renamed),
                _ => status(ChangeKind::Modified),
            },
            insertions,
            deletions,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    // ── Pure function tests ──

    #[test]
    fn test_sort_key_ordering() {
        assert!(
            FileStatus::Conflict.sort_key() < FileStatus::Unstaged(ChangeKind::Modified).sort_key()
        );
        assert!(
            FileStatus::Unstaged(ChangeKind::Modified).sort_key()
                < FileStatus::Staged(ChangeKind::Modified).sort_key()
        );
        assert!(
            FileStatus::Staged(ChangeKind::Modified).sort_key() < FileStatus::Untracked.sort_key()
        );
    }

    #[test]
    fn test_short_label_all_variants() {
        assert_eq!(FileStatus::Staged(ChangeKind::Modified).short_label(), "M");
        assert_eq!(FileStatus::Unstaged(ChangeKind::Added).short_label(), "A");
        assert_eq!(FileStatus::Staged(ChangeKind::Deleted).short_label(), "D");
        assert_eq!(FileStatus::Unstaged(ChangeKind::Renamed).short_label(), "R");
        assert_eq!(FileStatus::Untracked.short_label(), "?");
        assert_eq!(FileStatus::Conflict.short_label(), "C");
    }

    #[test]
    fn test_section_name_all_variants() {
        assert_eq!(FileStatus::Conflict.section_name(), "Merge Conflicts");
        assert_eq!(
            FileStatus::Unstaged(ChangeKind::Modified).section_name(),
            "Changes"
        );
        assert_eq!(FileStatus::Untracked.section_name(), "Untracked");
        assert_eq!(
            FileStatus::Staged(ChangeKind::Added).section_name(),
            "Staged Changes"
        );
    }

    // ── Repo-based tests ──

    #[test]
    fn test_statuses_untracked() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("new.txt", "untracked\n");
        let entries = get_file_statuses(&tr.repo).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "new.txt");
        assert_eq!(entries[0].status, FileStatus::Untracked);
    }

    #[test]
    fn test_statuses_staged_new() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("new.txt", "staged\n");
        let mut index = tr.repo.index().unwrap();
        index.add_path(std::path::Path::new("new.txt")).unwrap();
        index.write().unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        let staged: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.status, FileStatus::Staged(ChangeKind::Added)))
            .collect();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, "new.txt");
    }

    #[test]
    fn test_statuses_staged_modified() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "modified\n");
        let mut index = tr.repo.index().unwrap();
        index.add_path(std::path::Path::new("hello.txt")).unwrap();
        index.write().unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        let staged: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.status, FileStatus::Staged(ChangeKind::Modified)))
            .collect();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, "hello.txt");
    }

    #[test]
    fn test_statuses_unstaged_modified() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "changed\n");
        let entries = get_file_statuses(&tr.repo).unwrap();
        let unstaged: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.status, FileStatus::Unstaged(ChangeKind::Modified)))
            .collect();
        assert_eq!(unstaged.len(), 1);
        assert_eq!(unstaged[0].path, "hello.txt");
    }

    #[test]
    fn test_statuses_both_staged_and_unstaged() {
        let tr = TestRepo::with_initial_commit();
        // Stage a modification
        tr.write_file("hello.txt", "staged version\n");
        let mut index = tr.repo.index().unwrap();
        index.add_path(std::path::Path::new("hello.txt")).unwrap();
        index.write().unwrap();
        // Then modify the workdir again
        tr.write_file("hello.txt", "unstaged version\n");
        let entries = get_file_statuses(&tr.repo).unwrap();
        let hello_entries: Vec<_> = entries.iter().filter(|e| e.path == "hello.txt").collect();
        assert_eq!(hello_entries.len(), 2);
        assert!(hello_entries
            .iter()
            .any(|e| matches!(e.status, FileStatus::Staged(ChangeKind::Modified))));
        assert!(hello_entries
            .iter()
            .any(|e| matches!(e.status, FileStatus::Unstaged(ChangeKind::Modified))));
    }

    #[test]
    fn test_statuses_deleted() {
        let tr = TestRepo::with_initial_commit();
        std::fs::remove_file(tr.workdir().join("hello.txt")).unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        let deleted: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.status, FileStatus::Unstaged(ChangeKind::Deleted)))
            .collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].path, "hello.txt");
    }

    #[test]
    fn test_statuses_sorted() {
        let tr = TestRepo::with_initial_commit();
        // Create untracked file
        tr.write_file("zzz.txt", "untracked\n");
        // Create unstaged modification
        tr.write_file("hello.txt", "changed\n");
        // Create staged new file
        tr.write_file("aaa.txt", "staged\n");
        let mut index = tr.repo.index().unwrap();
        index.add_path(std::path::Path::new("aaa.txt")).unwrap();
        index.write().unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        // Order: unstaged (hello.txt), untracked (zzz.txt), staged (aaa.txt)
        assert!(entries[0].status.sort_key() <= entries[1].status.sort_key());
        assert!(entries[1].status.sort_key() <= entries[2].status.sort_key());
    }

    #[test]
    fn test_statuses_diff_stats() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("hello.txt", "hello\nnew line\n");
        let entries = get_file_statuses(&tr.repo).unwrap();
        let entry = entries.iter().find(|e| e.path == "hello.txt").unwrap();
        assert_eq!(entry.insertions, 1);
        assert_eq!(entry.deletions, 0);
    }

    #[cfg(unix)]
    #[test]
    fn test_statuses_file_replaced_by_symlink() {
        let tr = TestRepo::with_initial_commit();
        let path = tr.workdir().join("hello.txt");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("missing-target", &path).unwrap();

        let entries = get_file_statuses(&tr.repo).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "hello.txt");
        assert_eq!(
            entries[0].status,
            FileStatus::Unstaged(ChangeKind::Modified)
        );
        // Like git, show the link itself rather than what it points to
        let (old, new) = crate::git::diff::get_diff_content(
            &tr.repo,
            "hello.txt",
            None,
            crate::git::DiffSource::WorkingTree,
        )
        .unwrap();
        assert_eq!((old.as_str(), new.as_str()), ("hello\n", "missing-target"));

        let mut index = tr.repo.index().unwrap();
        index.add_path(std::path::Path::new("hello.txt")).unwrap();
        index.write().unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, FileStatus::Staged(ChangeKind::Modified));
    }

    #[test]
    fn test_renamed_files_are_compared_with_their_old_version() {
        let tr = TestRepo::with_initial_commit();
        let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
        tr.add_and_commit("old.rs", &text, "add");
        let moved = |status| {
            let entries = get_file_statuses(&tr.repo).unwrap();
            assert_eq!(entries.len(), 1, "{entries:?}");
            let e = &entries[0];
            assert_eq!((e.path.as_str(), &e.status), ("src/new.rs", &status));
            assert_eq!(e.old_path.as_deref(), Some("old.rs"));
            assert_eq!((e.insertions, e.deletions), (1, 1));
        };

        // Agents often move a file without telling git
        std::fs::remove_file(tr.workdir().join("old.rs")).unwrap();
        tr.write_file("src/new.rs", &text.replace("line 7", "changed"));
        moved(FileStatus::Unstaged(ChangeKind::Renamed));
        tr.stage_all();
        moved(FileStatus::Staged(ChangeKind::Renamed));
    }

    #[cfg(unix)]
    #[test]
    fn test_file_names_in_other_encodings_are_not_blank() {
        use std::os::unix::ffi::OsStrExt;
        let tr = TestRepo::with_initial_commit();
        let name = std::ffi::OsStr::from_bytes(b"f\xf6r.txt");
        std::fs::write(tr.workdir().join(name), "x\n").unwrap();
        let entries = get_file_statuses(&tr.repo).unwrap();
        assert_eq!(entries[0].path, "f\u{fffd}r.txt");
        let source = crate::git::DiffSource::WorkingTree;
        let diff = crate::git::diff::get_diff_content(&tr.repo, &entries[0].path, None, source);
        assert!(diff.is_err(), "an error, not an empty file");
    }

    #[test]
    fn test_get_commit_files() {
        let tr = TestRepo::with_initial_commit();
        let head = || tr.repo.head().unwrap().target().unwrap();
        let files = |commit| {
            let files = get_commit_files(&tr.repo, commit).unwrap();
            let describe = |f: &FileEntry| {
                let label = f.status.short_label();
                format!("{label} {} +{} -{}", f.path, f.insertions, f.deletions)
            };
            files.iter().map(describe).collect::<Vec<_>>()
        };
        assert_eq!(files(head()), ["A hello.txt +1 -0"], "no parent");

        tr.add_and_commit("src/new.rs", "a\nb\n", "add");
        assert_eq!(files(head()), ["A src/new.rs +2 -0"]);
        tr.add_and_commit("src/new.rs", "a\nc\nd\n", "edit");
        assert_eq!(files(head()), ["M src/new.rs +2 -1"]);

        let mut index = tr.repo.index().unwrap();
        index
            .remove_path(std::path::Path::new("src/new.rs"))
            .unwrap();
        index.write().unwrap();
        let tree = tr.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = tr.repo.signature().unwrap();
        let parent = tr.repo.find_commit(head()).unwrap();
        tr.repo
            .commit(Some("HEAD"), &sig, &sig, "delete", &tree, &[&parent])
            .unwrap();
        assert_eq!(files(head()), ["D src/new.rs +0 -3"]);
    }
}
