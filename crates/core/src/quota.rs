//! How much of a provider's usage window is spent. Pure state built from the
//! `usage` events of the agents and from the usage-limit errors.
//!
//! A provider that does not say how much is left is estimated from what was
//! consumed, and the answer is marked as estimated.

/// A subscription window: usage counts for this long after it happens.
pub const DEFAULT_WINDOW_MS: i64 = 5 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
struct UsageSample {
    at_ms: i64,
    tokens: u64,
    cost_usd: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LimitHit {
    at_ms: i64,
    /// The reset time the provider gave, if it gave one.
    reset_at_ms: Option<i64>,
}

/// What is known about one provider at a given time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuotaStatus {
    pub consumed_tokens: u64,
    pub consumed_cost_usd: f64,
    /// The last time the provider said its limit was reached.
    pub last_limit_at_ms: Option<i64>,
    /// When the usage frees up. `None` when nothing is consumed.
    pub reset_at_ms: Option<i64>,
    /// The limit is reached and has not reset yet.
    pub limited: bool,
    /// The reset time is worked out from the consumption, not given by the provider.
    pub estimated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderQuota {
    window_ms: i64,
    samples: Vec<UsageSample>,
    last_limit: Option<LimitHit>,
}

impl Default for ProviderQuota {
    fn default() -> Self {
        Self::new(DEFAULT_WINDOW_MS)
    }
}

impl ProviderQuota {
    pub fn new(window_ms: i64) -> Self {
        Self {
            window_ms: window_ms.max(1),
            samples: Vec::new(),
            last_limit: None,
        }
    }

    /// One `usage` event: tokens in and out, and the cost when the provider says it.
    pub fn record_usage(&mut self, at_ms: i64, tokens: u64, cost_usd: Option<f64>) {
        self.samples.push(UsageSample {
            at_ms,
            tokens,
            cost_usd: cost_usd
                .filter(|cost| cost.is_finite() && *cost > 0.0)
                .unwrap_or(0.0),
        });
        let oldest_kept = at_ms.saturating_sub(self.window_ms);
        self.samples.retain(|sample| sample.at_ms >= oldest_kept);
    }

    /// A usage-limit error, with the reset time when the provider gave one.
    pub fn record_limit(&mut self, at_ms: i64, reset_at_ms: Option<i64>) {
        self.last_limit = Some(LimitHit { at_ms, reset_at_ms });
    }

    pub fn status(&self, now_ms: i64) -> QuotaStatus {
        let window_start = now_ms.saturating_sub(self.window_ms);
        let live = || {
            self.samples
                .iter()
                .filter(move |sample| sample.at_ms >= window_start && sample.at_ms <= now_ms)
        };
        let consumed_tokens = live().map(|sample| sample.tokens).sum();
        let consumed_cost_usd = live().map(|sample| sample.cost_usd).sum();
        let oldest = live().map(|sample| sample.at_ms).min();

        let (reset_at_ms, estimated) = match self.last_limit {
            Some(LimitHit {
                reset_at_ms: Some(reset),
                ..
            }) if reset > now_ms => (Some(reset), false),
            Some(LimitHit {
                at_ms,
                reset_at_ms: None,
            }) if at_ms + self.window_ms > now_ms => (Some(at_ms + self.window_ms), true),
            _ => (oldest.map(|at| at + self.window_ms), true),
        };
        let limited = self.last_limit.is_some_and(|hit| {
            hit.reset_at_ms.unwrap_or(hit.at_ms + self.window_ms) > now_ms && hit.at_ms <= now_ms
        });
        QuotaStatus {
            consumed_tokens,
            consumed_cost_usd,
            last_limit_at_ms: self.last_limit.map(|hit| hit.at_ms),
            reset_at_ms,
            limited,
            estimated,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;

    #[test]
    fn ac_3_a_recorded_sequence_with_a_limit_gives_consumption_reset_and_estimate() {
        let mut quota = ProviderQuota::default();
        quota.record_usage(0, 1_000, Some(0.5));
        quota.record_usage(HOUR, 2_000, None);
        quota.record_usage(2 * HOUR, 3_000, Some(1.0));
        quota.record_limit(2 * HOUR, Some(4 * HOUR));

        let status = quota.status(3 * HOUR);
        assert_eq!(status.consumed_tokens, 6_000);
        assert!((status.consumed_cost_usd - 1.5).abs() < 1e-9);
        assert_eq!(status.last_limit_at_ms, Some(2 * HOUR));
        assert_eq!(status.reset_at_ms, Some(4 * HOUR));
        assert!(status.limited);
        assert!(!status.estimated, "the provider gave the reset time");
    }

    #[test]
    fn ac_3_a_limit_without_a_reset_time_estimates_one_window_after_it() {
        let mut quota = ProviderQuota::default();
        quota.record_usage(0, 500, None);
        quota.record_limit(HOUR, None);

        let status = quota.status(2 * HOUR);
        assert_eq!(status.reset_at_ms, Some(HOUR + DEFAULT_WINDOW_MS));
        assert!(status.limited && status.estimated);
    }

    #[test]
    fn ac_3_without_a_limit_the_reset_is_when_the_oldest_usage_leaves_the_window() {
        let mut quota = ProviderQuota::default();
        quota.record_usage(HOUR, 100, None);
        quota.record_usage(2 * HOUR, 100, None);

        let status = quota.status(3 * HOUR);
        assert_eq!(status.reset_at_ms, Some(HOUR + DEFAULT_WINDOW_MS));
        assert!(!status.limited && status.estimated);
        assert_eq!(status.last_limit_at_ms, None);
    }

    #[test]
    fn usage_outside_the_window_is_not_counted_and_a_passed_limit_clears() {
        let mut quota = ProviderQuota::new(HOUR);
        quota.record_usage(0, 900, None);
        quota.record_usage(3 * HOUR, 100, None);
        quota.record_limit(0, Some(HOUR));

        let status = quota.status(3 * HOUR + 1);
        assert_eq!(status.consumed_tokens, 100);
        assert!(!status.limited);
        assert_eq!(status.reset_at_ms, Some(4 * HOUR));
    }

    #[test]
    fn a_provider_without_usage_has_nothing_to_reset() {
        let status = ProviderQuota::default().status(HOUR);
        assert_eq!(status.consumed_tokens, 0);
        assert_eq!(status.reset_at_ms, None);
        assert!(!status.limited);
    }
}
