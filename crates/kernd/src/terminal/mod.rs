//! In-memory PTY sessions and read-only verification consoles.
//!
//! Scrollback stays in the daemon process. It is redacted before it is stored
//! and is never written to SQLite, logs or prompts.

mod decode;
mod pty;
mod scrollback;
mod verification;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kern_core::{Redactor, StreamRedactor};
use protocol::{TerminalChunk, TerminalSessionInfo, TerminalSessionKind, TerminalSessionStatus};
use tokio::sync::Notify;

use decode::Utf8Decoder;
pub use scrollback::{MAX_RETAINED_BYTES, PAGE_BYTES};
pub use verification::{
    ScriptedVerificationRunner, VerificationChunk, VerificationCommandSink, VerificationRun,
    VerificationStream,
};

const WRITE_LIMIT: usize = 64 * 1024;
const CLOSE_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("terminal session not found")]
    NotFound,
    #[error("verification sessions are read-only")]
    ReadOnly,
    #[error("terminal session is not running")]
    NotRunning,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Io(String),
}

#[derive(Debug, Clone)]
pub struct OpenPtyRequest {
    pub workspace_id: String,
    pub repo_id: String,
    pub feature_id: Option<String>,
    pub label: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRead {
    pub session: TerminalSessionInfo,
    pub chunks: Vec<TerminalChunk>,
    pub next_seq: u64,
    pub truncated: bool,
    pub has_more: bool,
}

enum OutputStream {
    Pty,
    Stdout,
    Stderr,
}

struct StreamPipe {
    decoder: Utf8Decoder,
    redactor: Option<StreamRedactor>,
}

impl StreamPipe {
    fn new(redactor: &Redactor) -> Self {
        Self {
            decoder: Utf8Decoder::default(),
            redactor: Some(redactor.stream()),
        }
    }

    fn push(&mut self, bytes: &[u8], scrollback: &mut scrollback::Scrollback) {
        let text = self.decoder.push(bytes);
        self.push_text(&text, scrollback);
    }

    fn push_text(&mut self, text: &str, scrollback: &mut scrollback::Scrollback) {
        if text.is_empty() {
            return;
        }
        let Some(redactor) = self.redactor.as_mut() else {
            return;
        };
        let safe = redactor.push(text);
        if !safe.is_empty() {
            scrollback.append(safe);
        }
    }

    fn finish(&mut self, scrollback: &mut scrollback::Scrollback) {
        let tail = self.decoder.finish();
        self.push_text(&tail, scrollback);
        if let Some(redactor) = self.redactor.take() {
            let rest = redactor.finish();
            if !rest.is_empty() {
                scrollback.append(rest);
            }
        }
    }
}

struct PtyIo {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    child: Mutex<Option<Box<dyn portable_pty::Child + Send + Sync>>>,
}

struct Session {
    info: TerminalSessionInfo,
    scrollback: scrollback::Scrollback,
    streams: HashMap<u8, StreamPipe>,
    pty: Option<Arc<PtyIo>>,
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
    drained: Arc<DrainFlag>,
}

struct DrainFlag {
    done: AtomicBool,
    notify: Notify,
}

impl DrainFlag {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: AtomicBool::new(false),
            notify: Notify::new(),
        })
    }

    fn signal(&self) {
        self.done.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    async fn wait(&self) {
        let notified = self.notify.notified();
        if self.done.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

/// Process-local terminal and verification sessions.
pub struct TerminalService {
    sessions: Mutex<HashMap<String, Session>>,
    redactor: Redactor,
}

impl std::fmt::Debug for TerminalService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = lock_map(&self.sessions).len();
        formatter
            .debug_struct("TerminalService")
            .field("sessions", &count)
            .finish()
    }
}

impl TerminalService {
    pub fn new(redactor: Redactor) -> Arc<Self> {
        Arc::new(Self {
            sessions: Mutex::new(HashMap::new()),
            redactor,
        })
    }

