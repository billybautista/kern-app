//! Pure interval-based feature clock and timestamp utilities.
//!
//! All time inputs are injected explicitly via [`Clock`] or epoch-millisecond
//! timestamps so domain logic and tests remain deterministic without IO or sleeps.

use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// Category of a time interval tracked against a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalKind {
    Active,
    HumanWait,
    ManualPause,
    TechBlocked,
    Interrupted,
}

impl IntervalKind {
    pub const ALL: [IntervalKind; 5] = [
        IntervalKind::Active,
        IntervalKind::HumanWait,
        IntervalKind::ManualPause,
        IntervalKind::TechBlocked,
        IntervalKind::Interrupted,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            IntervalKind::Active => "active",
            IntervalKind::HumanWait => "human_wait",
            IntervalKind::ManualPause => "manual_pause",
            IntervalKind::TechBlocked => "tech_blocked",
            IntervalKind::Interrupted => "interrupted",
        }
    }
}

impl fmt::Display for IntervalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for IntervalKind {
    type Err = ClockError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(IntervalKind::Active),
            "human_wait" => Ok(IntervalKind::HumanWait),
            "manual_pause" => Ok(IntervalKind::ManualPause),
            "tech_blocked" => Ok(IntervalKind::TechBlocked),
            "interrupted" => Ok(IntervalKind::Interrupted),
            other => Err(ClockError::UnknownIntervalKind(other.to_owned())),
        }
    }
}

/// Abstract time source returning UTC epoch milliseconds.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// Deterministic in-memory clock for tests and pure simulations.
#[derive(Debug)]
pub struct FakeClock {
    now_ms: AtomicI64,
}

impl FakeClock {
    pub const fn new(initial_ms: i64) -> Self {
        Self {
            now_ms: AtomicI64::new(initial_ms),
        }
    }

    pub fn set(&self, ms: i64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta_ms: i64) -> i64 {
        let prev = self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
        prev + delta_ms
    }

    pub fn advance_secs(&self, secs: i64) -> i64 {
        self.advance_ms(secs * 1_000)
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> i64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// Pure representation of a recorded time interval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockInterval {
    pub id: String,
    pub kind: IntervalKind,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub last_heartbeat_at_ms: Option<i64>,
}

/// Aggregated feature durations in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureDurations {
    /// Sum of `active` intervals.
    pub execution_ms: u64,
    /// Sum of all intervals excluding `manual_pause`.
    pub elapsed_ms: u64,
    /// Sum of all intervals.
    pub total_ms: u64,
}

/// Pure recovery plan for an orphaned open `active` interval after an unexpected shutdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanRecoveryPlan {
    pub closed_interval_id: String,
    pub closed_at_ms: i64,
    pub interrupted_started_at_ms: i64,
    pub recovered_at_ms: i64,
}

/// Errors produced by clock validation, duration computation or timestamp parsing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClockError {
    #[error("unknown interval kind: {0}")]
    UnknownIntervalKind(String),

    #[error(
        "interval '{interval_id}' has ended_at ({ended_at_ms}) before started_at ({started_at_ms})"
    )]
    InvalidRange {
        interval_id: String,
        started_at_ms: i64,
        ended_at_ms: i64,
    },

    #[error("interval '{interval_id}' has out-of-range heartbeat ({last_heartbeat_at_ms})")]
    InvalidHeartbeat {
        interval_id: String,
        started_at_ms: i64,
        last_heartbeat_at_ms: i64,
    },

    #[error("intervals '{first_id}' and '{second_id}' overlap")]
    OverlappingIntervals { first_id: String, second_id: String },

    #[error("expected at most one open interval, found {count}")]
    MultipleOpenIntervals { count: usize },

    #[error("non-terminal feature must have exactly one open interval")]
    MissingOpenInterval,

    #[error("terminal feature must not have an open interval (found '{interval_id}')")]
    OpenIntervalOnTerminalFeature { interval_id: String },

    #[error(
        "evaluation timestamp ({now_ms}) precedes open interval '{interval_id}' start ({started_at_ms})"
    )]
    NowBeforeIntervalStart {
        interval_id: String,
        started_at_ms: i64,
        now_ms: i64,
    },

    #[error("interval '{interval_id}' is not an open active interval (kind: {kind})")]
    NotOrphanActive {
        interval_id: String,
        kind: IntervalKind,
        already_closed: bool,
    },

    #[error("invalid RFC 3339 timestamp: {0}")]
    InvalidTimestamp(String),

    #[error("duration calculation overflow")]
    DurationOverflow,
}

