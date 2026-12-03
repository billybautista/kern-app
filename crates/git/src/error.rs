//! Typed errors for git worktrees, change detection and delivery.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git command failed ({args}): {stderr}")]
    CommandFailed {
        args: String,
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("gh command failed ({args}): {stderr}")]
    GhCommandFailed {
        args: String,
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("install command failed in {}: {output}", worktree_path.display())]
    InstallFailed {
        worktree_path: PathBuf,
        exit_code: Option<i32>,
        output: String,
    },

    #[error("branch '{branch}' already exists in {} and does not belong to this feature", repo_path.display())]
    BranchAlreadyExists { branch: String, repo_path: PathBuf },

    #[error("repository path does not exist or is not a git repository: {}", path.display())]
    InvalidRepository { path: PathBuf },

    #[error("command timed out after {0:?}")]
    Timeout(Duration),

    #[error("process error: {0}")]
    Process(String),

    #[error("invalid utf-8 or parse error: {0}")]
    Parse(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error(
        "Kern nunca commitea secretos. Se detectaron posibles secretos o archivos sensibles en los cambios a commitear: {}. Los cambios fueron des-staged; revisalos y quitalos antes de reintentar.",
        files.join(", ")
    )]
    SecretsStaged { files: Vec<String> },

    #[error(
        "el push de la rama '{branch}' fue rechazado porque el remoto divergió (Kern nunca usa force push): {details}"
    )]
    RemoteDiverged { branch: String, details: String },

    #[error("git hook o commit falló: {details}")]
    CommitFailed { details: String },

    #[error(transparent)]
    Git(#[from] GitError),
}
