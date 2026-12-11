//! Supervised one-shot shell commands: process-group isolation, timeout,
//! cancellation and redacted output.
//!
//! Callers pass resolved commands, in-memory environment values and a
//! [`Redactor`]. This crate does not read `.env` files.

mod error;
mod private_dir;
mod process;
mod shell;
mod types;

pub use error::VerifyError;
pub use kern_core::{Redactor, RedactorBuilder};
pub use shell::{ShellOutput, ShellRequest, run_shell};
pub use types::*;
