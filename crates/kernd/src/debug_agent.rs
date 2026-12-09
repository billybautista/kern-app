//! Implementation of `kernd debug-agent <provider> "<prompt>"`.
//!
//! Executes a single agent turn without requiring `KERND_TOKEN`, opening SQLite,
//! or starting the WebSocket server. Loads any local `.env*` files in the target
//! working directory strictly into memory to reinforce redaction and streams
//! normalized, redacted [`agents::AgentEvent`] JSON lines to stdout.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestResponse,
    AntigravityProvider, ClaudeProvider, CodexProvider, CursorProvider, FakeProvider,
    PermissionMode, SessionRequest, TurnInput,
};
use kern_core::{EnvPolicy, Redactor, RedactorBuilder};

use crate::cli::{DebugAgentArgs, DebugPermissionMode};

/// Errors returned while setting up or running `kernd debug-agent`.
#[derive(Debug, thiserror::Error)]
pub enum DebugAgentError {
    #[error(
        "unsupported debug-agent provider '{0}' (expected 'claude', 'codex', 'cursor', 'antigravity', or 'fake')"
    )]
    UnsupportedProvider(String),

    #[error("provider 'fake' requires --fixture <path.jsonl>")]
    MissingFixture,

    #[error("agent error: {0}")]
    Agent(#[from] AgentError),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Runs a single agent turn, streaming redacted JSONL events to stdout.
pub async fn run_debug_agent(args: DebugAgentArgs) -> Result<ExitCode, DebugAgentError> {
    let cwd = match args.cwd {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };

    let redactor = build_debug_redactor(&cwd).await;
    let provider = build_provider(&args.provider, args.binary, args.fixture)?;

    let mut request = SessionRequest::new("debug-agent", &cwd);
    request.permission_mode = match args.permission {
        DebugPermissionMode::Read => PermissionMode::ReadOnly,
        DebugPermissionMode::Write => PermissionMode::WorkspaceWrite,
    };
    if request.permission_mode == PermissionMode::WorkspaceWrite {
        request.writable_roots = vec![cwd.clone()];
    }
    request.env_policy = EnvPolicy::minimal();
    request.model = args.model;
    request.timeout = Duration::from_secs(args.timeout_secs.max(1));
    request.redactor = redactor.clone();

    let handle = provider.open_session(request).await?;
    let mut stream = provider
        .start_turn(&handle, TurnInput::new(args.prompt))
        .await?;

    let mut saw_completed = false;
    let mut saw_failed = false;
    let mut interrupted = false;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                interrupted = true;
                let _ = provider.interrupt_turn(&handle).await;
                break;
            }
            next = stream.next() => {
                match next {
                    Some(Ok(event)) => {
                        match &event {
                            AgentEvent::TurnCompleted { .. } => saw_completed = true,
                            AgentEvent::TurnFailed { .. } => saw_failed = true,
                            _ => {}
                        }
                        write_event_line(&event)?;
                        if let AgentEvent::Request { request_id, .. } = event {
                            let decision = match args.permission {
                                DebugPermissionMode::Read => AgentRequestDecision::Deny,
                                DebugPermissionMode::Write => AgentRequestDecision::Approve,
                            };
                            let _ = provider
                                .respond_to_request(
                                    &handle,
                                    AgentRequestResponse {
                                        request_id,
                                        decision,
                                        text: None,
                                        payload: None,
                                    },
                                )
                                .await;
                        }
                    }
                    Some(Err(err)) => {
                        let redacted_msg = redactor.redact(&err.to_string());
                        let mut stderr = std::io::stderr().lock();
                        let _ = writeln!(stderr, "debug-agent error: {redacted_msg}");
                        saw_failed = true;
                        break;
                    }
                    None => break,
                }
            }
        }
    }

    let _ = provider.close(handle).await;

    if interrupted {
        Ok(ExitCode::from(130))
    } else if saw_failed || !saw_completed {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn build_provider(
    name: &str,
    binary: Option<PathBuf>,
    fixture: Option<PathBuf>,
) -> Result<Arc<dyn AgentProvider>, DebugAgentError> {
    match name.to_ascii_lowercase().as_str() {
        "claude" => {
            let provider = match binary {
                Some(bin) => ClaudeProvider::with_binary(bin),
                None => ClaudeProvider::new(),
            };
            Ok(Arc::new(provider))
        }
        "codex" => {
            let provider = match binary {
                Some(bin) => CodexProvider::with_binary(bin),
                None => CodexProvider::new(),
            };
            Ok(Arc::new(provider))
        }
        "cursor" => {
            let provider = match binary {
                Some(bin) => CursorProvider::with_binary(bin),
                None => CursorProvider::new(),
            };
            Ok(Arc::new(provider))
        }
        "antigravity" => {
            let provider = match binary {
                Some(bin) => AntigravityProvider::with_binary(bin),
                None => AntigravityProvider::new(),
            };
            Ok(Arc::new(provider))
        }
        "fake" => {
            let path = fixture.ok_or(DebugAgentError::MissingFixture)?;
            Ok(Arc::new(FakeProvider::from_jsonl_path(path)))
        }
        _ => Err(DebugAgentError::UnsupportedProvider(name.to_owned())),
    }
}

fn write_event_line(event: &AgentEvent) -> Result<(), std::io::Error> {
    let encoded =
        serde_json::to_string(event).map_err(|err| std::io::Error::other(err.to_string()))?;
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{encoded}")?;
    stdout.flush()?;
    Ok(())
}

/// Loads `.env*` files from `cwd` strictly into memory to reinforce secret redaction.
async fn build_debug_redactor(cwd: &Path) -> Redactor {
    let dir = cwd.to_path_buf();
    let contents = tokio::task::spawn_blocking(move || read_dotenv_files_in_dir(&dir))
        .await
        .unwrap_or_default();

    let mut builder = RedactorBuilder::new();
    for content in &contents {
        builder.add_dotenv_content(content);
    }
    if let Ok(token) = std::env::var("KERND_TOKEN")
        && !token.trim().is_empty()
    {
        builder.add_secret(&token);
    }
    builder.build()
}

fn read_dotenv_files_in_dir(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut contents = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !is_dotenv_secret_file(&name) {
            continue;
        }
        if entry.path().is_file()
            && let Ok(text) = std::fs::read_to_string(entry.path())
        {
            contents.push(text);
        }
    }
    contents
}

fn is_dotenv_secret_file(name: &str) -> bool {
    if name != ".env" && !name.starts_with(".env.") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !lower.ends_with(".example") && !lower.ends_with(".sample") && !lower.ends_with(".template")
}
