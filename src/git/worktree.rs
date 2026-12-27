use color_eyre::{eyre::WrapErr, Result};
use git2::Repository;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct WorktreeEntry {
    /// Directory name of the worktree
    pub name: String,
    pub path: PathBuf,
    /// Branch checked out in the worktree
    pub branch: String,
    /// Whether this is the worktree the viewer is showing
    pub is_current: bool,
}

/// List the main worktree (unless the repository is bare) followed by every
/// linked worktree whose directory still exists.
pub fn list_worktrees(repo: &Repository) -> Result<Vec<WorktreeEntry>> {
    let common_dir = common_dir(repo)?;
    let common = Repository::open(&common_dir)
        .wrap_err_with(|| format!("open common dir {}", common_dir.display()))?;
    let current = repo.workdir().map(canonical);

    let mut paths = Vec::new();
    if let Some(main) = common.workdir() {
        paths.push(main.to_path_buf());
    }
    for name in common.worktrees()?.iter().flatten() {
        let wt = common
            .find_worktree(name)
            .wrap_err_with(|| format!("find worktree {name}"))?;
        // Prunable worktrees (directory removed) have nothing to show
        if wt.validate().is_ok() {
            paths.push(wt.path().to_path_buf());
        }
    }

    Ok(paths
        .into_iter()
        .map(|path| {
            let branch = Repository::open(&path)
                .map(|r| super::head_name(&r))
                .unwrap_or_else(|_| "(unreadable)".into());
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let is_current = current.as_deref() == Some(canonical(&path).as_path());
            WorktreeEntry {
                name,
                path,
                branch,
                is_current,
            }
        })
        .collect())
}

/// The `.git` directory shared by all worktrees. git2 0.19 has no
/// `Repository::commondir`, so read the `commondir` file git writes into each
/// linked worktree's gitdir (a path relative to that gitdir).
fn common_dir(repo: &Repository) -> Result<PathBuf> {
    let gitdir = repo.path();
    if !repo.is_worktree() {
        return Ok(gitdir.to_path_buf());
    }
    let file = gitdir.join("commondir");
    let rel =
        std::fs::read_to_string(&file).wrap_err_with(|| format!("read {}", file.display()))?;
    Ok(gitdir.join(rel.trim()))
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    #[test]
    fn test_single_worktree() {
        let tr = TestRepo::with_initial_commit();
        let entries = list_worktrees(&tr.repo).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_current);
    }

    #[test]
    fn test_lists_main_then_linked() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, wt_path) = tr.add_worktree("feature-wt");

        let entries = list_worktrees(&tr.repo).unwrap();

        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_current, "main worktree is the one opened");
        assert_eq!(entries[1].name, "feature-wt");
        assert_eq!(entries[1].branch, "feature-wt");
        assert_eq!(canonical(&entries[1].path), canonical(&wt_path));
        assert!(!entries[1].is_current);
    }

    #[test]
    fn test_current_is_linked_worktree_when_opened_there() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        let linked = Repository::open(&wt_path).unwrap();

        let entries = list_worktrees(&linked).unwrap();

        let current: Vec<_> = entries.iter().filter(|e| e.is_current).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].name, "feature-wt");
    }

    #[test]
    fn test_skips_worktree_whose_directory_is_gone() {
        let tr = TestRepo::with_initial_commit();
        let (dir, _wt_path) = tr.add_worktree("gone");
        drop(dir);

        let entries = list_worktrees(&tr.repo).unwrap();

        assert_eq!(entries.len(), 1);
        assert!(entries.iter().all(|e| e.name != "gone"));
    }
}
