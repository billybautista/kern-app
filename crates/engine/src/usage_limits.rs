//! Providers that reached their usage limit, and the turns that wait for them.
//!
//! The limits live in memory: after a restart a turn may try once and learn the
//! limit again. A feature that waits stays `running`, like one that waits in the
//! work queue, so the execution clock treats both the same way.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kern_core::parse_rfc3339_ms;
use tokio::sync::{Notify, mpsc};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::feature_runner::RunnerCommand;

/// Wait when the provider gives no usable reset time.
pub const FIRST_GUESS_MS: i64 = 5 * 60 * 1000;
/// The guess doubles each time the limit repeats, up to this.
pub const MAX_GUESS_MS: i64 = 60 * 60 * 1000;

/// The clock of a sleep stops while the machine sleeps and the reset time does
/// not, so the wait looks at the time of day at least this often.
const RECHECK: Duration = Duration::from_secs(30);

/// How long to wait when the provider gave no usable reset time and the limit
/// has been hit `strikes` times in a row.
pub fn guess_wait_ms(strikes: u32) -> i64 {
    let doublings = strikes.saturating_sub(1).min(16);
    FIRST_GUESS_MS
        .saturating_mul(1_i64 << doublings)
        .min(MAX_GUESS_MS)
}

/// A reset time in the future, if the provider gave one.
pub fn usable_reset_ms(reset_at: Option<&str>, now_ms: i64) -> Option<i64> {
    let reset = reset_at.and_then(|text| parse_rfc3339_ms(text.trim()).ok())?;
    (reset > now_ms).then_some(reset)
}

#[derive(Debug, Default)]
struct ProviderLimit {
    until_ms: i64,
    /// Limits in a row without a turn that worked in between.
    strikes: u32,
}

struct Waiting {
    provider: String,
    until_ms: i64,
}

#[derive(Default)]
struct State {
    providers: HashMap<String, ProviderLimit>,
    waiting: HashMap<String, Waiting>,
}

#[derive(Clone, Default)]
pub struct UsageLimits {
    state: Arc<Mutex<State>>,
    changed: Arc<Notify>,
}

impl std::fmt::Debug for UsageLimits {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("UsageLimits")
    }
}

impl UsageLimits {
    fn lock(&self) -> MutexGuard<'_, State> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// A turn of `provider` hit the limit. Returns until when it is limited.
    ///
    /// A limit that is still active is kept: several turns of the provider fail
    /// together and that is one limit, not a repeat.
    pub fn record(&self, provider: &str, reset_at: Option<&str>, now_ms: i64) -> i64 {
        let mut state = self.lock();
        let limit = state.providers.entry(provider.to_owned()).or_default();
        if limit.until_ms > now_ms {
            return limit.until_ms;
        }
        limit.until_ms = match usable_reset_ms(reset_at, now_ms) {
            Some(reset) => {
                limit.strikes = 0;
                reset
            }
            None => {
                limit.strikes = limit.strikes.saturating_add(1);
                now_ms.saturating_add(guess_wait_ms(limit.strikes))
            }
        };
        let until = limit.until_ms;
        drop(state);
        self.wake();
        until
    }

    /// A turn of `provider` worked: the next limit starts guessing from the beginning.
    pub fn note_success(&self, provider: &str) {
        if let Some(limit) = self.lock().providers.get_mut(provider) {
            limit.strikes = 0;
        }
    }

    /// Until when `provider` is limited, if it still is.
    pub fn limited_until(&self, provider: &str, now_ms: i64) -> Option<i64> {
        self.lock()
            .providers
            .get(provider)
            .map(|limit| limit.until_ms)
            .filter(|until| *until > now_ms)
    }

    /// What the feature waits for: provider and the end of the wait.
    pub fn waiting(&self, feature_id: &str) -> Option<(String, i64)> {
        self.lock()
            .waiting
            .get(feature_id)
            .map(|item| (item.provider.clone(), item.until_ms))
    }

    fn set_waiting(&self, feature_id: &str, provider: &str, until_ms: i64) -> bool {
        let mut state = self.lock();
        let next = Waiting {
            provider: provider.to_owned(),
            until_ms,
        };
        let same = state
            .waiting
            .get(feature_id)
            .is_some_and(|item| item.provider == next.provider && item.until_ms == next.until_ms);
        state.waiting.insert(feature_id.to_owned(), next);
        !same
    }

