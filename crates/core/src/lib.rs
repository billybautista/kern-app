//! Kern domain model.
//!
//! Pure code only: no filesystem, network or process access. Everything here
//! must be testable without side effects (see `AGENTS.md`).

/// Version of the Kern core crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
