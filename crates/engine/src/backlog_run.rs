//! How the tasks of a confirmed backlog run: they start on their own in order,
//! skip the approvals the confirmation covers, and join the branch of the
//! session instead of opening their own pull request.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use git::{GitCli, MergeOutcome, WorktreeInfo};
use kern_core::{
    HumanTaskKind, HumanTaskOption, ScheduledTask, WorkState, files_outside_zone,
    renumber_migrations,
};
use protocol::BacklogItem;
use serde_json::json;
use store::{NewHumanTask, Repository, WorktreeState};
use tokio::sync::mpsc;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_runner::{
    InternalStepOutcome, RunnerCommand, TaskWaitOutcome, wait_for_task_resolution,
};
use crate::feature_summary::{feature_to_summary, task_record_to_protocol};
use crate::workflow_model::{ApprovalKind, KernStepKind, Step, StepKind, Workflow};
use crate::{stage_delivery, thread_backlog};

/// The confirmed backlog a task belongs to.
#[derive(Debug, Clone)]
pub(crate) struct Cover {
    pub thread_id: String,
    pub version: u32,
    pub item: BacklogItem,
    pub delivery: protocol::DeliveryMode,
    /// The features of the tasks this one depends on, in the plan's order.
    pub dependencies: Vec<String>,
}

impl Cover {
    /// The task opens its own pull request instead of meeting the others in
    /// the session branch.
    pub fn per_task(&self) -> bool {
        self.delivery == protocol::DeliveryMode::PerTask
    }
}

/// Whether the commit step pushes the task's own branch. A task of a stage
/// waits for the whole stage to be pushed once; any other task, and one that
/// opens its own pull request, needs its branch on the remote before that
/// pull request exists.
pub(crate) fn commit_pushes_task_branch(delivery: Option<protocol::DeliveryMode>) -> bool {
    delivery.is_none_or(|mode| mode == protocol::DeliveryMode::PerTask)
}