    pub(crate) fn clear_waiting(&self, feature_id: &str) -> bool {
        self.lock().waiting.remove(feature_id).is_some()
    }

    /// Makes every waiting turn look again: the clock moved or a model changed.
    pub fn wake(&self) {
        self.changed.notify_waiters();
    }
}

/// Takes the feature off the waiting list when the wait ends, however it ends:
/// cancelling a feature drops its runner in the middle of the wait.
struct WaitingGuard<'a> {
    limits: &'a UsageLimits,
    feature_id: &'a str,
}

impl Drop for WaitingGuard<'_> {
    fn drop(&mut self) {
        self.limits.clear_waiting(self.feature_id);
    }
}

/// The feature was paused or cancelled while it waited for a provider.
pub(crate) enum Halted {
    Paused,
    Cancelled,
}

/// Waits until the provider of the next turn is not limited, without holding a
/// slot. `current_provider` is asked again whenever something changes, because
/// the user can pick another model for the task while it waits.
///
/// Returns the provider to use.
pub(crate) async fn wait_out_limits<F, Fut>(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    mut current_provider: F,
) -> Result<Result<String, Halted>, EngineError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<String, EngineError>>,
{
    let limits = &shared.usage_limits;
    let _guard = WaitingGuard { limits, feature_id };
    let outcome = loop {
        let changed = limits.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let provider = current_provider().await?;
        let now = shared.clock.now_ms();
        let Some(until) = limits.limited_until(&provider, now) else {
            break Ok(provider);
        };
        if limits.set_waiting(feature_id, &provider, until) {
            crate::work_queue::publish_queue_change(shared, feature_id).await;
        }
        let remaining = u64::try_from(until.saturating_sub(now)).unwrap_or(0);
        tokio::select! {
            () = &mut changed => {}
            () = tokio::time::sleep(Duration::from_millis(remaining).min(RECHECK)) => {}
            command = cmd_rx.recv() => match command {
                Some(RunnerCommand::Cancel) | None => break Err(Halted::Cancelled),
                Some(RunnerCommand::Pause) => break Err(Halted::Paused),
                Some(
                    RunnerCommand::Resume
                    | RunnerCommand::TaskResolved { .. }
                    | RunnerCommand::BriefMessage { .. },
                ) => {}
            },
        }
    };
    if limits.clear_waiting(feature_id) {
        crate::work_queue::publish_queue_change(shared, feature_id).await;
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guess_starts_at_five_minutes_and_doubles_up_to_an_hour() {
        let minutes: Vec<i64> = (1..=6)
            .map(|strikes| guess_wait_ms(strikes) / 60_000)
            .collect();
        assert_eq!(minutes, [5, 10, 20, 40, 60, 60]);
        assert_eq!(guess_wait_ms(u32::MAX), MAX_GUESS_MS);
    }

    #[test]
    fn a_reset_time_in_the_past_or_unreadable_is_not_usable() {
        let now = parse_rfc3339_ms("2026-12-03T05:00:00Z").unwrap_or(0);
        assert!(usable_reset_ms(Some("2026-12-03T06:00:00Z"), now).is_some());
        assert!(usable_reset_ms(Some("2026-12-03T04:00:00Z"), now).is_none());
        assert!(usable_reset_ms(Some("pronto"), now).is_none());
        assert!(usable_reset_ms(None, now).is_none());
    }

    #[test]
    fn a_repeated_limit_without_a_reset_time_doubles_and_a_success_starts_over() {
        let limits = UsageLimits::default();
        let first = limits.record("p", None, 0);
        assert_eq!(first, FIRST_GUESS_MS);
        assert_eq!(
            limits.record("p", None, 1_000),
            first,
            "still the same limit"
        );
        let second = limits.record("p", None, first);
        assert_eq!(second - first, 2 * FIRST_GUESS_MS);
        limits.note_success("p");
        let third = limits.record("p", None, second);
        assert_eq!(third - second, FIRST_GUESS_MS);
    }

    #[test]
    fn a_limit_only_holds_the_provider_that_reached_it() {
        let limits = UsageLimits::default();
        limits.record("a", Some("2999-01-01T00:00:00Z"), 0);
        assert!(limits.limited_until("a", 1).is_some());
        assert!(limits.limited_until("b", 1).is_none());
    }
}
