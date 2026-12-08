use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::cli::Cli;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("missing auth token: pass --token or set KERND_TOKEN")]
    MissingToken,
    #[error("could not determine the user's home directory for the default data dir")]
    NoHomeDir,
}

/// Shared secret for the WebSocket handshake.
///
/// It has no `Display` or `Serialize`, and `Debug` is redacted, so it cannot
/// leak into logs by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthToken(String);

impl AuthToken {
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthToken(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub data_dir: PathBuf,
    pub token: AuthToken,
    pub worktrees_dir: PathBuf,
    pub gh_path: PathBuf,
    /// Set by `--exit-when-idle`: how long `kernd` may sit unused before it exits.
    pub idle_timeout: Option<Duration>,
}

impl Config {
    /// Where log files live: `<data_dir>/logs`.
    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    /// Where the SQLite database lives: `<data_dir>/kern.db`.
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("kern.db")
    }
}

/// Default data dir: `~/Library/Application Support/app.kern.desktop` on macOS.
pub fn default_data_dir() -> Result<PathBuf, ConfigError> {
    let dirs = directories::BaseDirs::new().ok_or(ConfigError::NoHomeDir)?;
    Ok(dirs.data_dir().join("app.kern.desktop"))
}

/// Default worktrees root directory: `~/.kern/worktrees`.
pub fn default_worktrees_dir() -> Result<PathBuf, ConfigError> {
    let dirs = directories::BaseDirs::new().ok_or(ConfigError::NoHomeDir)?;
    Ok(dirs.home_dir().join(".kern").join("worktrees"))
}

/// Empty or whitespace-only values count as absent: an all-blank token would
/// be trivially guessable, so it must never be accepted.
fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// The flag wins over the environment variable. `env_token` is passed in so
/// this stays a pure function.
pub fn resolve_config(cli: Cli, env_token: Option<String>) -> Result<Config, ConfigError> {
    let token = non_blank(cli.token)
        .or_else(|| non_blank(env_token))
        .ok_or(ConfigError::MissingToken)?;
    let data_dir = match cli.data_dir {
        Some(dir) => dir,
        None => default_data_dir()?,
    };
    let worktrees_dir = match cli.worktrees_dir {
        Some(dir) => dir,
        None => default_worktrees_dir()?,
    };
    let gh_path = cli.gh_path.unwrap_or_else(|| PathBuf::from("gh"));
    Ok(Config {
        port: cli.port,
        data_dir,
        token: AuthToken(token),
        worktrees_dir,
        gh_path,
        idle_timeout: cli
            .exit_when_idle
            .then(|| Duration::from_secs(cli.idle_timeout_secs)),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use clap::Parser;

    fn cli(args: &[&str]) -> Cli {
        let mut full = vec!["kernd"];
        full.extend_from_slice(args);
        Cli::try_parse_from(full).unwrap()
    }

    #[test]
    fn flag_wins_over_env() {
        let config = resolve_config(cli(&["--token", "flag"]), Some("env".into())).unwrap();
        assert_eq!(config.token.as_bytes(), b"flag");
    }

    #[test]
    fn env_is_used_without_flag() {
        let config = resolve_config(cli(&[]), Some("env".into())).unwrap();
        assert_eq!(config.token.as_bytes(), b"env");
    }

    #[test]
    fn blank_flag_falls_back_to_env() {
        let config = resolve_config(cli(&["--token", "  "]), Some("env".into())).unwrap();
        assert_eq!(config.token.as_bytes(), b"env");
    }

    #[test]
    fn missing_or_blank_everywhere_is_an_error() {
        assert!(matches!(
            resolve_config(cli(&[]), None),
            Err(ConfigError::MissingToken)
        ));
        assert!(matches!(
            resolve_config(cli(&["--token", ""]), Some(String::new())),
            Err(ConfigError::MissingToken)
        ));
        assert!(matches!(
            resolve_config(cli(&[]), Some("   ".into())),
            Err(ConfigError::MissingToken)
        ));
    }

    #[test]
    fn port_defaults_to_zero() {
        let config = resolve_config(cli(&["--token", "t"]), None).unwrap();
        assert_eq!(config.port, 0);
        let config = resolve_config(cli(&["--token", "t", "--port", "4242"]), None).unwrap();
        assert_eq!(config.port, 4242);
    }

    #[test]
    fn default_data_dir_uses_app_id_and_flag_overrides() {
        let default = default_data_dir().unwrap();
        assert!(default.ends_with("app.kern.desktop"));
        #[cfg(target_os = "macos")]
        assert!(default.ends_with("Library/Application Support/app.kern.desktop"));

        let config = resolve_config(cli(&["--token", "t"]), None).unwrap();
        assert_eq!(config.data_dir, default);

        let config = resolve_config(cli(&["--token", "t", "--data-dir", "/tmp/x"]), None).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/tmp/x"));
    }

    #[test]
    fn idle_exit_is_off_by_default_and_ten_minutes_with_the_flag() {
        let config = resolve_config(cli(&["--token", "t"]), None).unwrap();
        assert_eq!(config.idle_timeout, None);
        let config = resolve_config(cli(&["--token", "t", "--exit-when-idle"]), None).unwrap();
        assert_eq!(config.idle_timeout, Some(Duration::from_secs(600)));
        let config = resolve_config(
            cli(&[
                "--token",
                "t",
                "--exit-when-idle",
                "--idle-timeout-secs",
                "2",
            ]),
            None,
        )
        .unwrap();
        assert_eq!(config.idle_timeout, Some(Duration::from_secs(2)));
    }

    #[test]
    fn debug_output_never_contains_the_token() {
        let config = resolve_config(cli(&["--token", "super-secret-value"]), None).unwrap();
        assert!(!format!("{config:?}").contains("super-secret-value"));
        assert!(!format!("{:?}", config.token).contains("super-secret-value"));
    }

    #[test]
    fn worktrees_dir_and_gh_path_have_defaults_and_flag_overrides() {
        let config = resolve_config(cli(&["--token", "t"]), None).unwrap();
        assert!(config.worktrees_dir.ends_with(".kern/worktrees"));
        assert_eq!(config.gh_path, PathBuf::from("gh"));

        let config = resolve_config(
            cli(&[
                "--token",
                "t",
                "--worktrees-dir",
                "/tmp/kern-wt",
                "--gh-path",
                "/usr/local/bin/fake-gh",
            ]),
            None,
        )
        .unwrap();
        assert_eq!(config.worktrees_dir, PathBuf::from("/tmp/kern-wt"));
        assert_eq!(config.gh_path, PathBuf::from("/usr/local/bin/fake-gh"));
    }
}
