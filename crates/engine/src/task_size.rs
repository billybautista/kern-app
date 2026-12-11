//! Size of a loose task. Its brief may propose it, the user may change it, and
//! Kern decides here whether it can really take the short route.

use protocol::{
    Brief, FeatureEventKind, FeatureEventParams, FeatureSizeInfo, ScopeRiskInfo, ScopeSizeInfo,
    VerificationMethod,
};
use serde_json::json;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;

pub(crate) fn size_name(size: ScopeSizeInfo) -> &'static str {
    match size {
        ScopeSizeInfo::Small => "small",
        ScopeSizeInfo::Normal => "normal",
        ScopeSizeInfo::Large => "large",
    }
}

fn parse_size(name: &str) -> Option<ScopeSizeInfo> {
    [
        ScopeSizeInfo::Small,
        ScopeSizeInfo::Normal,
        ScopeSizeInfo::Large,
    ]
    .into_iter()
    .find(|size| size_name(*size) == name)
}

/// Everything that keeps a task out of the short route.
pub fn short_route_risks(brief: &Brief) -> Vec<ScopeRiskInfo> {
    let mut risks = brief.scope_risks.clone().unwrap_or_default();
    for criterion in &brief.acceptance_criteria {
        let risk = match criterion.verification {
            VerificationMethod::E2e
            | VerificationMethod::Playwright
            | VerificationMethod::Maestro => ScopeRiskInfo::ServicesRequired,
            VerificationMethod::Manual => ScopeRiskInfo::ManualCriteria,
            VerificationMethod::Unit | VerificationMethod::Integration => continue,
        };
        risks.push(risk);
    }
    let mut unique = Vec::with_capacity(risks.len());
    for risk in risks {
        if !unique.contains(&risk) {
            unique.push(risk);
        }
    }
    unique
}

/// The size Kern runs, and why a small one became normal.
pub fn effective_size(
    brief: &Brief,
    chosen: Option<ScopeSizeInfo>,
) -> (ScopeSizeInfo, Vec<ScopeRiskInfo>) {
    let wanted = chosen
        .or(brief.suggested_size)
        .unwrap_or(ScopeSizeInfo::Normal);
    if wanted != ScopeSizeInfo::Small {
        return (wanted, Vec::new());
    }
    let risks = short_route_risks(brief);
    if risks.is_empty() {
        (wanted, risks)
    } else {
        (ScopeSizeInfo::Normal, risks)
    }
}

/// `None` when sizes do not apply: a task of a backlog, or a brief without a size
/// that the user did not size either.
pub(crate) async fn size_of(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<(u32, FeatureSizeInfo)>, EngineError> {
    let Some(record) = shared.store.get_feature_brief(feature_id, None).await? else {
        return Ok(None);
    };
    let brief: Brief = serde_json::from_str(&record.brief_json)?;
    let stored = shared.store.task_size(feature_id).await?;
    let chosen = stored.chosen_size.as_deref().and_then(parse_size);
    if brief.suggested_size.is_none() && chosen.is_none() {
        return Ok(None);
    }
    if crate::backlog_run::cover_of(shared, feature_id)
        .await?
        .is_some()
    {
        return Ok(None);
    }
    let (effective, promotion_reasons) = effective_size(&brief, chosen);
    Ok(Some((
        record.version,
        FeatureSizeInfo {
            suggested: brief.suggested_size,
            reason: brief.size_reason,
            chosen,
            effective,
            promotion_reasons,
            split_requested: stored.split_after_version.is_some(),
        },
    )))
}

/// Records that a small task became normal, once per brief version.
pub(crate) async fn record_promotion(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<(), EngineError> {
    let Some((version, size)) = size_of(shared, feature_id).await? else {
        return Ok(());
    };
    if size.promotion_reasons.is_empty() {
        return Ok(());
    }
    let reasons = serde_json::to_string(&size.promotion_reasons)?;
    let payload = json!({
        "from": "small",
        "to": "normal",
        "reasonCodes": size.promotion_reasons,
        "briefVersion": version,
    });
    if let Some(event) = shared
        .store
        .record_size_promotion(feature_id, version, &reasons, &payload.to_string())
        .await?
    {
        shared
            .events
            .publish(FeatureNotification::FeatureEvent(FeatureEventParams {
                feature_id: feature_id.to_owned(),
                seq: Some(event.seq),
                kind: FeatureEventKind::TaskSizePromoted,
                payload,
                turn_id: None,
            }));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use protocol::BriefAcceptanceCriterion;

    use super::*;

    fn brief(risks: Vec<ScopeRiskInfo>, verification: VerificationMethod) -> Brief {
        Brief {
            affected_repos: Vec::new(),
            summary: "s".to_owned(),
            use_cases: Vec::new(),
            acceptance_criteria: vec![BriefAcceptanceCriterion {
                id: "AC-1".to_owned(),
                statement: "x".to_owned(),
                verification,
            }],
            questions: Vec::new(),
            suggested_template: None,
            suggested_size: Some(ScopeSizeInfo::Small),
            size_reason: Some("un texto".to_owned()),
            scope_risks: Some(risks),
            features_plan: None,
            developer_plan: Vec::new(),
        }
    }

    #[test]
    fn ac_3_every_condition_takes_a_task_out_of_small() {
        for risk in [
            ScopeRiskInfo::ProductDecision,
            ScopeRiskInfo::SchemaChange,
            ScopeRiskInfo::CrossRepoContract,
            ScopeRiskInfo::Permissions,
            ScopeRiskInfo::Payments,
            ScopeRiskInfo::NewConfiguration,
        ] {
            let brief = brief(vec![risk], VerificationMethod::Unit);
            for chosen in [None, Some(ScopeSizeInfo::Small)] {
                assert_eq!(
                    effective_size(&brief, chosen),
                    (ScopeSizeInfo::Normal, vec![risk])
                );
            }
        }
        let eligible = brief(Vec::new(), VerificationMethod::Integration);
        assert_eq!(effective_size(&eligible, None).0, ScopeSizeInfo::Small);
        assert_eq!(
            effective_size(&eligible, Some(ScopeSizeInfo::Large)).0,
            ScopeSizeInfo::Large
        );
        for (method, risk) in [
            (VerificationMethod::E2e, ScopeRiskInfo::ServicesRequired),
            (
                VerificationMethod::Playwright,
                ScopeRiskInfo::ServicesRequired,
            ),
            (VerificationMethod::Manual, ScopeRiskInfo::ManualCriteria),
        ] {
            let brief = brief(Vec::new(), method);
            assert_eq!(effective_size(&brief, None).1, vec![risk]);
        }
    }
}
