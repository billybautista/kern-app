use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::error::KerndError;

/// SIGTERM/SIGINT listeners. Build it before announcing readiness so a signal
/// sent right after the `ready` line is never handled by the default action.
pub struct ShutdownSignals {
    terminate: Signal,
    interrupt: Signal,
}

impl ShutdownSignals {
    pub fn install() -> Result<Self, KerndError> {
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    /// Resolves when SIGTERM or SIGINT arrives.
    pub async fn wait(mut self) {
        let name = tokio::select! {
            _ = self.terminate.recv() => "SIGTERM",
            _ = self.interrupt.recv() => "SIGINT",
        };
        tracing::info!(signal = name, "shutdown requested");
    }
}
