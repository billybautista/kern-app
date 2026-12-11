//! In-memory secret registry and isolated child-process runner.
//!
//! `.env` values and test user credentials are loaded into memory only and
//! never persisted to SQLite, logs, or notifications. Every child process is
//! spawned with `env_clear()` plus an explicit [`EnvPolicy`], and its stdout
//! and stderr streams pass through [`StreamRedactor`].

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};

use kern_core::{EnvPolicy, Redactor, RedactorBuilder, StreamRedactor, format_rfc3339_ms};
use protocol::{
    AgentEventInfo, HumanTaskItem, HumanTaskOption, HumanTaskResponse, LogLevel, RpcError,
    ServerNotification, SystemLogParams, Topic,
};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::error::KerndError;
use crate::events::EventBus;

struct SecretState {
    builder: RedactorBuilder,
    redactor: Redactor,
}

impl Default for SecretState {
    fn default() -> Self {
        let builder = RedactorBuilder::new();
        let redactor = builder.build();
        Self { builder, redactor }
    }
}

/// Thread-safe in-memory registry backing secret redaction across `kernd`.
#[derive(Clone, Default)]
pub struct SecretRegistry {
    inner: Arc<RwLock<SecretState>>,
}

impl fmt::Debug for SecretRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.redactor().literal_count();
        f.debug_struct("SecretRegistry")
            .field("literal_count", &count)
            .finish()
    }
}

impl SecretRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a handle that also sees secrets registered after this call.
    pub fn redactor(&self) -> Redactor {
        match self.inner.read() {
            Ok(guard) => guard.redactor.clone(),
            Err(poisoned) => poisoned.into_inner().redactor.clone(),
        }
    }

    pub fn register_secret(&self, value: &str) {
        let mut guard = match self.inner.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.builder.add_secret(value);
        guard.redactor.replace_literals(&guard.builder.build());
    }

    pub fn register_auth_token(&self, token: &crate::config::AuthToken) {
        self.register_secret(token.as_str());
    }

    pub fn register_dotenv_content(&self, content: &str) {
        let mut guard = match self.inner.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.builder.add_dotenv_content(content);
        guard.redactor.replace_literals(&guard.builder.build());
    }

    pub fn register_test_user(&self, identifier: &str, password: &str) {
        let mut guard = match self.inner.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.builder.add_test_user(identifier, password);
        guard.redactor.replace_literals(&guard.builder.build());
    }

    pub fn redact(&self, text: &str) -> String {
        self.redactor().redact(text)
    }

    pub fn redact_json(&self, value: &Value) -> Value {
        self.redactor().redact_json(value)
    }

    pub fn stream(&self) -> StreamRedactor {
        self.redactor().stream()
    }

    /// Reads `.env` files off the async runtime via `spawn_blocking` and loads
    /// their values strictly into memory. Missing or unreadable files are skipped.
    pub async fn load_env_files(&self, paths: Vec<PathBuf>) -> usize {
        if paths.is_empty() {
            return 0;
        }
        let contents = tokio::task::spawn_blocking(move || {
            let mut loaded = Vec::new();
            for path in paths {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    loaded.push(content);
                }
            }
            loaded
        })
        .await
        .unwrap_or_default();

        let count = contents.len();
        if count > 0 {
            let mut guard = match self.inner.write() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            for content in &contents {
                guard.builder.add_dotenv_content(content);
            }
            guard.redactor.replace_literals(&guard.builder.build());
        }
        count
    }

    /// Loads all configured `.env` files for a single repository into memory,
    /// skipping non-secret template files (`.env.example`, `.env.sample`, `.env.template`).
    pub async fn load_repo_env_files(&self, repo_path: &Path, env_files: &[String]) -> usize {
        let paths: Vec<PathBuf> = env_files
            .iter()
            .filter(|name| !is_env_template_file(name))
            .map(|name| repo_path.join(name))
            .collect();
        self.load_env_files(paths).await
    }

    /// Loads `.env` files for every repository registered in `store` into memory.
    pub async fn load_workspace_env_files(
        &self,
        store: &store::Store,
    ) -> Result<usize, KerndError> {
        let workspaces = store.list_workspaces().await?;
        let mut paths = Vec::new();
        for summary in workspaces {
            if let Ok(detail) = store.get_workspace(&summary.id).await {
                for repo in detail.repositories {
                    let repo_path = PathBuf::from(&repo.path);
                    for env_file in repo.env_files {
                        if !is_env_template_file(&env_file) {
                            paths.push(repo_path.join(env_file));
                        }
                    }
                }
            }
        }
        Ok(self.load_env_files(paths).await)
    }
}

