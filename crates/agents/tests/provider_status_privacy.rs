#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agents::{AgentProvider, AuthState, ClaudeProvider, CodexProvider, CursorProvider};
use tracing::instrument::WithSubscriber;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct MemoryLogWriter {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl MemoryLogWriter {
    fn contents(&self) -> String {
        let guard = self.buf.lock().unwrap();
        String::from_utf8_lossy(&guard).into_owned()
    }
}

struct BufGuard(Arc<Mutex<Vec<u8>>>);

impl io::Write for BufGuard {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut guard = self.0.lock().unwrap();
        guard.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for MemoryLogWriter {
    type Writer = BufGuard;

    fn make_writer(&'a self) -> Self::Writer {
        BufGuard(Arc::clone(&self.buf))
    }
}

fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

#[tokio::test]
async fn provider_status_privacy_strips_account_identity_normalizes_version_and_never_logs_raw_output()
 {
    let dir = tempfile::tempdir().unwrap();

    // Assemble synthetic account identity at runtime from parts.
    let email = ["alice", ".", "builder", "@", "acme-corp", ".", "example"].concat();
    let display_name = ["Alice", " ", "Builder"].concat();
    let org_name = ["Acme", " ", "Org", "-", "9000"].concat();
    let status_line = format!("Logged in as {email} ({display_name}, org {org_name})");

    let claude_bin = write_executable_script(
        dir.path(),
        "fake-claude-privacy.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then\n\
               printf 'claude 1.2.3 (Claude Code extra-banner {org_name})\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"${{1:-}}\" = \"auth\" ] && [ \"${{2:-}}\" = \"status\" ]; then\n\
               printf '%s\\n' '{status_line}'\n\
               exit 0\n\
             fi\n\
             exit 2\n",
        ),
    );
    let codex_bin = write_executable_script(
        dir.path(),
        "fake-codex-privacy.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then\n\
               printf 'codex-cli 0.42.1-fixture (build {display_name})\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"${{1:-}}\" = \"login\" ] && [ \"${{2:-}}\" = \"status\" ]; then\n\
               printf '%s\\n' '{status_line}'\n\
               exit 0\n\
             fi\n\
             exit 2\n",
        ),
    );
    let cursor_bin = write_executable_script(
        dir.path(),
        "fake-cursor-privacy.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then\n\
               printf 'cursor-agent 0.99.0-fixture ({email})\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"${{1:-}}\" = \"status\" ]; then\n\
               printf '%s\\n' '{status_line}'\n\
               exit 0\n\
             fi\n\
             exit 2\n",
        ),
    );

    let log_writer = MemoryLogWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(log_writer.clone())
        .finish();

    let claude = ClaudeProvider::with_binary(&claude_bin);
    let codex = CodexProvider::with_binary(&codex_bin);
    let cursor = CursorProvider::with_binary(&cursor_bin);

    let (claude_status, codex_status, cursor_status) = async {
        let s1 = claude.status().await.unwrap();
        let s2 = codex.status().await.unwrap();
        let s3 = cursor.status().await.unwrap();
        (s1, s2, s3)
    }
    .with_subscriber(subscriber)
    .await;

    assert!(claude_status.installed);
    assert_eq!(claude_status.authenticated, AuthState::Authenticated);
    assert_eq!(claude_status.version.as_deref(), Some("1.2.3"));
    assert_eq!(claude_status.status_note, None);

    assert!(codex_status.installed);
    assert_eq!(codex_status.authenticated, AuthState::Authenticated);
    assert_eq!(codex_status.version.as_deref(), Some("0.42.1-fixture"));
    assert_eq!(codex_status.status_note, None);

    assert!(cursor_status.installed);
    assert_eq!(cursor_status.authenticated, AuthState::Authenticated);
    assert_eq!(cursor_status.version.as_deref(), Some("0.99.0-fixture"));
    assert_eq!(cursor_status.status_note, None);

    let all_statuses =
        serde_json::to_string(&[claude_status, codex_status, cursor_status]).unwrap();
    for forbidden in [&email, &display_name, &org_name, &"@".to_owned()] {
        assert!(
            !all_statuses.contains(forbidden),
            "ProviderStatus leaked '{forbidden}': {all_statuses}"
        );
    }

    let captured_logs = log_writer.contents();
    for forbidden in [&email, &display_name, &org_name, &"@".to_owned()] {
        assert!(
            !captured_logs.contains(forbidden),
            "tracing logs leaked '{forbidden}': {captured_logs}"
        );
    }
}
