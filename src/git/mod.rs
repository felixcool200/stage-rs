mod diff;
mod log;
mod refs;
mod status;
#[cfg(test)]
pub(crate) mod test_helpers;
mod worktree;

use color_eyre::Result;
use git2::Repository;
use std::path::Path;

pub use diff::{compute_diff, DiffLine, DiffLineKind, Hunk};
pub use log::{BlameLine, CommitDiffResult, LogEntry};
pub use refs::{BranchEntry, StashEntry};
#[cfg(test)]
pub use status::ChangeKind;
pub use status::{FileEntry, FileStatus};
pub use worktree::WorktreeEntry;

/// Short name of the branch HEAD points at, or "(detached)".
fn head_name(repo: &Repository) -> String {
    repo.head()
        .ok()
        .and_then(|h| h.shorthand().map(String::from))
        .unwrap_or_else(|| "(detached)".into())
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

    pub fn stash_list(&mut self) -> Result<Vec<StashEntry>> {
        refs::stash_list(&mut self.repo)
    }

    pub fn list_branches(&self) -> Result<Vec<BranchEntry>> {
        refs::list_branches(&self.repo)
    }

    pub fn list_worktrees(&self) -> Result<Vec<WorktreeEntry>> {
        worktree::list_worktrees(&self.repo)
    }

    /// Returns (ahead, behind) relative to the upstream tracking branch.
    /// Returns (0, 0) if no upstream is configured.
    pub fn ahead_behind(&self) -> (usize, usize) {
        let head = match self.repo.head() {
            Ok(h) => h,
            Err(_) => return (0, 0),
        };
        let local_oid = match head.target() {
            Some(oid) => oid,
            None => return (0, 0),
        };
        let branch_name = match head.shorthand() {
            Some(n) => n.to_string(),
            None => return (0, 0),
        };
        let branch = match self.repo.find_branch(&branch_name, git2::BranchType::Local) {
            Ok(b) => b,
            Err(_) => return (0, 0),
        };
        let upstream = match branch.upstream() {
            Ok(u) => u,
            Err(_) => return (0, 0),
        };
        let upstream_oid = match upstream.get().target() {
            Some(oid) => oid,
            None => return (0, 0),
        };
        self.repo
            .graph_ahead_behind(local_oid, upstream_oid)
            .unwrap_or((0, 0))
    }
}
