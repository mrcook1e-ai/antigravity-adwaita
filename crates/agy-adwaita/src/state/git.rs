use std::path::PathBuf;

/// Single file change entry parsed from `git status --porcelain=v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub untracked: bool,
}

/// Worktree entry parsed from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub is_current: bool,
}

/// Full repository metadata detected asynchronously for a workspace directory.
/// Works reliably even on brand-new `git init` repositories with zero commits (unborn HEAD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepoInfo {
    pub repo_root: PathBuf,
    pub current_branch: String,
    pub is_unborn: bool,
    pub is_detached: bool,
    pub branches: Vec<String>,
    pub worktrees: Vec<GitWorktreeEntry>,
    pub changes: Vec<GitFileChange>,
    pub ignored_paths: Vec<String>,
    pub ahead: usize,
    pub behind: usize,
}

impl GitRepoInfo {
    pub fn dirty_count(&self) -> usize {
        self.changes.len()
    }

    pub fn is_secondary_worktree(&self) -> bool {
        self.worktrees.len() > 1
            && self
                .worktrees
                .first()
                .is_some_and(|main_wt| main_wt.path != self.repo_root)
    }
}
