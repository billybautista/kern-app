//! Safe wrapper around the `git` CLI using [`agents::ProcessSupervisor`],
//! strict [`kern_core::EnvPolicy`] (`GIT_TERMINAL_PROMPT=0`) and [`kern_core::Redactor`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents::{AgentError, ProcessSupervisor, SpawnSpec};
use kern_core::{EnvPolicy, Redactor};

use crate::error::GitError;

/// Default timeout for short git CLI commands.
pub const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Default timeout for repository `install` commands.
pub const DEFAULT_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Configuration shared across worktree management, checkout guards and delivery.
#[derive(Debug, Clone)]
pub struct GitConfig {
    pub worktrees_root: PathBuf,
    pub git_bin: PathBuf,
    pub gh_bin: PathBuf,
    pub env_policy: EnvPolicy,
    pub extra_env: BTreeMap<String, String>,
    pub redactor: Redactor,
    pub git_timeout: Duration,
    pub install_timeout: Duration,
}

impl GitConfig {
    pub fn new(worktrees_root: impl Into<PathBuf>) -> Self {
        Self {
            worktrees_root: worktrees_root.into(),
            git_bin: PathBuf::from("git"),
            gh_bin: PathBuf::from("gh"),
            env_policy: EnvPolicy::minimal(),
            extra_env: BTreeMap::new(),
            redactor: Redactor::new(),
            git_timeout: DEFAULT_GIT_TIMEOUT,
            install_timeout: DEFAULT_INSTALL_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_git_bin(mut self, path: impl Into<PathBuf>) -> Self {
        self.git_bin = path.into();
        self
    }

    #[must_use]
    pub fn with_gh_bin(mut self, path: impl Into<PathBuf>) -> Self {
        self.gh_bin = path.into();
        self
    }

    #[must_use]
    pub fn with_env_policy(mut self, policy: EnvPolicy) -> Self {
        self.env_policy = policy;
        self
    }

    #[must_use]
    pub fn with_extra_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_env.insert(key.into(), value.into());
        self
    }

    #[must_use]
    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }
}

/// Raw stdout/stderr collected from a supervised git execution.
#[derive(Debug, Clone)]
pub struct GitOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout_bytes: Vec<u8>,
    pub stderr_bytes: Vec<u8>,
}

impl GitOutput {
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout_bytes).into_owned()
    }

    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr_bytes).into_owned()
    }
}

/// Supervised executor for `git` commands with minimal environment and redaction.
#[derive(Debug, Clone)]
pub struct GitCli {
    config: GitConfig,
    supervisor: ProcessSupervisor,
}

impl GitCli {
    pub fn new(config: GitConfig) -> Self {
        Self {
            config,
            supervisor: ProcessSupervisor::new(),
        }
    }

    pub fn with_supervisor(config: GitConfig, supervisor: ProcessSupervisor) -> Self {
        Self { config, supervisor }
    }

    pub fn config(&self) -> &GitConfig {
        &self.config
    }

    pub fn supervisor(&self) -> &ProcessSupervisor {
        &self.supervisor
    }

    /// Runs `git <args>` in `cwd` and returns the raw output without checking exit status.
    pub async fn run_raw<I, S>(&self, cwd: &Path, args: I) -> Result<GitOutput, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.run_raw_with_env(cwd, args, BTreeMap::new()).await
    }

    /// Runs `git <args>` in `cwd` with additional permitted environment overrides.
    pub async fn run_raw_with_env<I, S>(
        &self,
        cwd: &Path,
        args: I,
        extra_env: BTreeMap<String, String>,
    ) -> Result<GitOutput, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let args_vec: Vec<String> = args.into_iter().map(Into::into).collect();
        let mut policy = self.config.env_policy.clone();
        policy.allow("GIT_TERMINAL_PROMPT");
        for key in extra_env.keys() {
            policy.allow(key.clone());
        }

        let mut overrides = extra_env;
        overrides.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());

        let mut spec = SpawnSpec::new(self.config.git_bin.to_string_lossy().into_owned(), cwd);
        spec.args = args_vec;
        spec.env_policy = policy;
        spec.env_overrides = overrides;

        let output = self
            .supervisor
            .run_to_output(spec, self.config.git_timeout)
            .await
            .map_err(|err| map_agent_error(err, &self.config.redactor))?;

        Ok(GitOutput {
            success: output.status.success(),
            exit_code: output.status.code(),
            stdout_bytes: output.stdout,
            stderr_bytes: output.stderr,
        })
    }

    /// Runs `git <args>` in `cwd`, returning an error with redacted stderr if it exits non-zero.
    pub async fn run<I, S>(&self, cwd: &Path, args: I) -> Result<GitOutput, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let args_vec: Vec<String> = args.into_iter().map(Into::into).collect();
        let output = self.run_raw(cwd, args_vec.iter().cloned()).await?;
        if !output.success {
            let raw_err = if output.stderr_bytes.is_empty() {
                output.stdout_lossy()
            } else {
                output.stderr_lossy()
            };
            let redacted_stderr = self.config.redactor.redact(raw_err.trim());
            let redacted_args = self.config.redactor.redact(&args_vec.join(" "));
            return Err(GitError::CommandFailed {
                args: redacted_args,
                exit_code: output.exit_code,
                stderr: redacted_stderr,
            });
        }
        Ok(output)
    }

    /// Runs a shell install command inside `worktree_path` via [`ProcessSupervisor`].
    pub async fn run_install(
        &self,
        worktree_path: &Path,
        install_cmd: &str,
    ) -> Result<(), GitError> {
        let mut spec = SpawnSpec::new("/bin/sh", worktree_path);
        spec.args = vec!["-c".to_owned(), install_cmd.to_owned()];
        spec.env_policy = self.config.env_policy.clone();

        let output = self
            .supervisor
            .run_to_output(spec, self.config.install_timeout)
            .await
            .map_err(|err| map_agent_error(err, &self.config.redactor))?;

        if !output.status.success() {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let redacted = self.config.redactor.redact(combined.trim());
            return Err(GitError::InstallFailed {
                worktree_path: worktree_path.to_path_buf(),
                exit_code: output.status.code(),
                output: redacted,
            });
        }
        Ok(())
    }
}

pub(crate) fn map_agent_error(err: AgentError, redactor: &Redactor) -> GitError {
    match err {
        AgentError::Timeout(d) => GitError::Timeout(d),
        AgentError::Io(io) => GitError::Io(io),
        other => GitError::Process(redactor.redact(&other.to_string())),
    }
}
