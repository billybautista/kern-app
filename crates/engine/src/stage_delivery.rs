//! What a session integrated, delivered once: one report, one verification by the
//! user and one approval, which covers exactly the commits it was given for.

use std::path::PathBuf;

use git::{Delivery, GitCli, WorktreeInfo};
use kern_core::{WorkState, parse_rfc3339_ms, plan_waves};
use protocol::{
    BacklogItem, StageDelivery, StageHead, StageModelCost, StagePr, StageTask,
    ThreadDeliveryApproveParams, ThreadDeliveryRejectParams,
};
use serde::Serialize;
use store::Repository;

use crate::backlog_run::{integration_branch, integration_worktree};
use crate::engine_handle::{EngineShared, now_epoch_ms};
use crate::error::EngineError;
use crate::thread_backlog;

pub(crate) struct Integrated {
    pub repo: Repository,
    pub worktree: PathBuf,
    pub sha: String,
    pub base_branch: String,
}

pub(crate) async fn confirmed_items(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Vec<BacklogItem>, EngineError> {
    Ok(thread_backlog::latest_confirmed(shared, thread_id)
        .await?
        .into_iter()
        .flat_map(|backlog| backlog.items)
        .filter(|item| item.feature_id.is_some())
        .collect())
}

/// The repositories where the session branch exists, with the commit it is at.
pub(crate) async fn integrated(
    shared: &EngineShared,
    thread_id: &str,
    items: &[BacklogItem],
) -> Result<Vec<Integrated>, EngineError> {
    let cli = GitCli::new(shared.git_config.clone());
    let thread = shared.store.get_thread(thread_id).await?;
    let workspace = shared.store.get_workspace(&thread.workspace_id).await?;
    let mut found: Vec<Integrated> = Vec::new();
    for feature_id in items.iter().filter_map(|item| item.feature_id.as_deref()) {
        for record in shared.store.list_feature_worktrees(feature_id).await? {
            if found.iter().any(|done| done.repo.id == record.repo_id) {
                continue;
            }
            let Some(repo) = workspace
                .repositories
                .iter()
                .find(|repo| repo.id == record.repo_id)
            else {
                return Err(EngineError::InvalidState(format!(
                    "Falta el repositorio de la integración ({})",
                    record.repo_id
                )));
            };
            let worktree =
                integration_worktree(shared, &workspace.workspace.name, thread_id, &repo.name);
            let sha = integration_head(&cli, &worktree, thread_id).await?;
            found.push(Integrated {
                repo: repo.clone(),
                worktree,
                sha,
                base_branch: record.base_branch,
            });
        }
    }
    found.sort_by(|a, b| a.repo.name.cmp(&b.repo.name));
    Ok(found)
}

pub(crate) async fn integration_head(
    cli: &GitCli,
    worktree: &std::path::Path,
    thread_id: &str,
) -> Result<String, EngineError> {
    let branch = integration_branch(thread_id);
    let actual = cli.run(worktree, ["symbolic-ref", "HEAD"]).await?;
    if actual.stdout_lossy().trim() != format!("refs/heads/{branch}") {
        return Err(EngineError::InvalidState(
            "Cambió la rama de integración.".to_owned(),
        ));
    }
    let head = cli.run(worktree, ["rev-parse", "HEAD"]).await?;
    Ok(head.stdout_lossy().trim().to_owned())
}

pub(crate) async fn require_clean(
    cli: &GitCli,
    worktree: &std::path::Path,
) -> Result<(), EngineError> {
    if !worktree_clean(cli, worktree).await? {
        return Err(EngineError::InvalidState(
            "El worktree de integración tiene cambios sin commitear.".to_owned(),
        ));
    }
    Ok(())
}

async fn worktree_clean(cli: &GitCli, worktree: &std::path::Path) -> Result<bool, EngineError> {
    let status = cli.run(worktree, ["status", "--porcelain", "-z"]).await?;
    Ok(status.stdout_bytes.is_empty())
}

#[derive(Serialize)]
struct IntegrationSnapshot<'a> {
    features: Vec<&'a str>,
    heads: &'a [StageHead],
}

pub(crate) fn snapshot(items: &[BacklogItem], heads: &[StageHead]) -> Result<String, EngineError> {
    let mut features: Vec<_> = items
        .iter()
        .filter_map(|item| item.feature_id.as_deref())
        .collect();
    features.sort_unstable();
    Ok(serde_json::to_string(&IntegrationSnapshot {
        features,
        heads,
    })?)
}