/// Validates structural invariants shared by [`validate_intervals`] and [`compute_durations`].
fn validate_structure(intervals: &[ClockInterval]) -> Result<Option<&ClockInterval>, ClockError> {
    let mut open_intervals: Vec<&ClockInterval> = Vec::new();

    for interval in intervals {
        if let Some(ended_at_ms) = interval.ended_at_ms
            && ended_at_ms < interval.started_at_ms
        {
            return Err(ClockError::InvalidRange {
                interval_id: interval.id.clone(),
                started_at_ms: interval.started_at_ms,
                ended_at_ms,
            });
        }

        if let Some(hb_ms) = interval.last_heartbeat_at_ms {
            if hb_ms < interval.started_at_ms {
                return Err(ClockError::InvalidHeartbeat {
                    interval_id: interval.id.clone(),
                    started_at_ms: interval.started_at_ms,
                    last_heartbeat_at_ms: hb_ms,
                });
            }
            if let Some(ended_at_ms) = interval.ended_at_ms
                && hb_ms > ended_at_ms
            {
                return Err(ClockError::InvalidHeartbeat {
                    interval_id: interval.id.clone(),
                    started_at_ms: interval.started_at_ms,
                    last_heartbeat_at_ms: hb_ms,
                });
            }
        }

        if interval.ended_at_ms.is_none() {
            open_intervals.push(interval);
        }
    }

    if open_intervals.len() > 1 {
        return Err(ClockError::MultipleOpenIntervals {
            count: open_intervals.len(),
        });
    }

    // Order closed intervals before an open interval that starts at the same timestamp
    // so adjacent zero-duration transitions at identical millisecond timestamps are valid.
    let mut ordered: Vec<&ClockInterval> = intervals.iter().collect();
    ordered.sort_by(|a, b| {
        a.started_at_ms
            .cmp(&b.started_at_ms)
            .then_with(|| a.ended_at_ms.is_none().cmp(&b.ended_at_ms.is_none()))
            .then_with(|| {
                a.ended_at_ms
                    .unwrap_or(i64::MAX)
                    .cmp(&b.ended_at_ms.unwrap_or(i64::MAX))
            })
            .then_with(|| a.id.cmp(&b.id))
    });

    for pair in ordered.windows(2) {
        let first = pair[0];
        let second = pair[1];
        match first.ended_at_ms {
            None => {
                // An open interval extends to +infinity, so any later interval overlaps it.
                return Err(ClockError::OverlappingIntervals {
                    first_id: first.id.clone(),
                    second_id: second.id.clone(),
                });
            }
            Some(first_end) => {
                if first_end > second.started_at_ms {
                    return Err(ClockError::OverlappingIntervals {
                        first_id: first.id.clone(),
                        second_id: second.id.clone(),
                    });
                }
            }
        }
    }

    Ok(open_intervals.into_iter().next())
}

/// Validates that intervals have valid bounds, do not overlap, and satisfy the
/// open-interval cardinality rule (1 open for non-terminal features, 0 for terminal).
pub fn validate_intervals(
    intervals: &[ClockInterval],
    is_terminal: bool,
) -> Result<(), ClockError> {
    let open = validate_structure(intervals)?;
    match (is_terminal, open) {
        (true, Some(interval)) => Err(ClockError::OpenIntervalOnTerminalFeature {
            interval_id: interval.id.clone(),
        }),
        (false, None) => Err(ClockError::MissingOpenInterval),
        (true, None) | (false, Some(_)) => Ok(()),
    }
}

