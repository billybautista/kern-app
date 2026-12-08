//! The global limits of the work queue: how many agents and heavy jobs run at once.

use protocol::{QueueLimitValues, QueueLimitsResult, QueueLimitsSetParams};
use store::Store;

use crate::error::EngineError;
use crate::work_queue::{MAX_AGENTS, MAX_HEAVY, WorkLimits};

const AGENTS_KEY: &str = "queue.agents";
const HEAVY_KEY: &str = "queue.heavy";

fn values(limits: WorkLimits) -> QueueLimitValues {
    QueueLimitValues {
        agents: u32::try_from(limits.agents).unwrap_or(u32::MAX),
        heavy: u32::try_from(limits.heavy).unwrap_or(u32::MAX),
    }
}

pub(crate) fn result(
    current: WorkLimits,
    recommended: WorkLimits,
    customized: bool,
) -> QueueLimitsResult {
    QueueLimitsResult {
        current: values(current),
        recommended: values(recommended),
        customized,
        max: QueueLimitValues {
            agents: u32::try_from(MAX_AGENTS).unwrap_or(u32::MAX),
            heavy: u32::try_from(MAX_HEAVY).unwrap_or(u32::MAX),
        },
    }
}

/// The limits a request asks for, within the allowed range. A missing value keeps the current one.
pub(crate) fn requested(
    params: &QueueLimitsSetParams,
    current: WorkLimits,
) -> Result<WorkLimits, EngineError> {
    let pick = |asked: Option<u32>, keep: usize, max: usize, what: &str| match asked {
        None => Ok(keep),
        Some(value) => usize::try_from(value)
            .ok()
            .filter(|value| (1..=max).contains(value))
            .ok_or_else(|| EngineError::InvalidInput(format!("{what} debe estar entre 1 y {max}"))),
    };
    Ok(WorkLimits {
        agents: pick(
            params.agents,
            current.agents,
            MAX_AGENTS,
            "la cantidad de agentes",
        )?,
        heavy: pick(
            params.heavy,
            current.heavy,
            MAX_HEAVY,
            "la cantidad de trabajos pesados",
        )?,
    })
}

/// What the user saved, if anything. A value that is missing or out of range falls back to `base`.
pub(crate) async fn load_saved(
    store: &Store,
    base: WorkLimits,
) -> Result<Option<WorkLimits>, EngineError> {
    let read = |raw: Option<String>, max: usize, fallback: usize| {
        raw.and_then(|text| text.parse::<usize>().ok())
            .filter(|value| (1..=max).contains(value))
            .unwrap_or(fallback)
    };
    let agents = store.get_engine_setting(AGENTS_KEY).await?;
    let heavy = store.get_engine_setting(HEAVY_KEY).await?;
    if agents.is_none() && heavy.is_none() {
        return Ok(None);
    }
    Ok(Some(WorkLimits {
        agents: read(agents, MAX_AGENTS, base.agents),
        heavy: read(heavy, MAX_HEAVY, base.heavy),
    }))
}

pub(crate) async fn save(store: &Store, limits: WorkLimits) -> Result<(), EngineError> {
    store
        .set_engine_setting(AGENTS_KEY, &limits.agents.to_string())
        .await?;
    store
        .set_engine_setting(HEAVY_KEY, &limits.heavy.to_string())
        .await?;
    Ok(())
}

pub(crate) async fn clear(store: &Store) -> Result<(), EngineError> {
    store.delete_engine_setting(AGENTS_KEY).await?;
    store.delete_engine_setting(HEAVY_KEY).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_value_keeps_the_current_one_and_the_bounds_are_enforced() {
        let current = WorkLimits::new(2, 1);
        let kept = requested(&QueueLimitsSetParams::default(), current).unwrap_or(current);
        assert_eq!(kept, current);
        let raised = requested(
            &QueueLimitsSetParams {
                agents: Some(8),
                heavy: Some(4),
                reset: None,
            },
            current,
        );
        assert_eq!(raised.map(|l| (l.agents, l.heavy)).ok(), Some((8, 4)));
        for bad in [(0, 1), (9, 1), (1, 0), (1, 5)] {
            let result = requested(
                &QueueLimitsSetParams {
                    agents: Some(bad.0),
                    heavy: Some(bad.1),
                    reset: None,
                },
                current,
            );
            assert!(result.is_err(), "{bad:?}");
        }
    }
}
