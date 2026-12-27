use color_eyre::Result;
use git2::Repository;

// ── Stash ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct StashEntry {
    pub index: usize,
    pub message: String,
}

pub fn stash_list(repo: &mut Repository) -> Result<Vec<StashEntry>> {
    let mut entries = Vec::new();
    repo.stash_foreach(|index, message, _oid| {
        entries.push(StashEntry {
            index,
            message: message.to_string(),
        });
        true
    })?;
    Ok(entries)
}

// ── Branches ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct BranchEntry {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
}

pub fn list_branches(repo: &Repository) -> Result<Vec<BranchEntry>> {
    let mut entries = Vec::new();
    let branches = repo.branches(Some(git2::BranchType::Local))?;
    for b in branches {
        let (branch, _) = b?;
        let name = branch.name()?.unwrap_or("").to_string();
        let is_current = branch.is_head();
        entries.push(BranchEntry {
            name,
            is_current,
            is_remote: false,
        });
    }
    // Also list remote branches
    let remote_branches = repo.branches(Some(git2::BranchType::Remote))?;
    for b in remote_branches {
        let (branch, _) = b?;
        let name = branch.name()?.unwrap_or("").to_string();
        entries.push(BranchEntry {
            name,
            is_current: false,
            is_remote: true,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    #[test]
    fn test_stash_list_empty() {
        let mut tr = TestRepo::with_initial_commit();
        assert!(stash_list(&mut tr.repo).unwrap().is_empty());
    }

    #[test]
    fn test_stash_list_newest_first() {
        let mut tr = TestRepo::with_initial_commit();
        tr.write_file("a.txt", "a\n");
        tr.stash("first");
        tr.write_file("b.txt", "b\n");
        tr.stash("second");
        let entries = stash_list(&mut tr.repo).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].index, 0);
        assert!(entries[0].message.contains("second"));
        assert!(entries[1].message.contains("first"));
    }

    #[test]
    fn test_list_branches() {
        let tr = TestRepo::with_initial_commit();
        let head_commit = tr.repo.head().unwrap().peel_to_commit().unwrap();
        tr.repo.branch("feature", &head_commit, false).unwrap();
        let branches = list_branches(&tr.repo).unwrap();
        let local: Vec<_> = branches.iter().filter(|b| !b.is_remote).collect();
        assert!(local.len() >= 2);
        assert!(local.iter().any(|b| b.name == "main" || b.name == "master"));
        assert!(local.iter().any(|b| b.name == "feature"));
        let current = local.iter().find(|b| b.is_current).unwrap();
        assert!(current.name == "main" || current.name == "master");
    }
}
