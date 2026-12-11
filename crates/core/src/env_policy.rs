//! Strict environment variable policy for child processes.
//!
//! Child processes never inherit `kernd`'s environment. Only a minimal safe set
//! of base variables plus explicitly allowed variable names pass through.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Minimal safe environment variables permitted by default for child processes.
/// `SSH_AUTH_SOCK` is the path of the user's SSH agent, not a key: git needs it
/// to fetch and push over SSH.
pub const DEFAULT_MINIMAL_VARS: [&str; 12] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "TZ",
    "SSH_AUTH_SOCK",
];

/// Allow-list policy controlling which environment variables a child process may receive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvPolicy {
    pub minimal_vars: BTreeSet<String>,
    pub allowed_vars: BTreeSet<String>,
}

impl Default for EnvPolicy {
    fn default() -> Self {
        Self::minimal()
    }
}

impl EnvPolicy {
    /// Creates a policy permitting only [`DEFAULT_MINIMAL_VARS`].
    pub fn minimal() -> Self {
        Self {
            minimal_vars: DEFAULT_MINIMAL_VARS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            allowed_vars: BTreeSet::new(),
        }
    }

    /// Creates a policy permitting [`DEFAULT_MINIMAL_VARS`] plus `allowed`.
    pub fn with_allowed<I, S>(allowed: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut policy = Self::minimal();
        policy.allow_many(allowed);
        policy
    }

    pub fn allow(&mut self, name: impl Into<String>) -> &mut Self {
        let name = name.into();
        if !name.trim().is_empty() {
            self.allowed_vars.insert(name);
        }
        self
    }

    pub fn allow_many<I, S>(&mut self, names: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for name in names {
            self.allow(name);
        }
        self
    }

    pub fn is_permitted(&self, name: &str) -> bool {
        self.minimal_vars.contains(name) || self.allowed_vars.contains(name)
    }

    /// Builds a clean environment map containing strictly variables permitted by
    /// this policy. Values from `overrides` take precedence over `host_env` only
    /// when their key is permitted by the policy.
    pub fn resolve(
        &self,
        host_env: &BTreeMap<String, String>,
        overrides: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut resolved = BTreeMap::new();
        for (key, value) in host_env {
            if self.is_permitted(key) {
                resolved.insert(key.clone(), value.clone());
            }
        }
        for (key, value) in overrides {
            if self.is_permitted(key) {
                resolved.insert(key.clone(), value.clone());
            }
        }
        resolved
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn env_policy_filters_out_unlisted_and_daemon_variables() {
        let mut host = BTreeMap::new();
        host.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        host.insert("HOME".to_owned(), "/Users/dev".to_owned());
        host.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());
        host.insert("TERM".to_owned(), "xterm-256color".to_owned());
        host.insert("KERND_TOKEN".to_owned(), "daemon-secret-token".to_owned());
        host.insert("AWS_SECRET_ACCESS_KEY".to_owned(), "secret-val".to_owned());
        host.insert("NODE_ENV".to_owned(), "test".to_owned());
        host.insert("UNLISTED_VAR".to_owned(), "nope".to_owned());

        let mut overrides = BTreeMap::new();
        overrides.insert("NODE_ENV".to_owned(), "development".to_owned());
        overrides.insert("CUSTOM_ALLOWED".to_owned(), "ok".to_owned());
        overrides.insert("KERND_TOKEN".to_owned(), "sneaky".to_owned());
        overrides.insert("SNEAKY_VAR".to_owned(), "blocked".to_owned());

        let policy = EnvPolicy::with_allowed(["NODE_ENV", "CUSTOM_ALLOWED"]);
        let resolved = policy.resolve(&host, &overrides);

        assert_eq!(
            resolved.get("PATH").map(String::as_str),
            Some("/usr/bin:/bin")
        );
        assert_eq!(resolved.get("HOME").map(String::as_str), Some("/Users/dev"));
        assert_eq!(
            resolved.get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        assert_eq!(
            resolved.get("TERM").map(String::as_str),
            Some("xterm-256color")
        );
        assert_eq!(
            resolved.get("NODE_ENV").map(String::as_str),
            Some("development")
        );
        assert_eq!(
            resolved.get("CUSTOM_ALLOWED").map(String::as_str),
            Some("ok")
        );

        assert!(!resolved.contains_key("KERND_TOKEN"));
        assert!(!resolved.contains_key("AWS_SECRET_ACCESS_KEY"));
        assert!(!resolved.contains_key("UNLISTED_VAR"));
        assert!(!resolved.contains_key("SNEAKY_VAR"));
        assert_eq!(resolved.len(), 6);
    }

    #[test]
    fn env_policy_minimal_allows_only_default_minimal_vars() {
        let policy = EnvPolicy::minimal();
        for name in DEFAULT_MINIMAL_VARS {
            assert!(policy.is_permitted(name), "expected {name} permitted");
        }
        assert!(!policy.is_permitted("KERND_TOKEN"));
        assert!(!policy.is_permitted("GITHUB_TOKEN"));
        assert!(!policy.is_permitted("DATABASE_URL"));
    }
}