fn is_env_template_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".example") || lower.ends_with(".sample") || lower.ends_with(".template")
}

/// Redacts untrusted content fields of a [`HumanTaskItem`] before JSON
/// serialization, preserving IDs, timestamps, enum discriminants and schema keys.
pub fn redact_task_item(mut item: HumanTaskItem, secrets: &SecretRegistry) -> HumanTaskItem {
    let redactor = secrets.redactor();
    item.title = redactor.redact(&item.title);
    item.instructions_md = redactor.redact(&item.instructions_md);
    item.expected_response = redactor.redact(&item.expected_response);
    item.options = item
        .options
        .into_iter()
        .map(|opt| HumanTaskOption {
            id: opt.id,
            label: redactor.redact(&opt.label),
            description: opt.description.map(|d| redactor.redact(&d)),
        })
        .collect();
    item.response = item.response.map(|resp| HumanTaskResponse {
        selected_option: resp.selected_option,
        text: resp.text.map(|t| redactor.redact(&t)),
        data: resp.data.map(|v| redactor.redact_json(&v)),
    });
    item
}

/// Redacts untrusted string payloads inside a [`ServerNotification`] before JSON
/// serialization, leaving protocol enum discriminants (`level`, `status`, `kind`,
/// `featureStatus`) and JSON syntax untouched.
pub fn redact_notification(
    notification: ServerNotification,
    secrets: &SecretRegistry,
) -> ServerNotification {
    match notification {
        ServerNotification::SystemLog(mut params) => {
            let redactor = secrets.redactor();
            params.message = redactor.redact(&params.message);
            params.target = redactor.redact(&params.target);
            ServerNotification::SystemLog(params)
        }
        ServerNotification::TaskCreated(mut params) => {
            params.task = redact_task_item(params.task, secrets);
            ServerNotification::TaskCreated(params)
        }
        ServerNotification::TaskResolved(mut params) => {
            params.task = redact_task_item(params.task, secrets);
            ServerNotification::TaskResolved(params)
        }
        ServerNotification::ProvidersChanged(params) => {
            // ProviderInfo carries only normalized versions and closed enums, never free-form text.
            ServerNotification::ProvidersChanged(params)
        }
        ServerNotification::ChatEvent(mut params) => {
            params.event = redact_agent_event_info(params.event, secrets);
            ServerNotification::ChatEvent(params)
        }
        ServerNotification::ChatUpdated(mut params) => {
            params.chat.title = secrets.redact(&params.chat.title);
            ServerNotification::ChatUpdated(params)
        }
        ServerNotification::FeatureEvent(mut params) => {
            params.payload = secrets.redact_json(&params.payload);
            ServerNotification::FeatureEvent(params)
        }
        ServerNotification::FeatureUpdated(mut params) => {
            params.feature.title = secrets.redact(&params.feature.title);
            ServerNotification::FeatureUpdated(params)
        }
        ServerNotification::ActivityChanged(params) => ServerNotification::ActivityChanged(params),
        // Identifiers Kern made, timestamps and counters: no free-form text.
        ServerNotification::TurnActivity(params) => ServerNotification::TurnActivity(params),
        ServerNotification::TurnIdle(params) => ServerNotification::TurnIdle(params),
        ServerNotification::FeatureFinished(mut params) => {
            params.feature.title = secrets.redact(&params.feature.title);
            ServerNotification::FeatureFinished(params)
        }
    }
}