    pub async fn open_pty(
        self: &Arc<Self>,
        request: OpenPtyRequest,
    ) -> Result<TerminalSessionInfo, TerminalError> {
        validate_size(request.cols, request.rows)?;
        let cwd = request.cwd.clone();
        let cols = request.cols;
        let rows = request.rows;
        let opened = tokio::task::spawn_blocking(move || pty::spawn_shell(&cwd, cols, rows))
            .await
            .map_err(|err| TerminalError::Io(err.to_string()))??;
        self.attach_pty(request, opened).await
    }

    pub fn open_verification(
        &self,
        run: VerificationRun,
    ) -> Result<TerminalSessionInfo, TerminalError> {
        if run.label.trim().is_empty() || run.command_id.trim().is_empty() {
            return Err(TerminalError::Invalid(
                "verification label and command id are required".to_owned(),
            ));
        }
        let id = new_id();
        let info = TerminalSessionInfo {
            id: id.clone(),
            workspace_id: run.workspace_id,
            repo_id: run.repo_id,
            feature_id: Some(run.feature_id),
            kind: TerminalSessionKind::Verification,
            label: run.label,
            status: TerminalSessionStatus::Running,
            exit_code: None,
            step_id: Some(run.step_id),
            cycle: Some(run.cycle),
            command_id: Some(run.command_id),
        };
        let mut streams = HashMap::new();
        streams.insert(
            stream_key(OutputStream::Stdout),
            StreamPipe::new(&self.redactor),
        );
        streams.insert(
            stream_key(OutputStream::Stderr),
            StreamPipe::new(&self.redactor),
        );
        lock_map(&self.sessions).insert(
            id,
            Session {
                info: info.clone(),
                scrollback: scrollback::Scrollback::default(),
                streams,
                pty: None,
                reader: Mutex::new(None),
                drained: DrainFlag::new(),
            },
        );
        Ok(info)
    }

    pub fn list(
        &self,
        workspace_id: &str,
        repo_id: Option<&str>,
        feature_id: Option<&str>,
    ) -> Vec<TerminalSessionInfo> {
        let mut sessions: Vec<_> = lock_map(&self.sessions)
            .values()
            .filter(|session| session.info.workspace_id == workspace_id)
            .filter(|session| repo_id.is_none_or(|id| session.info.repo_id == id))
            .filter(|session| match feature_id {
                None => true,
                Some(id) => session.info.feature_id.as_deref() == Some(id),
            })
            .map(|session| session.info.clone())
            .collect();
        sessions.sort_by(|left, right| left.id.cmp(&right.id));
        sessions
    }

    pub fn read(
        &self,
        session_id: &str,
        after_seq: Option<u64>,
    ) -> Result<TerminalRead, TerminalError> {
        let sessions = lock_map(&self.sessions);
        let session = sessions.get(session_id).ok_or(TerminalError::NotFound)?;
        let page = session.scrollback.read(after_seq, PAGE_BYTES);
        Ok(TerminalRead {
            session: session.info.clone(),
            chunks: page.chunks,
            next_seq: page.next_seq,
            truncated: page.truncated,
            has_more: page.has_more,
        })
    }

