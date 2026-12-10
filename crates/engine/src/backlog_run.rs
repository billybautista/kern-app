//! How the tasks of a confirmed backlog run: they start on their own in order,
//! skip the approvals the confirmation covers unless there is a risk, and join the
//! branch of the session instead of opening their own pull request.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use git::{GitCli, MergeOutcome, WorktreeInfo};
use kern_core::{
    HumanTaskKind, HumanTaskOption, ScheduledTask, WorkState, files_outside_zone,
    renumber_migrations, risk_cause_in_text, risk_in_paths,
};
use protocol::{BacklogItem, Brief, FeatureEventKind};
use serde_json::json;
use store::{NewHumanTask, Repository, WorktreeState};
use tokio::sync::mpsc;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::{FeatureNotification, KernStepContext, KernStepRepo, StepResult};
use crate::feature_runner::{
    InternalStepOutcome, RunnerCommand, TaskWaitOutcome, emit_feature_event,
    wait_for_task_resolution,
};
use crate::setter::{feature_to_summary, task_record_to_protocol};
use crate::workflow_model::{
    AgentPermission, ApprovalKind, KernStepKind, Step, StepKind, Workflow,
};
use crate::{stage_delivery, thread_backlog};

/// The confirmed backlog a task belongs to.
#[derive(Debug, Clone)]
pub(crate) struct Cover {
    pub thread_id: String,
    pub version: u32,
    pub item: BacklogItem,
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
                .into_iter()
                .find(|item| item.feature_id.as_deref() == Some(feature_id))?;
            Some(Cover {
                thread_id: thread.id.clone(),
                version: backlog.version,
                item,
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
        // A workflow without a plan approval still stops on risk, before writing.
        StepKind::Agent { agent_id }
            if writes(workflow, agent_id) && !plan_approval_before(workflow, step) =>
        {
            stop_on_risk(shared, feature_id, &step.id, cmd_rx).await
        }
        StepKind::Approval { approval, .. } => {
            let risk = match approval {
                ApprovalKind::Brief => None,
                ApprovalKind::Plan => planned_risk(shared, feature_id)
                    .await?
                    .map(|(risk, _)| risk),
                // Checked again against what really changed.
                ApprovalKind::Delivery => risk_in_paths(&changed_files(shared, feature_id).await?),
                ApprovalKind::Custom => return Ok(None),
            };
            if risk.is_some() {
                return Ok(None);
            }
            let mut output = json!({ "coveredByBacklog": cover.version });
            match approval {
                // Missing evidence stops a delivery, approved or covered.
                ApprovalKind::Delivery => {
                    let gaps = crate::feature_runner::evidence_gaps(
                        shared,
                        feature_id,
                        workflow,
                        execution_key,
                    )
                    .await?;
                    if !gaps.is_empty() {
                        return Ok(None);
                    }
                }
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
                ApprovalKind::Brief | ApprovalKind::Custom => {}
            }
            Ok(Some(InternalStepOutcome::Passed {
                output: Some(output),
            }))
        }
        StepKind::Kern { kern } if *kern == integration_step(workflow) => {
            if *kern == KernStepKind::Commit {
                // The commit runs first, and integrates right after.
                return Ok(None);
            }
            integrate(shared, feature_id, cover, &step.id, cycle, cmd_rx)
                .await
                .map(Some)
        }
        StepKind::Kern {
            kern: KernStepKind::PullRequest | KernStepKind::ManualVerification,
        } => Ok(Some(covered(cover))),
        _ => Ok(None),
    }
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

fn writes(workflow: &Workflow, agent_id: &str) -> bool {
    workflow
        .find_agent(agent_id)
        .is_some_and(|agent| agent.permissions == AgentPermission::Write)
}

fn plan_approval_before(workflow: &Workflow, step: &Step) -> bool {
    workflow
        .steps
        .iter()
        .take_while(|other| other.id != step.id)
        .any(|other| {
            matches!(
                &other.kind,
                StepKind::Approval {
                    approval: ApprovalKind::Plan,
                    ..
                }
            )
        })
}

/// The risk of what is about to be built: the plan, or the brief without one.
/// The risk a task's plan (or, before it, its brief) names, and the word that
/// names it.
async fn planned_risk(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<(&'static str, &'static str)>, EngineError> {
    if let Some(plan) = shared.store.latest_feature_plan(feature_id).await? {
        return Ok(risk_cause_in_text(&plan.plan_json));
    }
    let Some(record) = shared.store.get_feature_brief(feature_id, None).await? else {
        return Ok(None);
    };
    let brief: Brief = serde_json::from_str(&record.brief_json)?;
    Ok(risk_cause_in_text(&brief_text(&brief)))
}

/// Why a task of a confirmed backlog still asks to approve its plan: the
/// confirmation does not cover a risk. `None` outside a backlog or without one.
pub(crate) async fn plan_risk_note(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<String>, EngineError> {
    if cover_of(shared, feature_id).await?.is_none() {
        return Ok(None);
    }
    Ok(planned_risk(shared, feature_id).await?.map(|(risk, word)| {
        format!(
            "Al confirmar el plan del chat aprobaste esta task, pero su plan técnico toca {risk} \
             (menciona «{word}») y eso Kern siempre te lo pregunta. Revisalo antes de que se \
             escriba código."
        )
    }))
}

/// Everything a brief says it will build. The brief of a backlog task keeps the
/// title in its use case and the folders of its zone in the changes.
fn brief_text(brief: &Brief) -> String {
    let use_cases = brief
        .use_cases
        .iter()
        .flat_map(|case| [case.title.as_str(), case.description.as_str()]);
    let repos = brief.affected_repos.iter().flat_map(|repo| {
        std::iter::once(repo.reason.as_str()).chain(repo.changes.iter().map(String::as_str))
    });
    let criteria = brief
        .acceptance_criteria
        .iter()
        .map(|criterion| criterion.statement.as_str());
    std::iter::once(brief.summary.as_str())
        .chain(use_cases)
        .chain(repos)
        .chain(criteria)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `None` lets the agent write.
async fn stop_on_risk(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Option<InternalStepOutcome>, EngineError> {
    let Some((risk, word)) = planned_risk(shared, feature_id).await? else {
        return Ok(None);
    };
    let waited = ask(
        shared,
        feature_id,
        step_id,
        &format!("risk:{risk}"),
        "La task tiene un riesgo",
        format!("Toca {risk} (menciona «{word}»). La confirmación del backlog no lo cubre."),
        vec![
            option("approve", "Desarrollar igual"),
            option("reject", "Frenar la task"),
        ],
        cmd_rx,
    )
    .await?;
    Ok(match waited {
        TaskWaitOutcome::Resolved(task) => {
            let response = task.response.unwrap_or_default();
            (response.selected_option.as_deref() != Some("approve")).then(|| {
                InternalStepOutcome::Blocked {
                    reason: format!("Se frenó la task por el riesgo: {risk}."),
                }
            })
        }
        TaskWaitOutcome::Paused => Some(InternalStepOutcome::Paused),
        TaskWaitOutcome::Cancelled => Some(InternalStepOutcome::Cancelled),
    })
}

fn covered(cover: &Cover) -> InternalStepOutcome {
    InternalStepOutcome::Passed {
        output: Some(json!({ "coveredByBacklog": cover.version })),
    }
}

/// The last delivery step: its failure is what sends the task back to development.
pub(crate) fn integration_step(workflow: &Workflow) -> KernStepKind {
    [KernStepKind::ManualVerification, KernStepKind::PullRequest]
        .into_iter()
        .find(|wanted| {
            workflow
                .steps
                .iter()
                .any(|step| matches!(&step.kind, StepKind::Kern { kern } if kern == wanted))
        })
        .unwrap_or(KernStepKind::Commit)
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

async fn changed_files(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<String>, EngineError> {
    let manager = git::WorktreeManager::new(shared.git_config.clone());
    let mut files = Vec::new();
    for task in task_repos(shared, feature_id).await? {
        let changes = manager.changes(&task.info).await?;
        files.extend(changes.files.into_iter().map(|file| file.path));
    }
    Ok(files)
}

/// Merges the committed task into the branch of the session and verifies the whole.
/// What breaks goes back to the task, with the log.
pub(crate) async fn integrate(
    shared: &EngineShared,
    feature_id: &str,
    cover: &Cover,
    step_id: &str,
    cycle: u32,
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

        let outcome = verify(shared, feature_id, step_id, cycle, &covered, &before, cmd_rx).await?;
        if matches!(outcome, InternalStepOutcome::Passed { .. }) {
            let after = stage_delivery::integrated(shared, &cover.thread_id, &covered).await?;
            for repo in &after {
                stage_delivery::require_clean(&cli, &repo.worktree).await?;
                if expected.get(&repo.worktree) != Some(&repo.sha) {
                    return Err(EngineError::InvalidState("Cambió el código durante la verificación.".to_owned()));
                }
            }
            let snapshot = stage_delivery::snapshot(&covered, &stage_delivery::heads(&after))?;
            shared.store.finish_integration(&cover.thread_id, Some(&snapshot)).await?;
            return Ok(InternalStepOutcome::Passed { output: Some(
                json!({ "integrated": branch, "coveredByBacklog": cover.version }),
            ) });
        }
        Ok(outcome)
    }.await;
    shared.test_sessions.forget(feature_id).await;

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

/// Runs the checks and the tests of the criteria on the integrated code.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn verify(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    items: &[BacklogItem],
    integrated: &[stage_delivery::Integrated],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let branch = integration_branch(&shared.store.thread_of_feature(feature_id).await?.id);
    shared.test_sessions.forget(feature_id).await;
    let mut repos = Vec::new();
    for done in integrated {
        if let Some(install) = &done.repo.commands.install {
            GitCli::new(shared.git_config.clone())
                .run_install(&done.worktree, install)
                .await?;
        }
        repos.push(KernStepRepo {
            repo_id: done.repo.id.clone(),
            repo_name: done.repo.name.clone(),
            worktree_path: done.worktree.clone(),
            branch: branch.clone(),
            base_branch: done.base_branch.clone(),
        });
    }
    let mut suites = vec![(feature_id, KernStepKind::Checks, Vec::new())];
    let worktrees: Vec<_> = repos
        .iter()
        .map(|repo| (repo.repo_id.clone(), repo.worktree_path.clone()))
        .collect();
    let mut ports = BTreeSet::new();
    for id in items.iter().filter_map(|item| item.feature_id.as_deref()) {
        let owned: BTreeSet<_> = shared
            .store
            .list_feature_worktrees(id)
            .await?
            .into_iter()
            .map(|record| record.repo_id)
            .collect();
        if owned.is_empty() {
            continue;
        }
        for (kind, check) in [
            (KernStepKind::FunctionalTests, "e2e"),
            (KernStepKind::BrowserTests, "browser"),
        ] {
            let only = repos
                .iter()
                .filter(|repo| owned.contains(&repo.repo_id))
                .map(|repo| crate::events::FailedCheck {
                    repo_id: repo.repo_id.clone(),
                    check: check.to_owned(),
                })
                .collect::<Vec<_>>();
            if !only.is_empty() {
                suites.push((id, kind, only));
            }
        }
        let specs = crate::session_services::load_session_services(
            &shared.store,
            id,
            &feature.workspace_id,
            &worktrees,
            shared.test_sessions.leases(),
        )
        .await?;
        ports.extend(
            specs
                .into_iter()
                .flat_map(|repo| repo.services)
                .map(|service| service.port),
        );
    }
    let ports: Vec<_> = ports.into_iter().collect();
    for (owner, kind, only) in suites {
        let context = KernStepContext {
            feature_id: owner.to_owned(),
            step_id: format!("integration:{step_id}:{feature_id}"),
            cycle,
            repos: repos.clone(),
            only,
            session: shared.test_sessions.of(feature_id),
        };
        let work = shared.kern_runner.run(context, kind);
        let result = match crate::test_session::run_tests(shared, feature_id, &ports, cmd_rx, work)
            .await?
        {
            Ok(result) => result,
            Err(crate::work_queue::Halt::Paused) => return Ok(InternalStepOutcome::Paused),
            Err(crate::work_queue::Halt::Cancelled) => return Ok(InternalStepOutcome::Cancelled),
        };
        match result {
            StepResult::Passed { .. } => {}
            StepResult::Failed { findings } => {
                return Ok(InternalStepOutcome::Failed { findings });
            }
            StepResult::Blocked { reason } => {
                return Ok(InternalStepOutcome::Blocked { reason });
            }
            StepResult::NeedsServicePermission { host } => {
                return Ok(InternalStepOutcome::Blocked {
                    reason: format!("Falta el permiso para levantar las apps ({host})."),
                });
            }
        }
    }
    emit_feature_event(
        shared,
        feature_id,
        FeatureEventKind::StepFinished,
        json!({ "stepId": step_id, "integrationVerified": true }),
    )
    .await?;
    Ok(InternalStepOutcome::Passed { output: None })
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
        items.push(item);
    }
    Ok((tasks, items, decisions))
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