/// Computes Execution Time (`active`), elapsed time (excluding `manual_pause`),
/// and total time across all intervals up to `now_ms`.
pub fn compute_durations(
    intervals: &[ClockInterval],
    now_ms: i64,
) -> Result<FeatureDurations, ClockError> {
    validate_structure(intervals)?;

    let mut execution_ms: u64 = 0;
    let mut elapsed_ms: u64 = 0;
    let mut total_ms: u64 = 0;

    for interval in intervals {
        let end_ms = match interval.ended_at_ms {
            Some(ended_at_ms) => ended_at_ms,
            None => {
                if now_ms < interval.started_at_ms {
                    return Err(ClockError::NowBeforeIntervalStart {
                        interval_id: interval.id.clone(),
                        started_at_ms: interval.started_at_ms,
                        now_ms,
                    });
                }
                now_ms
            }
        };

        let delta = end_ms
            .checked_sub(interval.started_at_ms)
            .ok_or(ClockError::DurationOverflow)?;
        let delta_u64 = u64::try_from(delta).map_err(|_| ClockError::DurationOverflow)?;

        total_ms = total_ms
            .checked_add(delta_u64)
            .ok_or(ClockError::DurationOverflow)?;
        if interval.kind == IntervalKind::Active {
            execution_ms = execution_ms
                .checked_add(delta_u64)
                .ok_or(ClockError::DurationOverflow)?;
        }
        if interval.kind != IntervalKind::ManualPause {
            elapsed_ms = elapsed_ms
                .checked_add(delta_u64)
                .ok_or(ClockError::DurationOverflow)?;
        }
    }

    Ok(FeatureDurations {
        execution_ms,
        elapsed_ms,
        total_ms,
    })
}

/// Computes the exact close and interrupted-start timestamps for an orphaned
/// open `active` interval recovered on daemon startup.
pub fn plan_orphan_recovery(
    interval: &ClockInterval,
    recovered_at_ms: i64,
) -> Result<OrphanRecoveryPlan, ClockError> {
    if interval.kind != IntervalKind::Active || interval.ended_at_ms.is_some() {
        return Err(ClockError::NotOrphanActive {
            interval_id: interval.id.clone(),
            kind: interval.kind,
            already_closed: interval.ended_at_ms.is_some(),
        });
    }

    let closed_at_ms = interval
        .last_heartbeat_at_ms
        .unwrap_or(interval.started_at_ms);
    if closed_at_ms < interval.started_at_ms {
        return Err(ClockError::InvalidHeartbeat {
            interval_id: interval.id.clone(),
            started_at_ms: interval.started_at_ms,
            last_heartbeat_at_ms: closed_at_ms,
        });
    }
    if recovered_at_ms < closed_at_ms {
        return Err(ClockError::NowBeforeIntervalStart {
            interval_id: interval.id.clone(),
            started_at_ms: closed_at_ms,
            now_ms: recovered_at_ms,
        });
    }

    Ok(OrphanRecoveryPlan {
        closed_interval_id: interval.id.clone(),
        closed_at_ms,
        interrupted_started_at_ms: closed_at_ms,
        recovered_at_ms,
    })
}

/// Formats UTC epoch milliseconds as an RFC 3339 timestamp with millisecond precision
/// (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn format_rfc3339_ms(epoch_ms: i64) -> Result<String, ClockError> {
    let nanos = i128::from(epoch_ms) * 1_000_000;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .map_err(|_| ClockError::InvalidTimestamp(format!("epoch_ms out of range: {epoch_ms}")))?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    ))
}

