//! Cancellation and process tracking shared by every supervised command.

use std::time::Duration;

use tokio::sync::watch;

/// Default gap between `SIGINT` and `SIGKILL` when closing a process group.
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(2);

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
