use std::path::PathBuf;
use std::process::ExitStatus;
use std::string::FromUtf8Error;

use codex_utils_absolute_path::AbsolutePathBuf;
use thiserror::Error;
use walkdir::Error as WalkdirError;

/// Errors returned while managing git worktree snapshots.
#[derive(Debug, Error)]
pub enum GitToolingError {
    #[error("git command `{command}` failed with status {status}: {stderr}")]
    GitCommand {
        command: String,
        status: ExitStatus,
        stderr: String,
    },
    #[error("git command `{command}` produced non-UTF-8 output")]
    GitOutputUtf8 {
        command: String,
        #[source]
        source: FromUtf8Error,
    },
    #[error("{path:?} is not a git repository")]
    NotAGitRepository { path: PathBuf },
    #[error("`{name}` is not a literal branch name; use the full branch name instead")]
    InvalidWorktreeName { name: String },
    #[error(
        "branch `{name}` is checked out in the primary checkout at {path:?}; run Codex there or choose another branch"
    )]
    WorktreeInPrimaryCheckout {
        name: String,
        path: AbsolutePathBuf,
    },
    #[error(
        "cannot use worktree path {path:?} because it already exists; move or remove it and retry"
    )]
    WorktreePathOccupied { path: AbsolutePathBuf },
    #[error(
        "cannot use worktree parent {path:?} because it is a symlink or not a directory; replace it with a real directory and retry"
    )]
    InvalidWorktreeAncestor { path: AbsolutePathBuf },
    #[error(
        "Git has a worktree registered at {path:?}, but its checkout is missing or invalid; restore it or run `git worktree prune`"
    )]
    RegisteredWorktreeMissing { path: AbsolutePathBuf },
    #[error(
        "branch `{name}` is registered in multiple worktrees at {paths:?}; remove duplicate registrations and retry"
    )]
    MultipleWorktreesForBranch {
        name: String,
        paths: Vec<AbsolutePathBuf>,
    },
    #[error(
        "cannot create branch `{name}` at worktree path {path:?} because the repository has no commit to use as a base; create an initial commit and retry"
    )]
    WorktreeBaseNotFound {
        path: AbsolutePathBuf,
        name: String,
    },
    #[error("`git worktree list` returned malformed porcelain output")]
    MalformedWorktreeList,
    #[error("path {path:?} must be relative to the repository root")]
    NonRelativePath { path: PathBuf },
    #[error("path {path:?} escapes the repository root")]
    PathEscapesRepository { path: PathBuf },
    #[error("failed to process path inside worktree")]
    PathPrefix(#[from] std::path::StripPrefixError),
    #[error(transparent)]
    Walkdir(#[from] WalkdirError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
