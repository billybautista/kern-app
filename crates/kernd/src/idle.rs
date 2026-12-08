//! Exit when nobody uses `kernd`: no connected client and no running work.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use crate::rpc::RpcContext;

/// Idle time after which `--exit-when-idle` ends the process.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Number of open WebSocket connections.
#[derive(Debug, Clone, Default)]
pub struct ClientCounter(Arc<AtomicUsize>);

impl ClientCounter {
    pub fn connect(&self) -> ClientGuard {
        self.0.fetch_add(1, Ordering::SeqCst);
        ClientGuard(Arc::clone(&self.0))
    }

    pub fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Keeps one connection counted while it lives.
#[derive(Debug)]
pub struct ClientGuard(Arc<AtomicUsize>);

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Resolves once `timeout` has passed with no client and no running work.
/// A failed store read counts as busy: it never ends a `kernd` by mistake.
pub async fn wait_until_idle(ctx: Arc<RpcContext>, timeout: Duration) {
    let poll = (timeout / 4).clamp(Duration::from_millis(50), Duration::from_secs(5));
    let mut idle_since: Option<Instant> = None;
    loop {
        tokio::time::sleep(poll).await;
        let busy = ctx.clients.count() > 0 || ctx.store.has_running_work().await.unwrap_or(true);
        if busy {
            idle_since = None;
            continue;
        }
        let since = *idle_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= timeout {
            return;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn counter_tracks_open_guards() {
        let counter = ClientCounter::default();
        let first = counter.connect();
        let second = counter.connect();
        assert_eq!(counter.count(), 2);
        drop(first);
        assert_eq!(counter.count(), 1);
        drop(second);
        assert_eq!(counter.count(), 0);
    }
}
