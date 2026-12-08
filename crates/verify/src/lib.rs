//! Verification library for worktree checks, service readiness and browser evidence.
//!
//! The executor is intentionally not wired here. Callers pass resolved commands,
//! in-memory environment values and a [`Redactor`]. This crate does not read `.env` files.

mod browser;
mod checks;
mod classify;
mod error;
mod evidence;
mod functional;
mod health;
mod listeners;
mod playwright_report;
mod process;
mod services;
mod shell;
mod types;

pub use browser::{browser_preflight, run_browser_suite, run_browser_tests};
pub use checks::run_checks;
pub use error::VerifyError;
pub use functional::{functional_preflight, run_functional_suite, run_functional_tests};
pub use kern_core::{Redactor, RedactorBuilder};
pub use playwright_report::{ParsedReport, parse_playwright_report};
pub use services::{ServiceSession, SessionFailure};
pub use shell::{ShellOutput, ShellRequest, run_shell};
pub use types::*;