fn redact_agent_event_info(event: AgentEventInfo, secrets: &SecretRegistry) -> AgentEventInfo {
    let r = secrets.redactor();
    match event {
        AgentEventInfo::SessionStarted {
            session_id,
            provider,
            model,
        } => AgentEventInfo::SessionStarted {
            session_id: r.redact(&session_id),
            provider: r.redact(&provider),
            model: model.map(|m| r.redact(&m)),
        },
        AgentEventInfo::MessageDelta { text } => AgentEventInfo::MessageDelta {
            text: r.redact(&text),
        },
        AgentEventInfo::Message {
            role,
            text,
            structured_output,
        } => AgentEventInfo::Message {
            role,
            text: r.redact(&text),
            structured_output: structured_output.map(|v| r.redact_json(&v)),
        },
        AgentEventInfo::ToolStarted {
            call_id,
            name,
            input,
        } => AgentEventInfo::ToolStarted {
            call_id: r.redact(&call_id),
            name: r.redact(&name),
            input: r.redact_json(&input),
        },
        AgentEventInfo::ToolFinished {
            call_id,
            name,
            output,
            is_error,
        } => AgentEventInfo::ToolFinished {
            call_id: r.redact(&call_id),
            name: r.redact(&name),
            output: r.redact_json(&output),
            is_error,
        },
        AgentEventInfo::FileChanged { path, kind } => AgentEventInfo::FileChanged {
            path: r.redact(&path),
            kind,
        },
        AgentEventInfo::Request {
            request_id,
            kind,
            title,
            details,
            payload,
        } => AgentEventInfo::Request {
            request_id: r.redact(&request_id),
            kind,
            title: r.redact(&title),
            details: details.map(|d| r.redact(&d)),
            payload: r.redact_json(&payload),
        },
        AgentEventInfo::Usage { .. } | AgentEventInfo::UsageWarning { .. } => event,
        AgentEventInfo::ReasoningDelta { text } => AgentEventInfo::ReasoningDelta {
            text: r.redact(&text),
        },
        AgentEventInfo::Reasoning { text } => AgentEventInfo::Reasoning {
            text: r.redact(&text),
        },
        AgentEventInfo::CommandOutputDelta { call_id, text } => {
            AgentEventInfo::CommandOutputDelta {
                call_id: r.redact(&call_id),
                text: r.redact(&text),
            }
        }
        AgentEventInfo::PlanUpdated { entries } => AgentEventInfo::PlanUpdated {
            entries: entries
                .into_iter()
                .map(|mut entry| {
                    entry.text = r.redact(&entry.text);
                    entry
                })
                .collect(),
        },
        AgentEventInfo::TurnCompleted {
            session_id,
            final_text,
            structured_output,
        } => AgentEventInfo::TurnCompleted {
            session_id: r.redact(&session_id),
            final_text: r.redact(&final_text),
            structured_output: structured_output.map(|v| r.redact_json(&v)),
        },
        AgentEventInfo::TurnFailed {
            error_class,
            message,
            reset_at,
            exit_code,
        } => AgentEventInfo::TurnFailed {
            error_class,
            message: r.redact(&message),
            reset_at: reset_at.map(|s| r.redact(&s)),
            exit_code,
        },
    }
}

/// Redacts [`RpcError`] message and structured `data` values before JSON serialization.
pub fn redact_rpc_error(mut error: RpcError, secrets: &SecretRegistry) -> RpcError {
    let redactor = secrets.redactor();
    error.message = redactor.redact(&error.message);
    error.data = error.data.map(|v| redactor.redact_json(&v));
    error
}

/// Redacted output collected from an isolated child process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedCommandOutput {
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a child process with `env_clear()` and `policy` (never inheriting
/// `kernd`'s environment) and passes both stdout and stderr through [`StreamRedactor`].
pub async fn run_redacted_command(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    policy: &EnvPolicy,
    env_overrides: &BTreeMap<String, String>,
    secrets: &SecretRegistry,
) -> Result<RedactedCommandOutput, KerndError> {
    let host_env: BTreeMap<String, String> = std::env::vars().collect();
    let resolved_env = policy.resolve(&host_env, env_overrides);

    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let mut child = cmd.spawn()?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout was not piped"))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr was not piped"))?;

    let stdout_stream = secrets.stream();
    let stderr_stream = secrets.stream();

    let (stdout_res, stderr_res, status_res) = tokio::join!(
        read_and_redact_stream(stdout_pipe, stdout_stream, None),
        read_and_redact_stream(stderr_pipe, stderr_stream, None),
        child.wait(),
    );

    let stdout = stdout_res?;
    let stderr = stderr_res?;
    let status = status_res?;

    Ok(RedactedCommandOutput {
        status_code: status.code(),
        stdout,
        stderr,
    })
}