    pub async fn write(&self, session_id: &str, text: &str) -> Result<(), TerminalError> {
        if text.len() > WRITE_LIMIT {
            return Err(TerminalError::Invalid(
                "terminal write exceeds 64 KiB".to_owned(),
            ));
        }
        let pty = self.running_pty(session_id)?;
        let owned = text.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut writer = lock_mutex(&pty.writer);
            writer
                .write_all(owned.as_bytes())
                .map_err(|err| TerminalError::Io(err.to_string()))?;
            writer
                .flush()
                .map_err(|err| TerminalError::Io(err.to_string()))
        })
        .await
        .map_err(|err| TerminalError::Io(err.to_string()))?
    }

    pub async fn resize(
        &self,
        session_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        validate_size(cols, rows)?;
        let pty = self.running_pty(session_id)?;
        tokio::task::spawn_blocking(move || {
            let master = lock_mutex(&pty.master);
            pty::resize_master(master.as_ref(), cols, rows)
        })
        .await
        .map_err(|err| TerminalError::Io(err.to_string()))?
    }

    pub async fn close(&self, session_id: &str) -> Result<(), TerminalError> {
        let (kind, status, pty, drained, reader) = {
            let sessions = lock_map(&self.sessions);
            let session = sessions.get(session_id).ok_or(TerminalError::NotFound)?;
            if session.info.kind == TerminalSessionKind::Verification {
                return Err(TerminalError::ReadOnly);
            }
            (
                session.info.kind,
                session.info.status,
                session.pty.clone(),
                Arc::clone(&session.drained),
                session.reader.lock().ok().and_then(|mut slot| slot.take()),
            )
        };
        let _ = (kind, status);
        if let Some(pty) = pty {
            let child = lock_mutex(&pty.child).take();
            if let Some(mut child) = child {
                let _ = tokio::task::spawn_blocking(move || stop_child(child.as_mut())).await;
            }
        }
        if !drained.done.load(Ordering::SeqCst) {
            let _ = tokio::time::timeout(CLOSE_WAIT, drained.wait()).await;
        }
        if let Some(handle) = reader {
            let _ = tokio::task::spawn_blocking(move || handle.join()).await;
        }
        self.finish_session(session_id, None, TerminalSessionStatus::Closed);
        Ok(())
    }

    pub async fn shutdown(&self) {
        let ids: Vec<String> = lock_map(&self.sessions)
            .iter()
            .filter(|(_, session)| session.info.kind == TerminalSessionKind::Pty)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let _ = self.close(&id).await;
        }
    }

    pub fn push_output(&self, session_id: &str, stream: VerificationStream, bytes: &[u8]) {
        let output = match stream {
            VerificationStream::Stdout => OutputStream::Stdout,
            VerificationStream::Stderr => OutputStream::Stderr,
        };
        self.push_bytes(session_id, output, bytes);
    }

    pub fn finish_verification(&self, session_id: &str, exit_code: Option<i32>) {
        self.finish_session(session_id, exit_code, TerminalSessionStatus::Exited);
    }

    async fn attach_pty(
        self: &Arc<Self>,
        request: OpenPtyRequest,
        opened: pty::OpenedPty,
    ) -> Result<TerminalSessionInfo, TerminalError> {
        let id = new_id();
        let info = TerminalSessionInfo {
            id: id.clone(),
            workspace_id: request.workspace_id,
            repo_id: request.repo_id,
            feature_id: request.feature_id,
            kind: TerminalSessionKind::Pty,
            label: request.label,
            status: TerminalSessionStatus::Running,
            exit_code: None,
            step_id: None,
            cycle: None,
            command_id: None,
        };
        let io = Arc::new(PtyIo {
            writer: Mutex::new(opened.writer),
            master: Mutex::new(opened.master),
            child: Mutex::new(Some(opened.child)),
        });
        let drained = DrainFlag::new();
        let mut streams = HashMap::new();
        streams.insert(
            stream_key(OutputStream::Pty),
            StreamPipe::new(&self.redactor),
        );
        lock_map(&self.sessions).insert(
            id.clone(),
            Session {
                info: info.clone(),
                scrollback: scrollback::Scrollback::default(),
                streams,
                pty: Some(Arc::clone(&io)),
                reader: Mutex::new(None),
                drained: Arc::clone(&drained),
            },
        );

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let reader = opened.reader;
        let join = std::thread::Builder::new()
            .name("kern-pty".to_owned())
            .spawn(move || read_pty(reader, tx))
            .map_err(|err| TerminalError::Io(err.to_string()))?;
        if let Some(session) = lock_map(&self.sessions).get(&id) {
            *lock_mutex(&session.reader) = Some(join);
        }

        let service = Arc::clone(self);
        let session_id = id.clone();
        tokio::spawn(async move {
            while let Some(bytes) = rx.recv().await {
                service.push_bytes(&session_id, OutputStream::Pty, &bytes);
            }
            let code = wait_pty_child(&io).await;
            service.finish_session(&session_id, code, TerminalSessionStatus::Exited);
            if let Some(session) = lock_map(&service.sessions).get(&session_id) {
                session.drained.signal();
            }
        });
        Ok(info)
    }

    fn push_bytes(&self, session_id: &str, stream: OutputStream, bytes: &[u8]) {
        let mut sessions = lock_map(&self.sessions);
        let Some(session) = sessions.get_mut(session_id) else {
            return;
        };
        if session.info.status != TerminalSessionStatus::Running
            && session.info.kind == TerminalSessionKind::Pty
        {
            return;
        }
        let key = stream_key(stream);
        if let Some(pipe) = session.streams.get_mut(&key) {
            pipe.push(bytes, &mut session.scrollback);
        }
    }

    fn finish_session(
        &self,
        session_id: &str,
        exit_code: Option<i32>,
        status: TerminalSessionStatus,
    ) {
        let mut sessions = lock_map(&self.sessions);
        let Some(session) = sessions.get_mut(session_id) else {
            return;
        };
        for pipe in session.streams.values_mut() {
            pipe.finish(&mut session.scrollback);
        }
        if session.info.status == TerminalSessionStatus::Closed {
            return;
        }
        if status == TerminalSessionStatus::Closed
            || session.info.status == TerminalSessionStatus::Running
        {
            session.info.status = status;
        }
        if exit_code.is_some() && session.info.exit_code.is_none() {
            session.info.exit_code = exit_code;
        }
    }

    fn running_pty(&self, session_id: &str) -> Result<Arc<PtyIo>, TerminalError> {
        let sessions = lock_map(&self.sessions);
        let session = sessions.get(session_id).ok_or(TerminalError::NotFound)?;
        ensure_running_pty(session)?;
        session
            .pty
            .as_ref()
            .map(Arc::clone)
            .ok_or(TerminalError::NotRunning)
    }
}

