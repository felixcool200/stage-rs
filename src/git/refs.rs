use color_eyre::Result;
use git2::Repository;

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
