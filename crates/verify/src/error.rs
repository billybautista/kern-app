//! Errors that prevent a command from running.

use std::io;

/// Failure while preparing the run directory or spawning the process.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
}