pub(crate) async fn cover_of(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<Cover>, EngineError> {
    let thread = shared.store.thread_of_feature(feature_id).await?;
    let versions = thread_backlog::versions(shared, &thread.id).await?.versions;
    Ok(versions
        .into_iter()
        .rev()
        .filter(|backlog| backlog.approved_at.is_some())
        .find_map(|backlog| {
            let item = backlog
                .items
                .iter()
                .find(|item| item.feature_id.as_deref() == Some(feature_id))?
                .clone();
            let dependencies = backlog
                .items
                .iter()
                .filter(|other| item.depends_on.contains(&other.key))
                .filter_map(|other| other.feature_id.clone())
                .collect();
            Some(Cover {
                thread_id: thread.id.clone(),
                version: backlog.version,
                item,
                delivery: backlog.delivery,
                dependencies,
            })
        }))
}

/// The branch where the tasks of a session meet, in every repository.
pub(crate) fn integration_branch(thread_id: &str) -> String {
    format!("kern/session-{}", short(thread_id))
}

fn short(thread_id: &str) -> String {
    let start = thread_id.len().saturating_sub(8);
    thread_id[start..].to_lowercase()
}

pub(crate) fn integration_worktree(
    shared: &EngineShared,
    workspace_name: &str,
    thread_id: &str,
    repo_name: &str,
) -> PathBuf {
    shared
        .git_config
        .worktrees_root
        .join(git::slugify(workspace_name, git::MAX_SLUG_LEN))
        .join(format!("session-{}", short(thread_id)))
        .join(git::slugify(repo_name, git::MAX_SLUG_LEN))
}

/// What a step does for a task of a confirmed backlog. `None` runs it as usual.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn covered_step(
    shared: &EngineShared,
    feature_id: &str,
    cover: &Cover,
    workflow: &Workflow,
    step: &Step,
    cycle: u32,
    execution_key: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Option<InternalStepOutcome>, EngineError> {
    match &step.kind {
        // Confirming the backlog approved the briefs, plans and deliveries of
        // its tasks: none of them asks again, whatever it touches.
        StepKind::Approval { approval, .. } => {
            if *approval == ApprovalKind::Custom {
                return Ok(None);
            }
            let mut output = json!({ "coveredByBacklog": cover.version });
            match approval {
                // The review reads which plan was approved from here.
                ApprovalKind::Plan => {
                    if let Some(run) = shared
                        .store
                        .get_feature_step_scoped(feature_id, &step.id, cycle, execution_key)
                        .await?
                    {
                        let steps = shared.store.list_feature_steps(feature_id).await?;
                        output["planStepRuns"] = json!(
                            crate::review_evidence::plan_runs_before_approval(
                                workflow, &steps, &run
                            )
                            .iter()
                            .map(|run| &run.id)
                            .collect::<Vec<_>>()
                        );
                    }
                }
                ApprovalKind::Brief | ApprovalKind::Delivery | ApprovalKind::Custom => {}
            }
            Ok(Some(InternalStepOutcome::Passed {
                output: Some(output),
            }))
        }
        // A task delivered on its own commits, pushes and opens its pull
        // request as a feature does; confirming the plan approved it.
        StepKind::Kern {
            kern: KernStepKind::Commit | KernStepKind::PullRequest,
        } if cover.per_task() => Ok(None),
        StepKind::Kern { kern } if *kern == integration_step(workflow) && !cover.per_task() => {
            if *kern == KernStepKind::Commit {
                // The commit runs first, and integrates right after.
                return Ok(None);
            }
            integrate(shared, feature_id, cover, &step.id, cmd_rx)
                .await
                .map(Some)
        }
        StepKind::Kern {
            kern: KernStepKind::PullRequest,
        } => Ok(Some(covered(cover))),
        _ => Ok(None),
    }
}

/// The branches of the tasks, in `repo_id`, that a task delivered on its own
/// depends on and whose pull request is not merged yet, in the plan's order.
async fn unmerged_dependency_branches(
    shared: &EngineShared,
    cover: &Cover,
    repo_id: &str,
) -> Result<Vec<String>, EngineError> {
    let mut branches = Vec::new();
    if !cover.per_task() {
        return Ok(branches);
    }
    for dependency in &cover.dependencies {
        let merged = shared
            .store
            .list_feature_deliveries(dependency)
            .await?
            .into_iter()
            .filter(|delivery| delivery.repo_id == repo_id && delivery.pr_number.is_some())
            .all(|delivery| delivery.stage == crate::pr_watch::MERGED);
        if merged {
            continue;
        }
        if let Some(worktree) = shared
            .store
            .list_feature_worktrees(dependency)
            .await?
            .into_iter()
            .find(|worktree| worktree.repo_id == repo_id)
        {
            branches.push(worktree.branch);
        }
    }
    Ok(branches)
}

/// The branch a task delivered on its own starts from in `repo_id`: the first
/// one of the tasks it depends on whose pull request is not merged yet. Its
/// pull request then targets that branch, and moves to the base when that one
/// merges.
pub(crate) async fn stacked_on(
    shared: &EngineShared,
    cover: &Cover,
    repo_id: &str,
) -> Result<Option<String>, EngineError> {
    Ok(unmerged_dependency_branches(shared, cover, repo_id)
        .await?
        .into_iter()
        .next())
}

/// The other unmerged dependencies of the task. A worktree starts from one
/// branch only, so the work of these is brought in with a merge, or the task
/// would not find what it was told to build on.
pub(crate) async fn also_stacked_on(
    shared: &EngineShared,
    cover: &Cover,
    repo_id: &str,
) -> Result<Vec<String>, EngineError> {
    Ok(unmerged_dependency_branches(shared, cover, repo_id)
        .await?
        .into_iter()
        .skip(1)
        .collect())
}

/// Merges `branches` into the checkout at `worktree`. A branch that does not
/// merge cleanly is left out (the merge is aborted) and returned, for the dev
/// to bring in and resolve.
pub(crate) async fn merge_dependency_branches(
    cli: &GitCli,
    worktree: &Path,
    branches: &[String],
) -> Vec<String> {
    let mut left_out = Vec::new();
    for branch in branches {
        match git::merge_task(cli, worktree, branch).await {
            Ok(MergeOutcome::Merged { .. }) => {}
            Ok(MergeOutcome::Conflict { .. }) | Err(_) => left_out.push(branch.clone()),
        }
    }
    left_out
}

/// A task of a backlog hands its work over with a commit.
pub(crate) fn can_integrate(workflow: &Workflow) -> bool {
    workflow.steps.iter().any(|step| {
        matches!(
            &step.kind,
            StepKind::Kern {
                kern: KernStepKind::Commit
            }
        )
    })
}

fn covered(cover: &Cover) -> InternalStepOutcome {
    InternalStepOutcome::Passed {
        output: Some(json!({ "coveredByBacklog": cover.version })),
    }
}

/// The step where a task of a stage joins the session branch: the pull request
/// when the workflow has one, else right after the commit.
pub(crate) fn integration_step(workflow: &Workflow) -> KernStepKind {
    let has_pr = workflow.steps.iter().any(|step| {
        matches!(
            &step.kind,
            StepKind::Kern {
                kern: KernStepKind::PullRequest
            }
        )
    });
    if has_pr {
        KernStepKind::PullRequest
    } else {
        KernStepKind::Commit
    }
}

struct TaskRepo {
    repo: Repository,
    info: WorktreeInfo,
}

async fn task_repos(shared: &EngineShared, feature_id: &str) -> Result<Vec<TaskRepo>, EngineError> {
    let workspace = shared.store.feature_workspace(feature_id).await?;
    Ok(shared
        .store
        .list_feature_worktrees(feature_id)
        .await?
        .into_iter()
        .filter(|record| record.state == WorktreeState::Active)
        .filter_map(|record| {
            let repo = workspace
                .repositories
                .iter()
                .find(|repo| repo.id == record.repo_id)?
                .clone();
            let info = WorktreeInfo {
                repo_path: PathBuf::from(&repo.path),
                path: PathBuf::from(record.path),
                branch: record.branch,
                base_branch: record.base_branch,
                base_sha: record.base_sha,
                manifest_fingerprint: record.manifest_fingerprint,
                installed: true,
            };
            Some(TaskRepo { repo, info })
        })
        .collect())
}

/// Merges the committed task into the branch of the session. A conflict goes
/// back to the task.
pub(crate) async fn integrate(
    shared: &EngineShared,
    feature_id: &str,
    cover: &Cover,
    step_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let gate_key = format!("integrate:{}", cover.thread_id);
    let cli = GitCli::new(shared.git_config.clone());
    let workspace = shared.store.feature_workspace(feature_id).await?;
    let branch = integration_branch(&cover.thread_id);
    let tasks = task_repos(shared, feature_id).await?;
    let (_gate, targets) = loop {
        let gate = shared.lifecycle_gate(&gate_key).await;
        let (_, pending) = shared.store.integration_state(&cover.thread_id).await?;
        if let Some(pending) = pending {
            let previous: Vec<(PathBuf, String)> = serde_json::from_str(&pending)?;
            undo(&cli, &cover.thread_id, &previous).await?;
            shared
                .store
                .finish_integration(&cover.thread_id, None)
                .await?;
        }

        let mut targets = Vec::new();
        let mut approval = None;
        for task in &tasks {
            let target = integration_worktree(
                shared,
                &workspace.workspace.name,
                &cover.thread_id,
                &task.repo.name,
            );
            git::ensure_integration_worktree(
                &cli,
                &task.info.repo_path,
                &target,
                &branch,
                &task.info.base_sha,
            )
            .await?;
            stage_delivery::require_clean(&cli, &target).await?;
            let changed = git::task_changed_files(&cli, &target, &task.info.branch).await?;
            let outside: Vec<String> = files_outside_zone(&zones(cover), &task.repo.name, &changed)
                .into_iter()
                .map(str::to_owned)
                .collect();
            if !outside.is_empty()
                && !shared
                    .store
                    .find_task_by_logical_key(feature_id, &zone_key(&task.repo.name, &outside))
                    .await?
                    .and_then(|task| task.response)
                    .is_some_and(|response| response.selected_option.as_deref() == Some("approve"))
            {
                approval = Some((&task.repo.name, outside));
                break;
            }
            targets.push(target);
        }
        if let Some((repo, outside)) = approval {
            drop(gate);
            if let Some(outcome) =
                accept_outside(shared, feature_id, step_id, repo, &outside, cmd_rx).await?
            {
                return Ok(outcome);
            }
            continue;
        }

        break (gate, targets);
    };

    for (task, target) in tasks.iter().zip(&targets) {
        renumber(&cli, task, target).await?;
    }
    shared
        .store
        .set_thread_integration_branch(&cover.thread_id, &branch)
        .await?;

    let items = stage_delivery::confirmed_items(shared, &cover.thread_id).await?;
    let (verified, _) = shared.store.integration_state(&cover.thread_id).await?;
    let known = stage_delivery::verified_features(verified.as_deref())?;
    let mut covered = Vec::new();
    for item in items {
        let Some(id) = item.feature_id.as_deref() else {
            continue;
        };
        if id == feature_id
            || known.contains(id)
            || shared.store.get_feature(id).await?.status == "completed"
        {
            covered.push(item);
        }
    }

    let before = stage_delivery::integrated(shared, &cover.thread_id, &covered).await?;
    let mut previous = Vec::with_capacity(before.len());
    for repo in &before {
        stage_delivery::require_clean(&cli, &repo.worktree).await?;
        if targets.contains(&repo.worktree) {
            previous.push((repo.worktree.clone(), repo.sha.clone()));
        }
    }
    shared
        .store
        .begin_integration(&cover.thread_id, &serde_json::to_string(&previous)?)
        .await?;

    let result: Result<InternalStepOutcome, EngineError> = async {
        let mut expected: BTreeMap<_, _> = before.iter()
            .map(|repo| (repo.worktree.clone(), repo.sha.clone())).collect();
        for (task, target) in tasks.iter().zip(&targets) {
            match git::merge_task(&cli, target, &task.info.branch).await? {
                MergeOutcome::Merged { sha } => {
                    expected.insert(target.clone(), sha);
                }
                MergeOutcome::Conflict { files } => {
                    return Ok(InternalStepOutcome::Failed { findings: vec![format!(
                        "Conflicto al integrar en {}: {}. Kern trajo la rama de la sesión a esta task: resolvé las marcas de conflicto.",
                        task.repo.name, files.join(", ")
                    )] });
                }
            }
        }

        let after = stage_delivery::integrated(shared, &cover.thread_id, &covered).await?;
        for repo in &after {
            stage_delivery::require_clean(&cli, &repo.worktree).await?;
            if expected.get(&repo.worktree) != Some(&repo.sha) {
                return Err(EngineError::InvalidState("Cambió el código durante la integración.".to_owned()));
            }
        }
        let snapshot = stage_delivery::snapshot(&covered, &stage_delivery::heads(&after))?;
        shared.store.finish_integration(&cover.thread_id, Some(&snapshot)).await?;
        Ok(InternalStepOutcome::Passed { output: Some(
            json!({ "integrated": branch, "coveredByBacklog": cover.version }),
        ) })
    }.await;

    if !matches!(result, Ok(InternalStepOutcome::Passed { .. })) {
        undo(&cli, &cover.thread_id, &previous).await?;
        shared
            .store
            .finish_integration(&cover.thread_id, None)
            .await?;
        if matches!(result, Ok(InternalStepOutcome::Failed { .. })) {
            for task in &tasks {
                bring_session(&cli, &task.info.path, &branch).await?;
            }
        }
    }
    result
}

fn zones(cover: &Cover) -> Vec<kern_core::Zone> {
    thread_backlog::entry(&cover.item, WorkState::Pending).zones
}

async fn undo(
    cli: &GitCli,
    thread_id: &str,
    previous: &[(PathBuf, String)],
) -> Result<(), EngineError> {
    let mut first_error = None;
    for (target, head) in previous {
        let result = async {
            stage_delivery::integration_head(cli, target, thread_id).await?;
            cli.run(target, ["reset", "--hard", head]).await?;
            Ok::<(), EngineError>(())
        }
        .await;
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Gives the task the work it has to live with. A conflict is committed with its
/// marks, so the Developer sees both sides.
async fn bring_session(
    cli: &GitCli,
    task_worktree: &std::path::Path,
    branch: &str,
) -> Result<(), EngineError> {
    let merge = cli
        .run_raw(task_worktree, ["merge", "--no-edit", branch])
        .await?;
    if !merge.success {
        cli.run(task_worktree, ["add", "-A"]).await?;
        cli.run(task_worktree, ["commit", "--no-edit"]).await?;
    }
    Ok(())
}

fn zone_key(repo: &str, files: &[String]) -> String {
    format!("zone:{repo}:{}", files.join(","))
}

/// Asks about files outside the zone. `None` means they were accepted.
async fn accept_outside(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    repo: &str,
    files: &[String],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Option<InternalStepOutcome>, EngineError> {
    let listed = files
        .iter()
        .map(|file| format!("- `{file}`"))
        .collect::<Vec<_>>()
        .join("\n");
    let waited = ask(
        shared,
        feature_id,
        step_id,
        &zone_key(repo, files),
        "La task tocó archivos fuera de su zona",
        format!("En `{repo}`:\n\n{listed}"),
        vec![
            option("approve", "Integrar igual"),
            option("reject", "Devolver a desarrollo"),
        ],
        cmd_rx,
    )
    .await?;
    Ok(match waited {
        TaskWaitOutcome::Resolved(task) => {
            let response = task.response.unwrap_or_default();
            (response.selected_option.as_deref() != Some("approve")).then(|| {
                InternalStepOutcome::Failed {
                    findings: vec![format!(
                        "No toques estos archivos de {repo}, están fuera de la zona: {}",
                        files.join(", ")
                    )],
                }
            })
        }
        TaskWaitOutcome::Paused => Some(InternalStepOutcome::Paused),
        TaskWaitOutcome::Cancelled => Some(InternalStepOutcome::Cancelled),
    })
}

/// Asks once per `key` and waits for the answer.
#[allow(clippy::too_many_arguments)]
async fn ask(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    key: &str,
    title: &str,
    instructions_md: String,
    options: Vec<HumanTaskOption>,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<TaskWaitOutcome, EngineError> {
    let task = match shared
        .store
        .find_task_by_logical_key(feature_id, key)
        .await?
    {
        Some(existing) => existing,
        None => {
            let created = shared
                .store
                .create_human_task_with_key(
                    NewHumanTask {
                        feature_id: feature_id.to_owned(),
                        step: step_id.to_owned(),
                        kind: HumanTaskKind::Approval,
                        title: title.to_owned(),
                        instructions_md,
                        options,
                        expected_response: "approve o reject.".to_owned(),
                    },
                    Some(key),
                    Some(&shared.redactor),
                )
                .await?;
            shared
                .events
                .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
                    created.task.clone(),
                )));
            shared
                .events
                .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                    &created.feature,
                )));
            created.task
        }
    };
    wait_for_task_resolution(shared, &task.id, cmd_rx).await
}

