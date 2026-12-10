//! Inputs and outputs of a verification run.
//!
//! Operational failures (a check that fails, a port that is taken, a missing
//! browser) are statuses on these reports. [`crate::VerifyError`] is reserved
//! for problems that stop the library from writing the report itself.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kern_core::Redactor;
use tokio::sync::watch;

use crate::evidence::prepare_private_dir;

/// Default per-command budget for checks, e2e and Playwright.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

/// Default time to wait for every service to return HTTP 2xx.
pub const DEFAULT_HEALTH_TIMEOUT: Duration = Duration::from_secs(30);

/// Default gap between `SIGINT` and `SIGKILL` when closing a process group.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(2);

/// How often a health probe is retried.
pub const DEFAULT_HEALTH_POLL: Duration = Duration::from_millis(100);

/// Budget for a single loopback health probe.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// A check Kern can run in a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    Lint,
    Typecheck,
    Test,
    Build,
}

impl CheckKind {
    pub const ALL: [CheckKind; 4] = [
        CheckKind::Lint,
        CheckKind::Typecheck,
        CheckKind::Test,
        CheckKind::Build,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lint => "lint",
            Self::Typecheck => "typecheck",
            Self::Test => "test",
            Self::Build => "build",
        }
    }
}

/// Result of one check or one suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeStatus {
    Passed,
    Failed,
    Blocked,
    NotRun,
}

/// Final state of one Playwright test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseStatus {
    Passed,
    Failed,
    Skipped,
    TimedOut,
    Interrupted,
    Unknown,
}

/// Cooperative cancellation shared by every child in a run.
#[derive(Clone, Debug)]
pub struct CancelToken {
    tx: watch::Sender<bool>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx }
    }

    pub fn cancel(&self) {
        // `send` drops the value when nobody is subscribed yet. `send_replace`
        // keeps it, so a cancel that lands before `wait` is still observed.
        self.tx.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow_and_update() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow_and_update() {
                return;
            }
        }
    }
}

/// Told about every process group this library starts and stops, so that the
/// caller can stop the ones it leaves alive if it is killed.
pub trait ProcessTracker: std::fmt::Debug + Send + Sync {
    /// `pgid` is also the PID of the group leader.
    fn started(&self, pgid: u32, label: &str);
    fn stopped(&self, pgid: u32);
}

/// Per-run context. Values live in memory; the library does not read `.env` files.
#[derive(Clone, Debug)]
pub struct RunContext {
    pub evidence_dir: PathBuf,
    pub redactor: Redactor,
    pub cancel: CancelToken,
    pub command_timeout: Duration,
    pub health_timeout: Duration,
    pub probe_timeout: Duration,
    pub health_poll: Duration,
    pub cancel_grace: Duration,
    /// When set, child environments are resolved from this map instead of the
    /// parent process. Tests use it to inject an unauthorized sentinel.
    pub host_env: Option<BTreeMap<String, String>>,
    pub processes: Option<Arc<dyn ProcessTracker>>,
    /// `sandbox-exec` profile for checks, services and functional suites.
    pub sandbox_profile: Option<String>,
}

impl RunContext {
    pub fn new(evidence_dir: impl Into<PathBuf>, redactor: Redactor) -> Self {
        Self {
            evidence_dir: evidence_dir.into(),
            redactor,
            cancel: CancelToken::new(),
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            health_timeout: DEFAULT_HEALTH_TIMEOUT,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
            health_poll: DEFAULT_HEALTH_POLL,
            cancel_grace: DEFAULT_CANCEL_GRACE,
            host_env: None,
            processes: None,
            sandbox_profile: None,
        }
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        self.redactor.redact(text)
    }

    pub(crate) fn host(&self) -> BTreeMap<String, String> {
        match &self.host_env {
            Some(map) => map.clone(),
            None => std::env::vars().collect(),
        }
    }

    pub(crate) fn prepare_evidence(&self) -> Result<(), crate::VerifyError> {
        prepare_private_dir(&self.evidence_dir)?;
        Ok(())
    }
}

/// One worktree and the commands Kern may run in it.
#[derive(Debug, Clone)]
pub struct RepoSpec {
    pub id: String,
    pub worktree: PathBuf,
    pub lint: Option<String>,
    pub typecheck: Option<String>,
    pub test: Option<String>,
    pub build: Option<String>,
    pub e2e: Option<String>,
    /// Names and values authorized for this repo's checks.
    pub env: BTreeMap<String, String>,
}

impl RepoSpec {
    pub fn command(&self, kind: CheckKind) -> Option<&str> {
        let value = match kind {
            CheckKind::Lint => &self.lint,
            CheckKind::Typecheck => &self.typecheck,
            CheckKind::Test => &self.test,
            CheckKind::Build => &self.build,
        };
        present_command(value)
    }
}

/// A service the suite starts in its own process group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSpec {
    pub id: String,
    pub worktree: PathBuf,
    pub start: String,
    pub port: u16,
    pub health_path: String,
    pub env: BTreeMap<String, String>,
}

/// Environment variable injected only into the test process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestVar {
    pub name: String,
    pub value: String,
}

/// Functional suite. `e2e` absent means the services are not started.
#[derive(Debug, Clone)]
pub struct FunctionalSpec {
    pub repo_id: String,
    pub worktree: PathBuf,
    pub e2e: Option<String>,
    pub env: BTreeMap<String, String>,
    pub base_service: Option<String>,
    pub api_service: Option<String>,
    pub test_users: Vec<TestVar>,
    pub services: Vec<ServiceSpec>,
}

/// Playwright suite. The runner and the case directory are local.
#[derive(Debug, Clone)]
pub struct BrowserSpec {
    pub repo_id: String,
    pub worktree: PathBuf,
    pub tests_dir: PathBuf,
    /// Criteria (`AC-1`) to run. Empty runs every case.
    pub only_criteria: Vec<String>,
    pub playwright_bin: PathBuf,
    pub playwright_package: Option<PathBuf>,
    pub sandbox_profile: Option<String>,
    pub env: BTreeMap<String, String>,
    pub base_service: String,
    pub api_service: Option<String>,
    pub test_users: Vec<TestVar>,
    pub services: Vec<ServiceSpec>,
}

/// One check inside one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckEntry {
    pub kind: CheckKind,
    pub status: OutcomeStatus,
    pub exit_code: Option<i32>,
    /// Path relative to [`RunContext::evidence_dir`], present when the command was started.
    pub log: Option<String>,
    pub diagnosis: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCheckReport {
    pub repo_id: String,
    pub checks: Vec<CheckEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub repos: Vec<RepoCheckReport>,
    /// Set when the run itself was cancelled. Completed checks keep their own status.
    pub diagnosis: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionalReport {
    pub repo_id: String,
    pub status: OutcomeStatus,
    pub exit_code: Option<i32>,
    pub log: Option<String>,
    pub diagnosis: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseResult {
    pub title: String,
    pub status: CaseStatus,
    pub attempts: u32,
    pub screenshots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriterionResult {
    /// `AC-1`, `AC-10`, … without the leading `@`.
    pub id: String,
    pub cases: Vec<CaseResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserReport {
    pub status: OutcomeStatus,
    pub exit_code: Option<i32>,
    pub log: Option<String>,
    pub diagnosis: Option<String>,
    pub criteria: Vec<CriterionResult>,
    /// Cases that did not carry a complete `@AC-n` tag.
    pub untagged: Vec<CaseResult>,
}

pub(crate) fn present_command(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub(crate) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.bytes();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    chars.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
