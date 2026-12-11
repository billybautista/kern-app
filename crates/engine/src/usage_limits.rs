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

/// How long a quota warning without a reset time keeps the provider's next
/// turns on another model.
pub const WARNING_GUESS_MS: i64 = 30 * 60 * 1000;

/// A provider that failed to log in or to run is skipped this long before it
/// is tried again.
pub const UNAVAILABLE_MS: i64 = 60 * 1000;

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
    /// Providers that warned their quota is about to run out, until when the
    /// next turns prefer another model. They can still run: this never waits.
    warned: HashMap<String, i64>,
    /// Providers that could not log in or run, until when they are skipped.
    unavailable: HashMap<String, i64>,
    /// The fallback each feature runs on, so the switch is noted once.
    fallbacks: HashMap<String, protocol::ModelFallbackInfo>,
    /// Per feature, the providers that could not log in or start since its
    /// last turn that worked: its chain does not go back to them.
    start_failures: HashMap<String, Vec<String>>,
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

    /// `provider` warned that its quota is about to run out. The turn in
    /// course goes on; the next ones prefer another model until `reset_at`
    /// (or [`WARNING_GUESS_MS`] when it gave none). A warning that is still
    /// active keeps its end unless the new one gives a later reset.
    pub fn record_warning(&self, provider: &str, reset_at: Option<&str>, now_ms: i64) {
        let until = usable_reset_ms(reset_at, now_ms)
            .unwrap_or_else(|| now_ms.saturating_add(WARNING_GUESS_MS));
        let mut state = self.lock();
        let end = state.warned.entry(provider.to_owned()).or_insert(0);
        if *end <= now_ms || until > *end {
            *end = until;
        }
        drop(state);
        self.wake();
    }

    /// Until when `provider` is better left alone because it warned, if it did.
    pub fn warned_until(&self, provider: &str, now_ms: i64) -> Option<i64> {
        self.lock()
            .warned
            .get(provider)
            .copied()
            .filter(|until| *until > now_ms)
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

    /// `provider` could not log in or run: a chain skips it for a while.
    pub fn mark_unavailable(&self, provider: &str, now_ms: i64) {
        self.lock()
            .unavailable
            .insert(provider.to_owned(), now_ms.saturating_add(UNAVAILABLE_MS));
        self.wake();
    }

    fn unavailable_until(&self, provider: &str, now_ms: i64) -> Option<i64> {
        self.lock()
            .unavailable
            .get(provider)
            .copied()
            .filter(|until| *until > now_ms)
    }

    /// Until when `provider` cannot take a turn, for a limit or for failing.
    pub fn blocked_until(&self, provider: &str, now_ms: i64) -> Option<i64> {
        match (
            self.limited_until(provider, now_ms),
            self.unavailable_until(provider, now_ms),
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// `provider` could not log in or start for `feature_id`.
    pub(crate) fn note_start_failure(&self, feature_id: &str, provider: &str) {
        let mut state = self.lock();
        let failed = state
            .start_failures
            .entry(feature_id.to_owned())
            .or_default();
        if !failed.iter().any(|seen| seen == provider) {
            failed.push(provider.to_owned());
        }
    }

    /// The providers that could not log in or start for `feature_id`.
    pub(crate) fn start_failures(&self, feature_id: &str) -> Vec<String> {
        self.lock()
            .start_failures
            .get(feature_id)
            .cloned()
            .unwrap_or_default()
    }

    /// A turn of `feature_id` worked, or the feature stopped: the next failure
    /// starts from its whole chain again.
    pub(crate) fn clear_start_failures(&self, feature_id: &str) {
        self.lock().start_failures.remove(feature_id);
    }

    /// Records that `feature_id` now runs on a fallback instead of its
    /// primary. True when it changed, so the switch is told once.
    pub(crate) fn note_fallback(
        &self,
        feature_id: &str,
        info: protocol::ModelFallbackInfo,
    ) -> bool {
        let previous = self
            .lock()
            .fallbacks
            .insert(feature_id.to_owned(), info.clone());
        previous.is_none_or(|previous| previous.to != info.to || previous.agent != info.agent)
    }

    /// The fallback the feature runs on, if any.
    pub fn fallback(&self, feature_id: &str) -> Option<protocol::ModelFallbackInfo> {
        self.lock().fallbacks.get(feature_id).cloned()
    }

    /// The feature is back on its primary.
    pub(crate) fn clear_fallback(&self, feature_id: &str) {
        self.lock().fallbacks.remove(feature_id);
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

/// A provider and model a turn can run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub provider: String,
    pub model: Option<String>,
}

/// The first model of `chain` that can run now, or until when the first of
/// them is blocked. A provider kernd does not have is skipped while another
/// one can run; alone, it is returned so the caller says it is missing.
fn pick(
    chain: &[Candidate],
    limits: &UsageLimits,
    known: impl Fn(&str) -> bool,
    now_ms: i64,
) -> Result<(usize, Candidate), (String, i64)> {
    let mut earliest: Option<(String, i64)> = None;
    // A provider that warned can still run: it only gives way to a model that
    // did not warn, and is taken when there is none, so a warning never waits.
    let mut warned: Option<(usize, &Candidate)> = None;
    for (index, candidate) in chain.iter().enumerate() {
        if !known(&candidate.provider) {
            continue;
        }
        match limits.blocked_until(&candidate.provider, now_ms) {
            None if limits.warned_until(&candidate.provider, now_ms).is_some() => {
                warned.get_or_insert((index, candidate));
            }
            None => return Ok((index, candidate.clone())),
            Some(until) => {
                if earliest.as_ref().is_none_or(|(_, first)| until < *first) {
                    earliest = Some((candidate.provider.clone(), until));
                }
            }
        }
    }
    if let Some((index, candidate)) = warned {
        return Ok((index, candidate.clone()));
    }
    match (earliest, chain.first()) {
        (Some(blocked), _) => Err(blocked),
        (None, Some(first)) => Ok((0, first.clone())),
        (None, None) => Err((String::new(), now_ms)),
    }
}

/// Waits until a model of the chain of the next turn can run, without holding
/// a slot. `current_chain` (primary first, then the fallbacks) is asked again
/// whenever something changes, because the user can pick another model for the
/// task while it waits.
///
/// Returns the model to use and its place in the chain.
pub(crate) async fn wait_out_limits<F, Fut>(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    mut current_chain: F,
) -> Result<Result<(usize, Candidate), Halted>, EngineError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Vec<Candidate>, EngineError>>,
{
    let limits = &shared.usage_limits;
    let _guard = WaitingGuard { limits, feature_id };
    let outcome = loop {
        let changed = limits.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let chain = current_chain().await?;
        let now = shared.clock.now_ms();
        let (provider, until) =
            match pick(&chain, limits, |id| shared.providers.get(id).is_some(), now) {
                Ok(chosen) => break Ok(chosen),
                Err(blocked) => blocked,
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
                    | RunnerCommand::TaskResolved { .. },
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

    fn candidate(provider: &str) -> Candidate {
        Candidate {
            provider: provider.to_owned(),
            model: None,
        }
    }

    #[test]
    fn a_chain_goes_on_with_the_first_model_that_can_run() {
        let limits = UsageLimits::default();
        let chain = [candidate("a"), candidate("b"), candidate("c")];
        let known = |_: &str| true;
        assert_eq!(pick(&chain, &limits, known, 0).map(|(i, _)| i), Ok(0));

        limits.record("a", Some("2999-01-01T00:00:00Z"), 0);
        limits.mark_unavailable("b", 0);
        assert_eq!(pick(&chain, &limits, known, 1).map(|(i, _)| i), Ok(2));

        // Unknown providers are skipped; the earliest block is what is waited for.
        let only_blocked = [candidate("a"), candidate("b"), candidate("x")];
        let known = |id: &str| id != "x";
        assert_eq!(
            pick(&only_blocked, &limits, known, 1),
            Err(("b".to_owned(), UNAVAILABLE_MS))
        );
        // Once b may be tried again, the chain takes it.
        assert_eq!(
            pick(&only_blocked, &limits, known, UNAVAILABLE_MS).map(|(i, _)| i),
            Ok(1)
        );
    }

    #[test]
    fn a_warning_moves_the_chain_on_but_never_makes_it_wait() {
        let limits = UsageLimits::default();
        let chain = [candidate("a"), candidate("b")];
        let known = |_: &str| true;
        limits.record_warning("a", Some("2999-01-01T00:00:00Z"), 0);
        assert_eq!(pick(&chain, &limits, known, 1).map(|(i, _)| i), Ok(1));
        // The only model left is the one that warned: it runs.
        limits.record_warning("b", None, 0);
        assert_eq!(pick(&chain, &limits, known, 1).map(|(i, _)| i), Ok(0));
        // After the reset the primary is back; a warning without a reset time
        // lasts the guess.
        assert!(limits.warned_until("b", WARNING_GUESS_MS - 1).is_some());
        assert!(limits.warned_until("b", WARNING_GUESS_MS).is_none());
        let past = [candidate("b"), candidate("a")];
        assert_eq!(
            pick(&past, &limits, known, WARNING_GUESS_MS).map(|(i, _)| i),
            Ok(0)
        );
    }

    #[test]
    fn a_limit_only_holds_the_provider_that_reached_it() {
        let limits = UsageLimits::default();
        limits.record("a", Some("2999-01-01T00:00:00Z"), 0);
        assert!(limits.limited_until("a", 1).is_some());
        assert!(limits.limited_until("b", 1).is_none());
    }
}