fn option(id: &str, label: &str) -> HumanTaskOption {
    HumanTaskOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    }
}

/// Renames the new migrations of the task whose number the session already has.
async fn renumber(cli: &GitCli, task: &TaskRepo, integration: &Path) -> Result<(), EngineError> {
    let range = format!("HEAD...{}", task.info.branch);
    let added = cli
        .run(
            integration,
            [
                "diff",
                "--diff-filter=A",
                "--name-only",
                "--no-renames",
                "-z",
                &range,
            ],
        )
        .await?;
    let paths = added.stdout_lossy();
    let mut folders = BTreeMap::<_, Vec<_>>::new();
    for path in paths.split('\0') {
        if let Some((folder, name)) = path.rsplit_once('/')
            && folder.ends_with("migrations")
        {
            folders.entry(folder).or_default().push(name.to_owned());
        }
    }
    let mut renames = Vec::new();
    for (folder, incoming) in folders {
        let output = cli
            .run(integration, ["ls-files", "-z", "--", folder])
            .await?;
        let existing = output
            .stdout_lossy()
            .split('\0')
            .filter_map(|path| path.rsplit_once('/').map(|(_, name)| name.to_owned()))
            .collect::<Vec<_>>();
        renames.extend(
            renumber_migrations(&existing, &incoming)
                .into_iter()
                .rev()
                .map(|(from, to)| (format!("{folder}/{from}"), format!("{folder}/{to}"))),
        );
    }
    if renames.is_empty() {
        return Ok(());
    }
    stage_delivery::require_clean(cli, &task.info.path).await?;
    let result: Result<(), EngineError> = async {
        for (from, to) in renames {
            cli.run(&task.info.path, ["mv", "--", &from, &to]).await?;
        }
        cli.run(
            &task.info.path,
            ["commit", "-m", "chore: renumber migrations for the session"],
        )
        .await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        cli.run(&task.info.path, ["reset", "--hard", "HEAD"])
            .await?;
    }
    result
}

