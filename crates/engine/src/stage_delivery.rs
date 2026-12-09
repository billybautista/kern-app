//! What a session integrated, delivered once: one report, one verification by the
//! user and one approval, which covers exactly the commits it was given for.

use std::path::PathBuf;

use git::{Delivery, GitCli, WorktreeInfo};
use kern_core::{WorkState, parse_rfc3339_ms, plan_waves};
use protocol::{
    BacklogItem, StageDelivery, StageHead, StageModelCost, StagePr, StageTask,
    ThreadDeliveryApproveParams, ThreadDeliveryRejectParams,
};
use store::Repository;

use crate::backlog_run::{integration_branch, integration_worktree};
use crate::engine_handle::{EngineShared, now_epoch_ms};
use crate::error::EngineError;
use crate::thread_backlog;

struct Integrated {
    repo: Repository,
    worktree: PathBuf,
    sha: String,
    base_branch: String,
}

async fn confirmed_items(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Vec<BacklogItem>, EngineError> {
    let versions = thread_backlog::versions(shared, thread_id).await?.versions;
    Ok(versions
        .into_iter()
        .rev()
        .find(|backlog| backlog.approved_at.is_some())
        .map(|backlog| backlog.items)
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.feature_id.is_some())
        .collect())
}

/// The repositories where the session branch exists, with the commit it is at.
async fn integrated(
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
                continue;
            };
            let worktree =
                integration_worktree(shared, &workspace.workspace.name, thread_id, &repo.name);
            if !worktree.join(".git").exists() {
                continue;
            }
            let head = cli.run(&worktree, ["rev-parse", "HEAD"]).await?;
            found.push(Integrated {
                repo: repo.clone(),
                worktree,
                sha: head.stdout_lossy().trim().to_owned(),
                base_branch: record.base_branch,
            });
        }
    }
    found.sort_by(|a, b| a.repo.name.cmp(&b.repo.name));
    Ok(found)
}

pub(crate) async fn get(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<StageDelivery, EngineError> {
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
    let heads: Vec<StageHead> = integrated(shared, thread_id, &items)
        .await?
        .into_iter()
        .map(|done| StageHead {
            repo: done.repo.name,
            sha: done.sha,
        })
        .collect();
    let approval = shared
        .store
        .stage_delivery(thread_id, &serde_json::to_string(&heads)?)
        .await?;
    let (prs, approved_at) = match approval {
        Some((prs, at)) => (serde_json::from_str(&prs)?, Some(at)),
        None => (Vec::new(), None),
    };
    Ok(StageDelivery {
        ready: !tasks.is_empty()
            && !heads.is_empty()
            && tasks.iter().all(|task| task.status == "completed"),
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

pub(crate) async fn approve(
    shared: &EngineShared,
    params: ThreadDeliveryApproveParams,
) -> Result<StageDelivery, EngineError> {
    let _gate = shared
        .lifecycle_gate(&format!("integrate:{}", params.thread_id))
        .await;
    let stage = get(shared, &params.thread_id).await?;
    if !stage.ready {
        return Err(EngineError::FeatureNotReady(
            "todavía hay tasks sin integrar".to_owned(),
        ));
    }
    if !params.verified {
        return Err(EngineError::FeatureNotReady(
            "probá lo integrado antes de aprobar".to_owned(),
        ));
    }
    if params.heads != stage.heads {
        return Err(EngineError::BriefVersionStale(
            "el código cambió desde que lo revisaste".to_owned(),
        ));
    }
    if stage.approved_at.is_some() {
        return Ok(stage);
    }
    let thread = shared.store.get_thread(&params.thread_id).await?;
    let items = confirmed_items(shared, &params.thread_id).await?;
    let delivery = Delivery::new(GitCli::new(shared.git_config.clone()));
    let branch = integration_branch(&params.thread_id);
    let body = shared.redactor.redact(&report(&stage));
    let mut prs = Vec::new();
    for done in integrated(shared, &params.thread_id, &items).await? {
        let info = WorktreeInfo {
            repo_path: PathBuf::from(&done.repo.path),
            path: done.worktree.clone(),
            branch: branch.clone(),
            base_branch: done.base_branch.clone(),
            base_sha: done.sha.clone(),
            manifest_fingerprint: String::new(),
            installed: true,
        };
        delivery.push_ff_only(&info, &branch).await?;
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
        .save_stage_delivery(
            &params.thread_id,
            &serde_json::to_string(&stage.heads)?,
            &serde_json::to_string(&prs)?,
        )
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
    let Some(current) = thread_backlog::get(shared, &params.thread_id)
        .await?
        .backlog
    else {
        return Err(EngineError::NotFound(
            "la sesión no tiene backlog".to_owned(),
        ));
    };
    let Some(source) = current.items.iter().find(|item| item.key == params.key) else {
        return Err(EngineError::NotFound(format!("task '{}'", params.key)));
    };
    let mut number = 1;
    let key = loop {
        let key = format!("{}-fix-{number}", source.key);
        if !current.items.iter().any(|item| item.key == key) {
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
    fix.feature_id = None;
    let mut items = current.items.clone();
    items.push(fix);
    let saved = thread_backlog::save(
        shared,
        protocol::ThreadBacklogSaveParams {
            thread_id: params.thread_id.clone(),
            items,
        },
    )
    .await?;
    thread_backlog::approve(shared, &params.thread_id, saved.version).await?;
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