fn ensure_running_pty(session: &Session) -> Result<(), TerminalError> {
    if session.info.kind != TerminalSessionKind::Pty {
        return Err(TerminalError::ReadOnly);
    }
    if session.info.status != TerminalSessionStatus::Running {
        return Err(TerminalError::NotRunning);
    }
    Ok(())
}

fn read_pty(mut reader: Box<dyn Read + Send>, tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if tx.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

async fn wait_pty_child(io: &Arc<PtyIo>) -> Option<i32> {
    let mut child = lock_mutex(&io.child).take()?;
    tokio::task::spawn_blocking(move || child.wait().ok().and_then(exit_code))
        .await
        .ok()
        .flatten()
}

fn stop_child(child: &mut (dyn portable_pty::Child + Send + Sync)) {
    let _ = child.kill();
    let _ = child.wait();
}

fn exit_code(status: portable_pty::ExitStatus) -> Option<i32> {
    i32::try_from(status.exit_code()).ok()
}

fn stream_key(stream: OutputStream) -> u8 {
    match stream {
        OutputStream::Pty => 0,
        OutputStream::Stdout => 1,
        OutputStream::Stderr => 2,
    }
}

fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}

fn validate_size(cols: u16, rows: u16) -> Result<(), TerminalError> {
    if (1..=1000).contains(&cols) && (1..=1000).contains(&rows) {
        Ok(())
    } else {
        Err(TerminalError::Invalid(
            "cols and rows must be between 1 and 1000".to_owned(),
        ))
    }
}

fn lock_map(mutex: &Mutex<HashMap<String, Session>>) -> MutexGuard<'_, HashMap<String, Session>> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl VerificationCommandSink for TerminalService {
    fn begin(&self, run: VerificationRun) -> Result<String, TerminalError> {
        Ok(self.open_verification(run)?.id)
    }

    fn push_stdout(&self, session_id: &str, bytes: &[u8]) {
        self.push_output(session_id, VerificationStream::Stdout, bytes);
    }

    fn push_stderr(&self, session_id: &str, bytes: &[u8]) {
        self.push_output(session_id, VerificationStream::Stderr, bytes);
    }

    fn finish(&self, session_id: &str, exit_code: Option<i32>) {
        self.finish_verification(session_id, exit_code);
    }
}