/// The tasks of the session that exist, with where each one is.
pub(crate) async fn scheduled_tasks(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<(Vec<ScheduledTask>, Vec<BacklogItem>, usize), EngineError> {
    let Some(backlog) = thread_backlog::latest_confirmed(shared, thread_id).await? else {
        return Ok((Vec::new(), Vec::new(), 0));
    };
    let mut tasks = Vec::new();
    let mut items = Vec::new();
    let mut skips = Vec::new();
    let mut decisions = 0;
    for item in backlog.items {
        let Some(feature_id) = item.feature_id.clone() else {
            continue;
        };
        let feature = shared.store.get_feature(&feature_id).await?;
        let started = feature.workflow_started_at.is_some();
        let waits_for_user = started && feature.status == "waiting_for_user";
        if waits_for_user {
            decisions += 1;
        }
        tasks.push(ScheduledTask {
            entry: thread_backlog::entry(&item, thread_backlog::state_of(&feature.status)?),
            started,
            waits_for_user,
        });
        let skipped = shared.store.skipped_plan_dependencies(&feature_id).await?;
        if !skipped.is_empty() {
            skips.push((item.key.clone(), skipped));
        }
        items.push(item);
    }
    kern_core::without_skipped(&mut tasks, &skips);
    Ok((tasks, items, decisions))
}

/// A blocked task that a not-started task of the same plan waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlockedDependency {
    pub key: String,
    pub feature_id: String,
    pub readable_id: String,
    pub title: String,
}