/// Runs a child process under `policy`, streams redacted chunks as `system.log`
/// notifications on `system` and `feature:<feature_id>`, and persists the redacted
/// output as an append-only event in `feature_events`.
#[allow(clippy::too_many_arguments)]
pub async fn run_feature_command_and_record(
    store: &store::Store,
    events: &EventBus,
    secrets: &SecretRegistry,
    feature_id: &str,
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    policy: &EnvPolicy,
    env_overrides: &BTreeMap<String, String>,
) -> Result<(RedactedCommandOutput, store::FeatureEvent), KerndError> {
    let host_env: BTreeMap<String, String> = std::env::vars().collect();
    let resolved_env = policy.resolve(&host_env, env_overrides);

    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(resolved_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let mut child = cmd.spawn()?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout was not piped"))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr was not piped"))?;

    let stdout_sink = Some(StreamSink {
        events: events.clone(),
        topics: vec![Topic::System, Topic::Feature(feature_id.to_owned())],
        level: LogLevel::Info,
        target: "kernd::child_process".to_owned(),
    });
    let stderr_sink = Some(StreamSink {
        events: events.clone(),
        topics: vec![Topic::System, Topic::Feature(feature_id.to_owned())],
        level: LogLevel::Warn,
        target: "kernd::child_process".to_owned(),
    });

    let (stdout_res, stderr_res, status_res) = tokio::join!(
        read_and_redact_stream(stdout_pipe, secrets.stream(), stdout_sink),
        read_and_redact_stream(stderr_pipe, secrets.stream(), stderr_sink),
        child.wait(),
    );

    let stdout = stdout_res?;
    let stderr = stderr_res?;
    let status = status_res?;

    let payload = secrets.redact_json(&serde_json::json!({
        "program": program,
        "exitCode": status.code(),
        "stdout": stdout,
        "stderr": stderr,
    }));
    let payload_json =
        serde_json::to_string(&payload).map_err(|err| std::io::Error::other(err.to_string()))?;

    let event = store
        .append_feature_event(feature_id, "command_output", &payload_json, None)
        .await?;

    Ok((
        RedactedCommandOutput {
            status_code: status.code(),
            stdout,
            stderr,
        },
        event,
    ))
}

struct StreamSink {
    events: EventBus,
    topics: Vec<Topic>,
    level: LogLevel,
    target: String,
}

impl StreamSink {
    fn emit(&self, message: &str) {
        if message.is_empty() {
            return;
        }
        let now_ms = i64::try_from(
            time::OffsetDateTime::now_utc()
                .unix_timestamp_nanos()
                .div_euclid(1_000_000),
        )
        .unwrap_or(0);
        let timestamp =
            format_rfc3339_ms(now_ms).unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_owned());
        self.events.publish(
            self.topics.clone(),
            ServerNotification::SystemLog(SystemLogParams {
                level: self.level,
                message: message.to_owned(),
                target: self.target.clone(),
                timestamp,
            }),
        );
    }
}

