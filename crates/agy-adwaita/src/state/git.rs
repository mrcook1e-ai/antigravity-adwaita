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

/// Commit summary parsed from `git log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    pub relative_time: String,
    pub refs: String,
}

/// Stash entry parsed from `git stash list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStashEntry {
    pub index: String,
    pub branch: String,
    pub message: String,
}

/// Which side of a diff an inline review comment attaches to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffCommentSide {
    Old,
    New,
}

/// Inline review comment anchored to a specific file & diff line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitReviewComment {
    pub id: String,
    pub rel_path: String,
    pub side: DiffCommentSide,
    pub line_number: usize,
    pub line_text: String,
    pub comment: String,
}

/// Remote synchronization action triggered from the Git panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSyncAction {
    Fetch,
    Pull,
    Push,
}

/// Hunk-level staging/reversion operation executed via `git apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHunkAction {
    Stage,
    Unstage,
    Revert,
}

/// Stash action triggered from the Git panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitStashAction {
    Push { message: Option<String> },
    Pop,
    Apply(String),
    Drop(String),
}

/// Scope filter for the Git changes list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitPanelScope {
    #[default]
    All,
    Session,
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
