//! Errors that prevent a verification run from producing a report.

use std::io;

/// Failure while preparing evidence or spawning a process, before a
/// check or suite result can be classified.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
}