/// Parses an RFC 3339 timestamp (with `Z` or `±HH:MM` offset and optional fractional
/// seconds) into UTC epoch milliseconds.
pub fn parse_rfc3339_ms(input: &str) -> Result<i64, ClockError> {
    let bytes = input.as_bytes();
    if bytes.len() < 20 {
        return Err(ClockError::InvalidTimestamp(input.to_owned()));
    }

    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return Err(ClockError::InvalidTimestamp(input.to_owned()));
    }

    let year = parse_digits::<i32>(&input[0..4], input)?;
    let month_u8 = parse_digits::<u8>(&input[5..7], input)?;
    let day = parse_digits::<u8>(&input[8..10], input)?;
    let hour = parse_digits::<u8>(&input[11..13], input)?;
    let minute = parse_digits::<u8>(&input[14..16], input)?;
    let second = parse_digits::<u8>(&input[17..19], input)?;

    let month =
        Month::try_from(month_u8).map_err(|_| ClockError::InvalidTimestamp(input.to_owned()))?;
    let date = Date::from_calendar_date(year, month, day)
        .map_err(|_| ClockError::InvalidTimestamp(input.to_owned()))?;

    let rest = &input[19..];
    let (nanos, tz_str) = if let Some(after_dot) = rest.strip_prefix('.') {
        let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if frac_len == 0 || frac_len > 9 {
            return Err(ClockError::InvalidTimestamp(input.to_owned()));
        }
        let frac_digits = &after_dot[..frac_len];
        let mut frac_val = parse_digits::<u32>(frac_digits, input)?;
        for _ in frac_len..9 {
            frac_val *= 10;
        }
        (frac_val, &after_dot[frac_len..])
    } else {
        (0_u32, rest)
    };

    let offset = parse_utc_offset(tz_str, input)?;
    let time_val = Time::from_hms_nano(hour, minute, second, nanos)
        .map_err(|_| ClockError::InvalidTimestamp(input.to_owned()))?;
    let dt = PrimitiveDateTime::new(date, time_val).assume_offset(offset);

    let millis_i128 = dt.unix_timestamp_nanos().div_euclid(1_000_000);
    i64::try_from(millis_i128).map_err(|_| ClockError::InvalidTimestamp(input.to_owned()))
}

fn parse_digits<T: FromStr>(slice: &str, full: &str) -> Result<T, ClockError> {
    if slice.is_empty() || !slice.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ClockError::InvalidTimestamp(full.to_owned()));
    }
    slice
        .parse::<T>()
        .map_err(|_| ClockError::InvalidTimestamp(full.to_owned()))
}