async fn read_and_redact_stream<R: AsyncRead + Unpin>(
    mut reader: R,
    mut redactor: StreamRedactor,
    sink: Option<StreamSink>,
) -> Result<String, std::io::Error> {
    let mut accumulated = String::new();
    let mut buf = [0_u8; 512];
    let mut utf8_carry: Vec<u8> = Vec::new();

    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        utf8_carry.extend_from_slice(&buf[..n]);

        // Decode the longest valid UTF-8 prefix, keeping trailing incomplete
        // multibyte sequences for the next read.
        let valid_up_to = match std::str::from_utf8(&utf8_carry) {
            Ok(_) => utf8_carry.len(),
            Err(err) => {
                if err.error_len().is_some() {
                    // Invalid UTF-8 byte sequence: decode lossily through the whole buffer.
                    let text = String::from_utf8_lossy(&utf8_carry).into_owned();
                    utf8_carry.clear();
                    let emitted = redactor.push(&text);
                    if !emitted.is_empty() {
                        if let Some(ref s) = sink {
                            s.emit(&emitted);
                        }
                        accumulated.push_str(&emitted);
                    }
                    continue;
                }
                err.valid_up_to()
            }
        };

        if valid_up_to > 0 {
            let chunk = String::from_utf8_lossy(&utf8_carry[..valid_up_to]).into_owned();
            utf8_carry.drain(..valid_up_to);
            let emitted = redactor.push(&chunk);
            if !emitted.is_empty() {
                if let Some(ref s) = sink {
                    s.emit(&emitted);
                }
                accumulated.push_str(&emitted);
            }
        }
    }

    if !utf8_carry.is_empty() {
        let tail = String::from_utf8_lossy(&utf8_carry).into_owned();
        let emitted = redactor.push(&tail);
        if !emitted.is_empty() {
            if let Some(ref s) = sink {
                s.emit(&emitted);
            }
            accumulated.push_str(&emitted);
        }
    }

    let final_tail = redactor.finish();
    if !final_tail.is_empty() {
        if let Some(ref s) = sink {
            s.emit(&final_tail);
        }
        accumulated.push_str(&final_tail);
    }

    Ok(accumulated)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn env_policy_child_process_never_inherits_unlisted_variables() {
        let secrets = SecretRegistry::new();
        let mut overrides = BTreeMap::new();
        overrides.insert("ALLOWED_CUSTOM".to_owned(), "visible-ok".to_owned());
        overrides.insert("KERND_TOKEN".to_owned(), "must-not-appear".to_owned());
        overrides.insert("UNLISTED_SECRET".to_owned(), "must-not-appear".to_owned());

        let policy = EnvPolicy::with_allowed(["ALLOWED_CUSTOM"]);
        let output = run_redacted_command("/usr/bin/env", &[], None, &policy, &overrides, &secrets)
            .await
            .unwrap();

        assert_eq!(output.status_code, Some(0));

        let mut received_keys = Vec::new();
        for line in output.stdout.lines() {
            if let Some((k, _)) = line.split_once('=') {
                received_keys.push(k.to_owned());
            }
        }

        assert!(
            output.stdout.contains("ALLOWED_CUSTOM=visible-ok"),
            "missing allowed var in: {}",
            output.stdout
        );
        assert!(
            !output.stdout.contains("KERND_TOKEN="),
            "KERND_TOKEN leaked into child env: {}",
            output.stdout
        );
        assert!(
            !output.stdout.contains("UNLISTED_SECRET="),
            "UNLISTED_SECRET leaked into child env: {}",
            output.stdout
        );
        for key in &received_keys {
            assert!(
                policy.is_permitted(key),
                "unexpected env var '{key}' inherited by child process"
            );
        }
    }

    #[tokio::test]
    async fn child_process_redaction_masks_dotenv_secret_in_event_bus_and_db() {
        let data_dir = tempfile::tempdir().unwrap();
        let db_path = data_dir.path().join("kern.db");
        let store = store::Store::open(&db_path).await.unwrap();
        let events = EventBus::new();
        let mut rx = events.subscribe();
        let secrets = SecretRegistry::new();

        let part_a = "kern_unit_env_";
        let part_b = "secret_7654321";
        let full_secret = [part_a, part_b].concat();

        let repo_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            repo_dir.path().join(".env"),
            format!("MY_API_SECRET={full_secret}\n"),
        )
        .unwrap();

        let loaded = secrets
            .load_repo_env_files(repo_dir.path(), &[".env".to_owned()])
            .await;
        assert_eq!(loaded, 1);

        let ws = store
            .create_workspace(store::NewWorkspace {
                name: "Secret Unit WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;
        let (feature, _) = store
            .create_running_feature_at(&ws.id, "Check redaction", "", "test", 1_700_000_000_000)
            .await
            .unwrap();

        let script = format!("printf 'val=%s' '{part_a}'; printf '%s\\n' '{part_b}'");
        let (output, event) = run_feature_command_and_record(
            &store,
            &events,
            &secrets,
            &feature.id,
            "/bin/sh",
            &["-c", &script],
            Some(repo_dir.path()),
            &EnvPolicy::minimal(),
            &BTreeMap::new(),
        )
        .await
        .unwrap();

        assert_eq!(output.status_code, Some(0));
        assert!(output.stdout.contains("[REDACTED]"));
        assert!(!output.stdout.contains(&full_secret));

        // Verify EventBus notification is redacted.
        let mut notif_text = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let ServerNotification::SystemLog(log) = ev.notification {
                notif_text.push_str(&log.message);
            }
        }
        assert!(
            notif_text.contains("[REDACTED]"),
            "notification text: {notif_text:?}"
        );
        assert!(!notif_text.contains(&full_secret));

        // Verify persisted event and kern.db file contain no raw secret bytes.
        assert!(event.payload_json.contains("[REDACTED]"));
        assert!(!event.payload_json.contains(&full_secret));

        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(store.pool())
            .await
            .unwrap();
        let db_bytes = std::fs::read(&db_path).unwrap();
        assert!(
            !db_bytes
                .windows(full_secret.len())
                .any(|w| w == full_secret.as_bytes()),
            "raw secret found in kern.db"
        );
    }
}