/// The blocked tasks that `feature_id` waits for. Empty for a task outside a
/// plan, already started, or that waits for nothing blocked.
pub(crate) async fn blocked_dependencies(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<BlockedDependency>, EngineError> {
    let thread = match shared.store.thread_of_feature(feature_id).await {
        Ok(thread) => thread,
        Err(store::StoreError::NotFound(_)) => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let (tasks, items, _) = scheduled_tasks(shared, &thread.id).await?;
    let Some(item) = items
        .iter()
        .find(|item| item.feature_id.as_deref() == Some(feature_id))
    else {
        return Ok(Vec::new());
    };
    if tasks
        .iter()
        .any(|task| task.entry.key == item.key && task.started)
    {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for key in kern_core::blocked_dependencies(&tasks, &item.key) {
        let Some(dependency_id) = items
            .iter()
            .find(|other| other.key == key)
            .and_then(|other| other.feature_id.clone())
        else {
            continue;
        };
        let dependency = shared.store.get_feature(&dependency_id).await?;
        found.push(BlockedDependency {
            key,
            feature_id: dependency.id,
            readable_id: dependency.readable_id,
            title: dependency.title,
        });
    }
    Ok(found)
}

/// For a task of a confirmed plan that has not started: why Kern has not
/// started it yet (a `QueueReason`), or `starting` when the scheduler takes it
/// on its next pass. `None` for a task outside a plan or already started.
pub(crate) async fn plan_queue(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<&'static str>, EngineError> {
    let thread = match shared.store.thread_of_feature(feature_id).await {
        Ok(thread) => thread,
        Err(store::StoreError::NotFound(_)) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let (tasks, items, decisions) = scheduled_tasks(shared, &thread.id).await?;
    let Some(item) = items
        .iter()
        .find(|item| item.feature_id.as_deref() == Some(feature_id))
    else {
        return Ok(None);
    };
    if tasks
        .iter()
        .any(|task| task.entry.key == item.key && task.started)
    {
        return Ok(None);
    }
    let plan = kern_core::schedule(&tasks, shared.work_queue.limits().agents, decisions);
    Ok(Some(
        plan.queued
            .iter()
            .find(|(key, _)| *key == item.key)
            .map_or("starting", |(_, reason)| reason.as_str()),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn git_ok(cwd: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[tokio::test]
    async fn the_work_of_every_dependency_is_brought_into_the_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git_ok(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-q", "-m", "base"]);
        for (branch, file, text) in [("dep-a", "a.txt", "a\n"), ("dep-b", "b.txt", "b\n")] {
            git_ok(&repo, &["checkout", "-q", "-b", branch, "main"]);
            std::fs::write(repo.join(file), text).unwrap();
            git_ok(&repo, &["add", "."]);
            git_ok(&repo, &["commit", "-q", "-m", branch]);
        }
        git_ok(&repo, &["checkout", "-q", "-b", "clash", "main"]);
        std::fs::write(repo.join("a.txt"), "other\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-q", "-m", "clash"]);
        git_ok(&repo, &["checkout", "-q", "dep-a"]);

        let mut config = git::GitConfig::new(dir.path());
        config
            .extra_env
            .insert("GIT_AUTHOR_NAME".into(), "t".into());
        config
            .extra_env
            .insert("GIT_AUTHOR_EMAIL".into(), "t@t".into());
        config
            .extra_env
            .insert("GIT_COMMITTER_NAME".into(), "t".into());
        config
            .extra_env
            .insert("GIT_COMMITTER_EMAIL".into(), "t@t".into());
        let cli = GitCli::new(config);
        let left_out =
            merge_dependency_branches(&cli, &repo, &["dep-b".to_owned(), "clash".to_owned()]).await;
        assert!(repo.join("b.txt").exists(), "the other dependency is in");
        assert_eq!(left_out, ["clash"], "a conflict is left out and aborted");
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "a\n");
    }

    #[test]
    fn only_a_task_of_a_stage_waits_to_be_pushed_with_the_stage() {
        assert!(commit_pushes_task_branch(None));
        assert!(commit_pushes_task_branch(Some(
            protocol::DeliveryMode::PerTask
        )));
        assert!(!commit_pushes_task_branch(Some(
            protocol::DeliveryMode::default()
        )));
    }
}
