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
mod types;

pub use browser::run_browser_tests;
pub use checks::run_checks;
pub use error::VerifyError;
pub use functional::run_functional_tests;
pub use kern_core::{Redactor, RedactorBuilder};
pub use types::*;
