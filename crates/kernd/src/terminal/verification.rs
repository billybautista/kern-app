//! Read-only verification console.
//!
//! F-12b's check runner keeps launching, cancelling and scoring the command.
//! While that command runs it should call [`VerificationCommandSink::begin`],
//! stream stdout and stderr through [`VerificationCommandSink::push_stdout`]
//! and [`VerificationCommandSink::push_stderr`], then
//! [`VerificationCommandSink::finish`] with the exit code (`None` when the
//! command was interrupted). `kernd` redacts each stream before retaining it.

use std::sync::Arc;

use crate::terminal::TerminalError;

/// Where a verification byte chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationStream {
    Stdout,
    Stderr,
}

/// One already-produced chunk. The runner does not launch a process here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationChunk {
    pub stream: VerificationStream,
    pub bytes: Vec<u8>,
}

/// Identity of one verification command attached to a feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRun {
    pub workspace_id: String,
    pub feature_id: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub command_id: String,
    pub label: String,
}

/// Connection point implemented by the in-memory terminal service.
pub trait VerificationCommandSink: Send + Sync {
    fn begin(&self, run: VerificationRun) -> Result<String, TerminalError>;
    fn push_stdout(&self, session_id: &str, bytes: &[u8]);
    fn push_stderr(&self, session_id: &str, bytes: &[u8]);
    fn finish(&self, session_id: &str, exit_code: Option<i32>);
}

/// Plays a scripted command through a [`VerificationCommandSink`].
///
/// This is the reference runner for F-14a tests and the shape F-12b should
/// follow when it owns a real process: begin, push each stream, finish.
pub struct ScriptedVerificationRunner {
    sink: Arc<dyn VerificationCommandSink>,
}

impl ScriptedVerificationRunner {
    pub fn new(sink: Arc<dyn VerificationCommandSink>) -> Self {
        Self { sink }
    }

    pub fn play(
        &self,
        run: VerificationRun,
        script: &[VerificationChunk],
        exit_code: Option<i32>,
    ) -> Result<String, TerminalError> {
        let session_id = self.sink.begin(run)?;
        for chunk in script {
            match chunk.stream {
                VerificationStream::Stdout => self.sink.push_stdout(&session_id, &chunk.bytes),
                VerificationStream::Stderr => self.sink.push_stderr(&session_id, &chunk.bytes),
            }
        }
        self.sink.finish(&session_id, exit_code);
        Ok(session_id)
    }
}