pub(crate) fn verified_features(
    snapshot: Option<&str>,
) -> Result<std::collections::BTreeSet<String>, EngineError> {
    #[derive(serde::Deserialize)]
    struct VerifiedFeatures {
        features: std::collections::BTreeSet<String>,
    }
    snapshot
        .map(|json| serde_json::from_str::<VerifiedFeatures>(json).map(|record| record.features))
        .transpose()
        .map(|features| features.unwrap_or_default())
        .map_err(Into::into)
}

pub(crate) fn heads(repos: &[Integrated]) -> Vec<StageHead> {
    repos
        .iter()
        .map(|done| StageHead {
            repo: done.repo.name.clone(),
            sha: done.sha.clone(),
        })
        .collect()
}

pub(crate) async fn get(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<StageDelivery, EngineError> {
    let (verifying, verification_error) = shared.stage_verifications.state(thread_id);
    let items = confirmed_items(shared, thread_id).await?;
    let mut tasks = Vec::new();
    for item in &items {
        let Some(feature_id) = item.feature_id.clone() else {
            continue;
        };
        let feature = shared.store.get_feature(&feature_id).await?;
        let now = now_epoch_ms();
        let active_ms: i64 = shared
            .store
            .list_time_intervals(&feature_id)
            .await?
            .iter()
            .filter(|interval| interval.kind == store::IntervalKind::Active)
            .filter_map(|interval| {
                let start = parse_rfc3339_ms(&interval.started_at).ok()?;
                let end = match &interval.ended_at {
                    Some(end) => parse_rfc3339_ms(end).ok()?,
                    None => now,
                };
                Some((end - start).max(0))
            })
            .sum();
        let costs = shared
            .store
            .list_performance(&feature_id)
            .await?
            .into_iter()
            .map(|row| (row.model.unwrap_or(row.provider), row.cost_usd));
        let models = cost_by_model(costs);
        tasks.push(StageTask {
            key: item.key.clone(),
            title: item.title.clone(),
            feature_id,
            status: feature.status,
            criteria: item.criteria.clone(),
            active_seconds: u32::try_from(active_ms / 1000).unwrap_or(u32::MAX),
            models,
        });
    }
    let all_completed = !tasks.is_empty() && tasks.iter().all(|task| task.status == "completed");
    let (verified, pending) = shared.store.integration_state(thread_id).await?;
    let mut clean = true;
    let heads = if all_completed && pending.is_none() {
        let cli = GitCli::new(shared.git_config.clone());
        let repos = integrated(shared, thread_id, &items).await?;
        for repo in &repos {
            clean &= worktree_clean(&cli, &repo.worktree).await?;
        }
        heads(&repos)
    } else {
        Vec::new()
    };
    let snapshot = snapshot(&items, &heads)?;
    let approval = if heads.is_empty() || !clean {
        None
    } else {
        match shared.store.stage_delivery(thread_id, &snapshot).await? {
            Some(approval) => Some(approval),
            None if verified.is_none() => {
                shared
                    .store
                    .stage_delivery(thread_id, &serde_json::to_string(&heads)?)
                    .await?
            }
            None => None,
        }
    };
    let ready = clean
        && !heads.is_empty()
        && (verified.as_deref() == Some(&snapshot) || approval.is_some());
    let (prs, approved_at) = match approval {
        Some((prs, at)) => (serde_json::from_str(&prs)?, Some(at)),
        None => (Vec::new(), None),
    };
    Ok(StageDelivery {
        ready,
        verifying: verifying.then_some(true),
        verification_error,
        wave_seconds: wave_seconds(&items, &tasks)?,
        tasks,
        heads,
        approved_at,
        prs,
    })
}

fn cost_by_model(rows: impl Iterator<Item = (String, Option<f64>)>) -> Vec<StageModelCost> {
    let mut models: Vec<StageModelCost> = Vec::new();
    for (model, cost) in rows {
        let cost = cost.unwrap_or(0.0);
        match models.iter_mut().find(|known| known.model == model) {
            Some(known) => known.cost_usd += cost,
            None => models.push(StageModelCost {
                model,
                cost_usd: cost,
            }),
        }
    }
    models
}

/// Tasks of a wave run at the same time, so a wave lasts as its longest task.
fn wave_seconds(items: &[BacklogItem], tasks: &[StageTask]) -> Result<Vec<u32>, EngineError> {
    let entries: Vec<_> = items
        .iter()
        .map(|item| {
            let mut entry = thread_backlog::entry(item, WorkState::Pending);
            entry
                .depends_on
                .retain(|key| items.iter().any(|other| &other.key == key));
            entry
        })
        .collect();
    let plan = plan_waves(&entries).map_err(|err| EngineError::InvalidState(err.to_string()))?;
    Ok(plan
        .waves
        .iter()
        .map(|wave| {
            tasks
                .iter()
                .filter(|task| wave.contains(&task.key))
                .map(|task| task.active_seconds)
                .max()
                .unwrap_or(0)
        })
        .collect())
}

fn report(stage: &StageDelivery) -> String {
    let mut text = String::from("## Tasks de la sesión\n");
    for task in &stage.tasks {
        let cost: f64 = task.models.iter().map(|model| model.cost_usd).sum();
        text.push_str(&format!(
            "\n### {}\n{} s de ejecución, {cost:.2} USD\n",
            task.title, task.active_seconds
        ));
        for criterion in &task.criteria {
            text.push_str(&format!("- {criterion}\n"));
        }
    }
    let total: u32 = stage.wave_seconds.iter().sum();
    text.push_str(&format!(
        "\nExecution Time: {total} s en {} ola(s).\n",
        stage.wave_seconds.len()
    ));
    text
}

/// Re-verifies a completed stage after an upgrade or a change to its commits.
pub(crate) async fn start_verification(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<StageDelivery, EngineError> {
    let mut stage = get(shared, thread_id).await?;
    if stage.ready || stage.verifying == Some(true) {
        return Ok(stage);
    }
    if stage.heads.is_empty() {
        return Err(EngineError::FeatureNotReady(
            "todavía hay tasks sin integrar".to_owned(),
        ));
    }
    if shared.stage_verifications.begin(thread_id) {
        let thread_id = thread_id.to_owned();
        let shared = shared.clone();
        let expected = stage.heads.clone();
        tokio::spawn(async move {
            let error = verify_again(&shared, &thread_id, &expected)
                .await
                .err()
                .map(|err| shared.redactor.redact(&err.to_string()));
            shared.stage_verifications.end(&thread_id, error);
        });
    }
    stage.verifying = Some(true);
    stage.verification_error = None;
    Ok(stage)
}

async fn verify_again(
    shared: &EngineShared,
    thread_id: &str,
    expected: &[StageHead],
) -> Result<(), EngineError> {
    let _backlog = shared.lifecycle_gate(thread_id).await;
    let _integration = shared
        .lifecycle_gate(&format!("integrate:{thread_id}"))
        .await;
    let stage = get(shared, thread_id).await?;
    if stage.heads != expected {
        return Err(EngineError::BriefVersionStale(
            "el código cambió desde que lo revisaste".to_owned(),
        ));
    }
    let items = confirmed_items(shared, thread_id).await?;
    let repos = integrated(shared, thread_id, &items).await?;
    if heads(&repos) != expected {
        return Err(EngineError::BriefVersionStale(
            "el código cambió desde que lo revisaste".to_owned(),
        ));
    }
    let cli = GitCli::new(shared.git_config.clone());
    for repo in &repos {
        require_clean(&cli, &repo.worktree).await?;
    }
    let feature = stage
        .tasks
        .last()
        .ok_or_else(|| EngineError::FeatureNotReady("todavía hay tasks sin integrar".to_owned()))?;
    let (_commands, mut receiver) = tokio::sync::mpsc::channel(1);
    let result = crate::backlog_run::verify(
        shared,
        &feature.feature_id,
        "stage-verification",
        0,
        &items,
        &repos,
        &mut receiver,
    )
    .await;
    shared.test_sessions.forget(&feature.feature_id).await;
    match result? {
        crate::feature_runner::InternalStepOutcome::Passed { .. } => {
            let after = integrated(shared, thread_id, &items).await?;
            for repo in &after {
                require_clean(&cli, &repo.worktree).await?;
            }
            if heads(&after) != expected {
                return Err(EngineError::BriefVersionStale(
                    "el código cambió durante la verificación".to_owned(),
                ));
            }
            shared
                .store
                .finish_integration(thread_id, Some(&snapshot(&items, expected)?))
                .await?;
            Ok(())
        }
        crate::feature_runner::InternalStepOutcome::Failed { findings } => {
            Err(EngineError::FeatureNotReady(findings.join("\n")))
        }
        crate::feature_runner::InternalStepOutcome::Blocked { reason } => {
            Err(EngineError::FeatureNotReady(reason))
        }
        _ => Err(EngineError::FeatureNotReady(
            "la verificación se interrumpió".to_owned(),
        )),
    }
}

pub(crate) async fn approve(
    shared: &EngineShared,
    params: ThreadDeliveryApproveParams,
) -> Result<StageDelivery, EngineError> {
    let _backlog = shared.lifecycle_gate(&params.thread_id).await;
    let _gate = shared
        .lifecycle_gate(&format!("integrate:{}", params.thread_id))
        .await;
    let stage = get(shared, &params.thread_id).await?;
    if !stage.ready {
        return Err(EngineError::FeatureNotReady(
            "todavía hay tasks sin integrar".to_owned(),
        ));
    }
    if params.heads != stage.heads {
        return Err(EngineError::BriefVersionStale(
            "el código cambió desde que lo revisaste".to_owned(),
        ));
    }
    open_prs(shared, &params.thread_id, stage).await
}

/// Once every task of the stage is integrated and verified, its pull requests
/// open by themselves: confirming the backlog already approved the delivery.
pub(crate) async fn open_prs_when_ready(shared: &EngineShared, thread_id: &str) {
    let opened = async {
        let _backlog = shared.lifecycle_gate(thread_id).await;
        let _gate = shared
            .lifecycle_gate(&format!("integrate:{thread_id}"))
            .await;
        let stage = get(shared, thread_id).await?;
        if !stage.ready || stage.approved_at.is_some() {
            return Ok(());
        }
        open_prs(shared, thread_id, stage).await.map(|_| ())
    }
    .await;
    match opened {
        Ok(()) => shared
            .events
            .publish(crate::events::FeatureNotification::ThreadPlanChanged),
        Err(err) => tracing::warn!(
            error = %shared.redactor.redact(&err.to_string()),
            "could not open the pull requests of the stage"
        ),
    }
}

/// Pushes the session branch of each repository and opens its pull request.
/// The caller holds the lifecycle gates of the thread.
async fn open_prs(
    shared: &EngineShared,
    thread_id: &str,
    stage: StageDelivery,
) -> Result<StageDelivery, EngineError> {
    if stage.approved_at.is_some() {
        return Ok(stage);
    }
    let params = ThreadDeliveryApproveParams {
        thread_id: thread_id.to_owned(),
        heads: stage.heads.clone(),
        verified: true,
    };
    let thread = shared.store.get_thread(&params.thread_id).await?;
    let items = confirmed_items(shared, &params.thread_id).await?;
    let snapshot = snapshot(&items, &stage.heads)?;
    let cli = GitCli::new(shared.git_config.clone());
    let repos = integrated(shared, &params.thread_id, &items).await?;
    if heads(&repos) != stage.heads {
        return Err(EngineError::BriefVersionStale(
            "el código cambió desde que lo revisaste".to_owned(),
        ));
    }
    for done in &repos {
        require_clean(&cli, &done.worktree).await?;
    }
    let delivery = Delivery::new(cli);
    let branch = integration_branch(&params.thread_id);
    let body = shared.redactor.redact(&report(&stage));
    let mut prs = Vec::new();
    for done in repos {
        let info = WorktreeInfo {
            repo_path: PathBuf::from(&done.repo.path),
            path: done.worktree.clone(),
            branch: branch.clone(),
            base_branch: done.base_branch.clone(),
            base_sha: done.sha.clone(),
            manifest_fingerprint: String::new(),
            installed: true,
        };
        delivery
            .push_commit_ff_only(&info, &branch, &done.sha)
            .await?;
        let pr = delivery
            .ensure_pr(
                &done.repo.name,
                &done.worktree,
                &branch,
                &done.base_branch,
                &thread.title,
                &body,
            )
            .await?;
        prs.push(StagePr {
            repo: done.repo.name,
            url: pr.url,
        });
    }
    shared
        .store
        .save_stage_delivery(&params.thread_id, &snapshot, &serde_json::to_string(&prs)?)
        .await?;
    get(shared, &params.thread_id).await
}

/// A problem found while trying the stage becomes a task after the one it is about.
/// What the others did stays integrated.
pub(crate) async fn reject(
    shared: &EngineShared,
    params: ThreadDeliveryRejectParams,
) -> Result<StageDelivery, EngineError> {
    let note = params.note.trim();
    if note.is_empty() {
        return Err(EngineError::InvalidInput(
            "contá cuál es el problema".to_owned(),
        ));
    }
    let _backlog = shared.lifecycle_gate(&params.thread_id).await;
    let _integration = shared
        .lifecycle_gate(&format!("integrate:{}", params.thread_id))
        .await;
    let mut versions = shared.store.list_thread_backlogs(&params.thread_id).await?;
    let draft = versions
        .last()
        .filter(|version| version.approved_at.is_none())
        .cloned();
    let confirmed = versions
        .drain(..)
        .rev()
        .find(|version| version.approved_at.is_some())
        .ok_or_else(|| EngineError::NotFound("la sesión no tiene backlog confirmado".to_owned()))?;
    let mut items: Vec<BacklogItem> = serde_json::from_str(&confirmed.items_json)?;
    let mut draft_items: Vec<BacklogItem> = draft
        .as_ref()
        .map(|record| serde_json::from_str(&record.items_json))
        .transpose()?
        .unwrap_or_default();
    let source = items
        .iter()
        .find(|item| item.key == params.key && item.feature_id.is_some())
        .ok_or_else(|| EngineError::NotFound(format!("task '{}'", params.key)))?;
    let mut number = 1;
    let key = loop {
        let key = format!("{}-fix-{number}", source.key);
        if !items.iter().chain(&draft_items).any(|item| item.key == key) {
            break key;
        }
        number += 1;
    };
    let mut fix = source.clone();
    fix.key = key;
    fix.title = format!("Corregir: {}", source.title);
    fix.summary = note.to_owned();
    fix.criteria = vec![note.to_owned()];
    fix.depends_on = vec![source.key.clone()];
    // The fix follows the note, not the steps planned for the original task.
    fix.developer_plan = Vec::new();
    let features_plan = thread_backlog::latest_confirmed(shared, &params.thread_id)
        .await?
        .and_then(|backlog| backlog.understanding);
    fix.feature_id = Some(
        thread_backlog::create_task(shared, &params.thread_id, &fix, features_plan.as_ref())
            .await?,
    );
    items.push(fix.clone());
    draft_items.push(fix);
    let confirmed_items = shared.redactor.redact(&serde_json::to_string(&items)?);
    let draft_items = shared
        .redactor
        .redact(&serde_json::to_string(&draft_items)?);
    shared
        .store
        .save_backlog_correction(
            &params.thread_id,
            (&confirmed_items, &confirmed.notes_json),
            draft
                .as_ref()
                .map(|record| (draft_items.as_str(), record.notes_json.as_str())),
        )
        .await?;
    get(shared, &params.thread_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_adds_costs_by_model_and_waves_by_their_longest_task() {
        let rows = [("a", Some(1.5)), ("b", None), ("a", Some(0.5))];
        let models = cost_by_model(rows.into_iter().map(|(m, c)| (m.to_owned(), c)));
        assert_eq!(models.len(), 2);
        assert!((models[0].cost_usd - 2.0).abs() < f64::EPSILON);

        let item = |key: &str, depends_on: &[&str]| BacklogItem {
            key: key.to_owned(),
            title: key.to_owned(),
            summary: String::new(),
            criteria: Vec::new(),
            zones: vec![protocol::BacklogZone {
                repo: "app".to_owned(),
                paths: vec![key.to_owned()],
            }],
            depends_on: depends_on.iter().map(|k| (*k).to_owned()).collect(),
            size: protocol::TaskSizeInfo::Small,
            stage: None,
            feature_id: None,
            developer_plan: Vec::new(),
            assignee: None,
        };
        let task = |key: &str, active_seconds: u32| StageTask {
            key: key.to_owned(),
            title: key.to_owned(),
            feature_id: key.to_owned(),
            status: "completed".to_owned(),
            criteria: Vec::new(),
            active_seconds,
            models: Vec::new(),
        };
        let seconds = wave_seconds(
            &[item("a", &[]), item("b", &[]), item("c", &["a"])],
            &[task("a", 10), task("b", 40), task("c", 5)],
        );
        assert!(matches!(seconds.as_deref(), Ok([40, 5])));
    }
}
