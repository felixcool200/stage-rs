mod diff;
mod log;
mod status;
#[cfg(test)]
pub(crate) mod test_helpers;
mod worktree;

use color_eyre::Result;
use git2::Repository;
use std::path::Path;

pub use diff::{compute_diff, DiffLine, DiffLineKind, Hunk};
pub(crate) use log::format_timestamp;
pub use log::{BlameLine, CommitDiffResult, LogEntry};
pub use status::{ChangeKind, FileEntry, FileStatus};
pub use worktree::WorktreeEntry;

/// Short name of the branch HEAD points at, or "(detached 1234567)".
fn head_name(repo: &Repository) -> String {
    let name = match repo.head() {
        Ok(head) if head.is_branch() => head.shorthand().map(String::from),
        Ok(head) => head
            .target()
            .map(|oid| format!("(detached {:.7})", oid.to_string())),
        // Before the first commit, HEAD names a branch that doesn't exist yet
        Err(_) => repo.find_reference("HEAD").ok().and_then(|head| {
            let target = head.symbolic_target()?;
            Some(target.trim_start_matches("refs/heads/").to_string())
        }),
    };
    name.unwrap_or_else(|| "(unknown)".into())
}

pub struct GitRepo {
    pub repo: Repository,
}

impl GitRepo {
    pub fn open(path: &str) -> Result<Self> {
        let repo = Repository::discover(path)?;
        Ok(Self { repo })
    }

    pub fn branch_name(&self) -> String {
        head_name(&self.repo)
    }

    /// The commit HEAD points at, or None before the first commit.
    pub fn head_oid(&self) -> Option<git2::Oid> {
        self.repo.head().ok()?.target()
    }

    pub fn get_file_statuses(&self) -> Result<Vec<FileEntry>> {
        status::get_file_statuses(&self.repo)
    }

    pub fn tracked_files(&self) -> Result<Vec<String>> {
        status::tracked_files(&self.repo)
    }

    pub fn get_diff_content(&self, path: &str, staged: bool) -> Result<(String, String)> {
        diff::get_diff_content(&self.repo, path, staged)
    }

    pub fn get_log(&self, max_count: usize) -> Result<Vec<LogEntry>> {
        log::get_log(&self.repo, max_count)
    }

    pub fn get_commit_diff_sides(&self, hash: &str) -> Result<CommitDiffResult> {
        log::get_commit_diff_sides(&self.repo, hash)
    }

    pub fn get_blame(&self, path: &str) -> Result<Vec<BlameLine>> {
        log::get_blame(&self.repo, path)
    }

    pub fn workdir(&self) -> &Path {
        self.repo
            .workdir()
            .expect("bare repositories not supported")
    }

    pub fn list_worktrees(&self) -> Result<Vec<WorktreeEntry>> {
        worktree::list_worktrees(&self.repo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_helpers::TestRepo;

    #[test]
    fn test_head_name_on_branch_detached_and_without_commits() {
        let tr = TestRepo::with_initial_commit();
        let head = tr.repo.head().unwrap().peel_to_commit().unwrap();
        tr.repo.branch("agent/fix-1", &head, false).unwrap();
        tr.repo.set_head("refs/heads/agent/fix-1").unwrap();
        assert_eq!(head_name(&tr.repo), "agent/fix-1");

        tr.repo.set_head_detached(head.id()).unwrap();
        let short = &head.id().to_string()[..7];
        assert_eq!(head_name(&tr.repo), format!("(detached {short})"));

        let empty = TestRepo::new();
        empty.repo.set_head("refs/heads/trunk").unwrap();
        assert_eq!(head_name(&empty.repo), "trunk");
    }
}
