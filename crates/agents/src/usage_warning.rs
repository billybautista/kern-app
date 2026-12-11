//! What a provider says about its quota before the limit is reached.
//!
//! Only Claude and Codex say anything. Claude's stream-json sends a
//! `rate_limit_event` whose `rate_limit_info.status` is `allowed_warning` once
//! a window passed a warning threshold (`resetsAt` is epoch seconds). Codex's
//! app-server sends `account/rateLimits/updated` with the percent used of each
//! window and no verdict, so the threshold is ours. Cursor and Antigravity
//! report nothing before the limit.

use kern_core::format_rfc3339_ms;
use serde_json::Value;

use crate::events::AgentEvent;

/// Share of a Codex window used from which it counts as a warning.
pub const CODEX_WARNING_PERCENT: i64 = 90;

fn rfc3339_from_epoch_secs(secs: i64) -> Option<String> {
    format_rfc3339_ms(secs.checked_mul(1000)?).ok()
}

/// The warning in a Claude `rate_limit_event`, if the event is one.
pub fn claude_usage_warning(event: &serde_json::Map<String, Value>) -> Option<AgentEvent> {
    let info = event.get("rate_limit_info")?.as_object()?;
    if info.get("status").and_then(Value::as_str) != Some("allowed_warning") {
        return None;
    }
    let reset_at = info
        .get("resetsAt")
        .and_then(Value::as_i64)
        .and_then(rfc3339_from_epoch_secs);
    Some(AgentEvent::UsageWarning { reset_at })
}

/// The warning in the params of a Codex `account/rateLimits/updated`, when a
/// window is used up to [`CODEX_WARNING_PERCENT`] or more. The reset is the
/// latest of the windows that warn: the provider is clear when all are.
pub fn codex_usage_warning(params: &Value) -> Option<AgentEvent> {
    let snapshot = params.get("rateLimits")?;
    let reset = ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| snapshot.get(name).filter(|window| window.is_object()))
        .filter(|window| {
            window
                .get("usedPercent")
                .and_then(Value::as_i64)
                .is_some_and(|used| used >= CODEX_WARNING_PERCENT)
        })
        .map(|window| window.get("resetsAt").and_then(Value::as_i64))
        .collect::<Vec<_>>();
    if reset.is_empty() {
        return None;
    }
    let reset_at = reset
        .iter()
        .copied()
        .collect::<Option<Vec<i64>>>()
        .and_then(|all| all.into_iter().max())
        .and_then(rfc3339_from_epoch_secs);
    Some(AgentEvent::UsageWarning { reset_at })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn warning(event: Option<AgentEvent>) -> Option<Option<String>> {
        match event? {
            AgentEvent::UsageWarning { reset_at } => Some(reset_at),
            _ => None,
        }
    }

    #[test]
    fn claude_allowed_warning_carries_its_reset_time() {
        let event = json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "allowed_warning",
                "resetsAt": 1_796_000_000,
                "rateLimitType": "five_hour",
                "utilization": 0.92,
                "surpassedThreshold": 0.9
            },
            "uuid": "u-1",
            "session_id": "s-1"
        });
        let map = event.as_object().cloned().unwrap_or_default();
        assert_eq!(
            warning(claude_usage_warning(&map)),
            Some(Some("2026-11-30T00:53:20.000Z".to_owned()))
        );
    }

    #[test]
    fn claude_allowed_and_rejected_are_not_warnings() {
        for status in ["allowed", "rejected"] {
            let event = json!({
                "type": "rate_limit_event",
                "rate_limit_info": {"status": status, "resetsAt": 1_796_000_000}
            });
            let map = event.as_object().cloned().unwrap_or_default();
            assert!(claude_usage_warning(&map).is_none(), "{status}");
        }
    }

    #[test]
    fn claude_warning_without_a_reset_time_is_still_a_warning() {
        let event = json!({"rate_limit_info": {"status": "allowed_warning"}});
        let map = event.as_object().cloned().unwrap_or_default();
        assert_eq!(warning(claude_usage_warning(&map)), Some(None));
    }

    #[test]
    fn codex_warns_from_ninety_percent_and_waits_for_the_latest_window() {
        let params = json!({"rateLimits": {
            "limitId": "codex",
            "primary": {"usedPercent": 91, "windowDurationMins": 300, "resetsAt": 1_796_000_000},
            "secondary": {"usedPercent": 95, "windowDurationMins": 10080, "resetsAt": 1_796_100_000}
        }});
        assert_eq!(
            warning(codex_usage_warning(&params)),
            Some(Some("2026-12-01T04:40:00.000Z".to_owned()))
        );
        let calm = json!({"rateLimits": {
            "primary": {"usedPercent": 40, "resetsAt": 1_796_000_000},
            "secondary": null
        }});
        assert!(codex_usage_warning(&calm).is_none());
    }
}