fn parse_utc_offset(tz: &str, full: &str) -> Result<UtcOffset, ClockError> {
    if tz == "Z" || tz == "z" {
        return Ok(UtcOffset::UTC);
    }
    let bytes = tz.as_bytes();
    if bytes.len() != 6 || (bytes[0] != b'+' && bytes[0] != b'-') || bytes[3] != b':' {
        return Err(ClockError::InvalidTimestamp(full.to_owned()));
    }
    let sign: i8 = if bytes[0] == b'+' { 1 } else { -1 };
    let hours = parse_digits::<i8>(&tz[1..3], full)?;
    let minutes = parse_digits::<i8>(&tz[4..6], full)?;
    if hours > 23 || minutes > 59 {
        return Err(ClockError::InvalidTimestamp(full.to_owned()));
    }
    UtcOffset::from_hms(sign * hours, sign * minutes, 0)
        .map_err(|_| ClockError::InvalidTimestamp(full.to_owned()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn interval(
        id: &str,
        kind: IntervalKind,
        started_at_ms: i64,
        ended_at_ms: Option<i64>,
        last_heartbeat_at_ms: Option<i64>,
    ) -> ClockInterval {
        ClockInterval {
            id: id.to_owned(),
            kind,
            started_at_ms,
            ended_at_ms,
            last_heartbeat_at_ms,
        }
    }

    #[test]
    fn clock_fake_clock_is_deterministic_without_sleep() {
        let clock = FakeClock::new(1_700_000_000_000);
        assert_eq!(clock.now_ms(), 1_700_000_000_000);
        assert_eq!(clock.advance_secs(5), 1_700_000_005_000);
        assert_eq!(clock.advance_ms(250), 1_700_000_005_250);
        clock.set(42);
        assert_eq!(clock.now_ms(), 42);
    }

    #[test]
    fn clock_validates_single_open_interval_and_no_overlaps() {
        let clock = FakeClock::new(10_000);
        let t0 = clock.now_ms();
        let t1 = clock.advance_secs(10);
        let t2 = clock.advance_secs(20);

        let valid_running = vec![
            interval("i1", IntervalKind::Active, t0, Some(t1), Some(t1)),
            interval("i2", IntervalKind::HumanWait, t1, Some(t2), None),
            interval("i3", IntervalKind::Active, t2, None, Some(t2)),
        ];
        assert_eq!(validate_intervals(&valid_running, false), Ok(()));
        assert!(matches!(
            validate_intervals(&valid_running, true),
            Err(ClockError::OpenIntervalOnTerminalFeature { .. })
        ));

        let valid_terminal = vec![
            interval("i1", IntervalKind::Active, t0, Some(t1), Some(t1)),
            interval("i2", IntervalKind::ManualPause, t1, Some(t2), None),
        ];
        assert_eq!(validate_intervals(&valid_terminal, true), Ok(()));
        assert_eq!(
            validate_intervals(&valid_terminal, false),
            Err(ClockError::MissingOpenInterval)
        );
    }

    #[test]
    fn clock_rejects_overlaps_inverted_ranges_and_multiple_open_intervals() {
        // Overlapping closed intervals.
        let overlapping = vec![
            interval("i1", IntervalKind::Active, 1_000, Some(5_000), Some(5_000)),
            interval("i2", IntervalKind::HumanWait, 4_999, None, None),
        ];
        assert!(matches!(
            validate_intervals(&overlapping, false),
            Err(ClockError::OverlappingIntervals { .. })
        ));

        // Open interval overlapping a later closed interval.
        let open_then_closed = vec![
            interval("i1", IntervalKind::Active, 1_000, None, None),
            interval("i2", IntervalKind::HumanWait, 2_000, Some(3_000), None),
        ];
        assert!(matches!(
            validate_intervals(&open_then_closed, false),
            Err(ClockError::OverlappingIntervals { .. })
        ));

        // Multiple open intervals.
        let two_open = vec![
            interval("i1", IntervalKind::Active, 1_000, None, None),
            interval("i2", IntervalKind::HumanWait, 2_000, None, None),
        ];
        assert_eq!(
            validate_intervals(&two_open, false),
            Err(ClockError::MultipleOpenIntervals { count: 2 })
        );

        // Inverted range.
        let inverted = vec![interval(
            "i1",
            IntervalKind::Active,
            5_000,
            Some(4_000),
            None,
        )];
        assert!(matches!(
            validate_intervals(&inverted, true),
            Err(ClockError::InvalidRange { .. })
        ));

        // Heartbeat before started_at or after ended_at.
        let bad_hb = vec![interval(
            "i1",
            IntervalKind::Active,
            5_000,
            Some(6_000),
            Some(4_999),
        )];
        assert!(matches!(
            validate_intervals(&bad_hb, true),
            Err(ClockError::InvalidHeartbeat { .. })
        ));

        let late_hb = vec![interval(
            "i1",
            IntervalKind::Active,
            5_000,
            Some(6_000),
            Some(6_001),
        )];
        assert!(matches!(
            validate_intervals(&late_hb, true),
            Err(ClockError::InvalidHeartbeat { .. })
        ));
    }

    #[test]
    fn clock_computes_execution_elapsed_and_total_durations_accurately() {
        let clock = FakeClock::new(0);
        let t0 = clock.now_ms(); // 0
        let t1 = clock.advance_secs(12); // 12_000 (active: 12s)
        let t2 = clock.advance_secs(30); // 42_000 (human_wait: 30s)
        let t3 = clock.advance_secs(60); // 102_000 (manual_pause: 60s)
        let t4 = clock.advance_secs(15); // 117_000 (tech_blocked: 15s)
        let t5 = clock.advance_secs(8); // 125_000 (interrupted: 8s)
        let now = clock.advance_secs(5); // 130_000 (open active: 5s)

        let intervals = vec![
            interval("i1", IntervalKind::Active, t0, Some(t1), Some(t1)),
            interval("i2", IntervalKind::HumanWait, t1, Some(t2), None),
            interval("i3", IntervalKind::ManualPause, t2, Some(t3), None),
            interval("i4", IntervalKind::TechBlocked, t3, Some(t4), None),
            interval("i5", IntervalKind::Interrupted, t4, Some(t5), None),
            interval("i6", IntervalKind::Active, t5, None, Some(t5)),
        ];

        validate_intervals(&intervals, false).unwrap();
        let durations = compute_durations(&intervals, now).unwrap();

        // Execution time = active only: 12s + 5s = 17s.
        assert_eq!(durations.execution_ms, 17_000);
        // Elapsed time = everything except manual_pause: 12 + 30 + 15 + 8 + 5 = 70s.
        assert_eq!(durations.elapsed_ms, 70_000);
        // Total time = everything including manual_pause: 70 + 60 = 130s.
        assert_eq!(durations.total_ms, 130_000);

        // Evaluating before open interval started must fail.
        assert!(matches!(
            compute_durations(&intervals, t5 - 1),
            Err(ClockError::NowBeforeIntervalStart { .. })
        ));
    }

    #[test]
    fn clock_allows_zero_duration_adjacent_transitions() {
        let intervals = vec![
            interval("i1", IntervalKind::Active, 1_000, Some(1_000), Some(1_000)),
            interval("i2", IntervalKind::HumanWait, 1_000, None, None),
        ];
        assert_eq!(validate_intervals(&intervals, false), Ok(()));
        let d = compute_durations(&intervals, 1_500).unwrap();
        assert_eq!(d.execution_ms, 0);
        assert_eq!(d.elapsed_ms, 500);
        assert_eq!(d.total_ms, 500);
    }

    #[test]
    fn clock_plans_orphan_recovery_from_last_heartbeat_or_start() {
        let with_hb = interval("i1", IntervalKind::Active, 10_000, None, Some(25_000));
        let plan = plan_orphan_recovery(&with_hb, 60_000).unwrap();
        assert_eq!(plan.closed_interval_id, "i1");
        assert_eq!(plan.closed_at_ms, 25_000);
        assert_eq!(plan.interrupted_started_at_ms, 25_000);
        assert_eq!(plan.recovered_at_ms, 60_000);

        let without_hb = interval("i2", IntervalKind::Active, 10_000, None, None);
        let plan_no_hb = plan_orphan_recovery(&without_hb, 60_000).unwrap();
        assert_eq!(plan_no_hb.closed_at_ms, 10_000);
        assert_eq!(plan_no_hb.interrupted_started_at_ms, 10_000);

        // Non-active or already-closed intervals are rejected.
        let paused = interval("i3", IntervalKind::ManualPause, 10_000, None, None);
        assert!(matches!(
            plan_orphan_recovery(&paused, 60_000),
            Err(ClockError::NotOrphanActive {
                already_closed: false,
                ..
            })
        ));
        let closed = interval(
            "i4",
            IntervalKind::Active,
            10_000,
            Some(20_000),
            Some(20_000),
        );
        assert!(matches!(
            plan_orphan_recovery(&closed, 60_000),
            Err(ClockError::NotOrphanActive {
                already_closed: true,
                ..
            })
        ));
    }

    #[test]
    fn clock_rfc3339_roundtrip_and_parsing() {
        let ms = 1_796_229_480_123_i64;
        let formatted = format_rfc3339_ms(ms).unwrap();
        assert_eq!(formatted, "2026-12-02T16:38:00.123Z");
        assert_eq!(parse_rfc3339_ms(&formatted).unwrap(), ms);

        // Without fractional seconds.
        assert_eq!(
            parse_rfc3339_ms("2026-12-02T16:38:00Z").unwrap(),
            1_796_229_480_000
        );
        // With timezone offset.
        assert_eq!(
            parse_rfc3339_ms("2026-12-02T13:38:00.500-03:00").unwrap(),
            1_796_229_480_500
        );
        // Invalid inputs.
        for bad in [
            "",
            "not-a-date",
            "2026-13-01T00:00:00Z",
            "2026-12-02T16:38:00",
            "2026-12-02T16:38:00.Z",
            "2026-12-02T16:38:00+25:00",
        ] {
            assert!(parse_rfc3339_ms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn clock_interval_kind_roundtrip() {
        for kind in IntervalKind::ALL {
            assert_eq!(IntervalKind::from_str(kind.as_str()).unwrap(), kind);
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert!(IntervalKind::from_str("unknown").is_err());
    }
}
