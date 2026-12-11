//! Public `EngineHandle` facade and per-feature tokio task registry.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agents::{AgentProvider, ProviderRegistry};
use git::{CleanupResult, GitConfig, WorktreeInfo, WorktreeManager, WorktreeSpec};
use kern_core::{
    ClockInterval, FeatureCommand, HumanTaskKind, Redactor, compute_durations, parse_rfc3339_ms,
};
use protocol::{
    AttachmentKindInfo, Brief, BriefVersion, FeatureApplyWorkflowParams, FeatureAttachmentInput,
    FeatureDeliveryInfo, FeatureDetail, FeatureDurationsInfo, FeatureEventKind, FeatureStepInfo,
    FeatureSummary, FeatureWorktreeInfo, ScopeSizeInfo, StepExecutionStatus, WorktreeStateInfo,
};
use serde_json::json;
use store::{
    AttachmentKind, StartWorkflow, StepStatus, Store, TaskTarget, UpsertFeatureWorktree,
    WorktreeState,
};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio::task::JoinHandle;

use crate::builtin_templates::find_builtin_template;
use crate::error::EngineError;
use crate::events::{
    AgentTurnObserver, CrashPoint, EngineEvents, FeatureNotification, NoopAgentTurnObserver,
    NoopEngineEvents,
};
use crate::feature_runner::{RunnerCommand, emit_feature_event, run_feature_loop};
use crate::feature_summary::{
    core_status_to_protocol, feature_to_summary, task_record_to_protocol,
};
use crate::step_planner::required_cycle_for_step;
use crate::workflow_model::{Workflow, WorkflowRepos, WorkflowValidationContext};
use crate::workflow_validate::parse_and_validate_workflow;

/// Optional crash hook invoked at deterministic [`CrashPoint`]s (for AC-10 tests).
pub type CrashHook = Arc<dyn Fn(&CrashPoint) -> bool + Send + Sync>;

/// Configuration used to construct an [`EngineHandle`].
pub struct EngineConfig {
    pub store: Store,
    pub providers: ProviderRegistry,
    pub git_config: GitConfig,
    pub events: Arc<dyn EngineEvents>,
    pub redactor: Redactor,
    /// Provider that plans when the team has no installed model. `None` takes
    /// the first registered one.
    pub setter_provider: Option<String>,
    /// Workflow of the tasks of a confirmed backlog whose project has none. `None` is
    /// the "completo" template.
    pub backlog_workflow: Option<String>,
    pub crash_hook: Option<CrashHook>,
    pub agent_turns: Arc<dyn AgentTurnObserver>,
    pub data_dir: PathBuf,
    pub browser_install_command: String,
    /// Program that adds Rust targets.
    pub rustup_program: String,
    /// Agent and heavy slots. Defaults to what the RAM of the machine allows.
    pub work_limits: crate::work_queue::WorkLimits,
    /// Process groups the previous `kernd` left alive are stopped from it at startup.
    pub process_ledger: Option<agents::ProcessLedger>,
    /// Time source for the usage-limit waits.
    pub clock: Arc<dyn kern_core::Clock>,
    /// Replaces the silence limits of every workspace. Only tests set it.
    pub idle_policy: Option<agents::IdlePolicy>,
}

impl EngineConfig {
    pub fn new(store: Store, providers: ProviderRegistry, git_config: GitConfig) -> Self {
        let redactor = Redactor::new();
        Self {
            store,
            providers,
            git_config,
            events: Arc::new(NoopEngineEvents),
            redactor,
            setter_provider: None,
            backlog_workflow: None,
            crash_hook: None,
            agent_turns: Arc::new(NoopAgentTurnObserver),
            data_dir: std::env::temp_dir().join("kern-engine-data"),
            browser_install_command: crate::setup_flow::BROWSER_INSTALL_COMMAND.to_owned(),
            rustup_program: "rustup".to_owned(),
            work_limits: crate::work_queue::WorkLimits::detect(),
            process_ledger: None,
            clock: Arc::new(agents::SystemClock),
            idle_policy: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct EngineShared {
    pub(crate) store: Store,
    pub(crate) providers: ProviderRegistry,
    pub(crate) proposals: crate::orchestrator::SessionJobs,
    pub(crate) git_config: GitConfig,
    pub(crate) events: Arc<dyn EngineEvents>,
    pub(crate) redactor: Redactor,
    pub(crate) setter_provider: Option<String>,
    pub(crate) backlog_workflow: Option<String>,
    pub(crate) crash_hook: Option<CrashHook>,
    pub(crate) agent_turns: Arc<dyn AgentTurnObserver>,
    lifecycle: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    pub(crate) data_dir: PathBuf,
    pub(crate) browser_install_command: String,
    pub(crate) rustup_program: String,
    pub(crate) work_queue: crate::work_queue::WorkQueue,
    /// Cores of the machine, for the process limits of the tools of an agent session.
    cores: usize,
    pub(crate) process_ledger: Option<agents::ProcessLedger>,
    pub(crate) usage_limits: crate::usage_limits::UsageLimits,
    pub(crate) start_heal: crate::start_heal::StartHeal,
    pub(crate) clock: Arc<dyn kern_core::Clock>,
    pub(crate) turn_gates: crate::turn_watch::TurnGates,
    pub(crate) idle_policy: Option<agents::IdlePolicy>,
}

impl EngineShared {
    /// Process limits for the tools of an agent session. They follow the number
    /// of agent slots, so a session opened after a change uses the new value.
    pub(crate) fn agent_parallelism(&self) -> std::collections::BTreeMap<String, String> {
        crate::work_queue::parallelism_env(self.cores, self.work_queue.limits().agents, |name| {
            std::env::var_os(name).is_some()
        })
    }

    pub(crate) fn agent_filesystem_profile(
        &self,
        repos: &[store::Repository],
        working_dir: &std::path::Path,
        writable_roots: &[PathBuf],
    ) -> Result<String, EngineError> {
        let checkouts: Vec<_> = repos.iter().map(|repo| PathBuf::from(&repo.path)).collect();
        let env_files: Vec<_> = repos
            .iter()
            .flat_map(|repo| {
                let root = std::path::Path::new(&repo.path);
                repo.env_files.iter().map(|name| root.join(name))
            })
            .collect();
        agents::filesystem_sandbox::provider_profile(
            &self.data_dir,
            &checkouts,
            std::slice::from_ref(&self.git_config.worktrees_root),
            &env_files,
            &[
                working_dir.to_owned(),
                self.data_dir.join(crate::setup_flow::TOOLS_DIR),
            ],
            writable_roots,
        )
        .map_err(|err| EngineError::InvalidState(err.to_string()))
    }
}

pub(crate) struct AgentTurnGuard {
    observer: Arc<dyn AgentTurnObserver>,
    feature_id: String,
}

impl AgentTurnGuard {
    pub(crate) fn start(observer: Arc<dyn AgentTurnObserver>, feature_id: &str) -> Self {
        observer.agent_turn_started(feature_id);
        Self {
            observer,
            feature_id: feature_id.to_owned(),
        }
    }
}

impl Drop for AgentTurnGuard {
    fn drop(&mut self) {
        self.observer.agent_turn_finished(&self.feature_id);
    }
}

impl EngineShared {
    pub(crate) async fn lifecycle_gate(
        &self,
        feature_id: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut guard = match self.lifecycle.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard
                .entry(feature_id.to_owned())
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        gate.lock_owned().await
    }

    pub(crate) fn should_crash(&self, point: &CrashPoint) -> bool {
        self.crash_hook.as_ref().is_some_and(|hook| hook(point))
    }

    pub(crate) fn default_provider(&self) -> Result<Arc<dyn AgentProvider>, EngineError> {
        if let Some(ref preferred) = self.setter_provider
            && let Some(p) = self.providers.get(preferred)
        {
            return Ok(p);
        }
        for candidate in ["claude", "codex", "cursor", "fake"] {
            if let Some(p) = self.providers.get(candidate) {
                return Ok(p);
            }
        }
        Err(EngineError::InvalidState(
            "no hay ningún proveedor de agentes registrado".to_owned(),
        ))
    }
}

struct FeatureTaskEntry {
    cmd_tx: mpsc::Sender<RunnerCommand>,
    handle: JoinHandle<()>,
}

/// Thread-safe handle managing per-feature workflow execution tasks.
///
/// Each active feature owns its own independent tokio task and channel; there is
/// no shared mutable workflow state between concurrent features.
#[derive(Clone)]
pub struct EngineHandle {
    shared: EngineShared,
    tasks: Arc<Mutex<HashMap<String, FeatureTaskEntry>>>,
}

impl fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active_count = match self.tasks.lock() {
            Ok(g) => g.len(),
            Err(p) => p.into_inner().len(),
        };
        f.debug_struct("EngineHandle")
            .field("active_tasks", &active_count)
            .finish()
    }
}

impl EngineHandle {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            shared: EngineShared {
                store: config.store,
                providers: config.providers,
                proposals: Default::default(),
                git_config: config.git_config,
                events: config.events,
                redactor: config.redactor,
                setter_provider: config.setter_provider,
                backlog_workflow: config.backlog_workflow,
                crash_hook: config.crash_hook,
                agent_turns: config.agent_turns,
                lifecycle: Arc::new(Mutex::new(HashMap::new())),
                data_dir: config.data_dir,
                browser_install_command: config.browser_install_command,
                rustup_program: config.rustup_program,
                work_queue: crate::work_queue::WorkQueue::new(config.work_limits),
                cores: std::thread::available_parallelism().map_or(1, usize::from),
                process_ledger: config.process_ledger,
                usage_limits: crate::usage_limits::UsageLimits::default(),
                start_heal: crate::start_heal::StartHeal::default(),
                clock: config.clock,
                turn_gates: Default::default(),
                idle_policy: config.idle_policy,
            },
            tasks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn store(&self) -> &Store {
        &self.shared.store
    }

    /// Creates a task in a new thread of the workspace's General project with
    /// `brief_json` as its approved brief, as confirming a plan does. Tests use it
    /// to reach a task without going through a plan; the runner is not spawned.
    #[doc(hidden)]
    pub async fn create_task_for_tests(
        &self,
        workspace_id: &str,
        title: &str,
        description: &str,
        brief_json: &str,
    ) -> Result<FeatureDetail, EngineError> {
        self.create_approved_task(
            TaskTarget::Workspace(workspace_id),
            title,
            description,
            brief_json,
        )
        .await
    }

    /// Like [`Self::create_task_for_tests`], for a task of a session.
    #[doc(hidden)]
    pub async fn create_thread_task_for_tests(
        &self,
        thread_id: &str,
        title: &str,
        description: &str,
        brief_json: &str,
    ) -> Result<FeatureDetail, EngineError> {
        self.create_approved_task(
            TaskTarget::Thread(thread_id),
            title,
            description,
            brief_json,
        )
        .await
    }

    async fn create_approved_task(
        &self,
        target: TaskTarget<'_>,
        title: &str,
        description: &str,
        brief_json: &str,
    ) -> Result<FeatureDetail, EngineError> {
        let brief: Brief = serde_json::from_str(brief_json)?;
        let (feature, _) = self
            .shared
            .store
            .create_planned_feature_in(
                target,
                title,
                description,
                crate::thread_backlog::FIRST_STEP,
                now_epoch_ms(),
                &self.shared.redactor.redact(&serde_json::to_string(&brief)?),
            )
            .await?;
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &feature,
            )));
        self.get_feature(&feature.id).await
    }

    /// Validates and persists a workflow (either raw YAML or built-in/repo `templateId`)
    /// onto `feature_id`.
    pub async fn apply_workflow(
        &self,
        params: FeatureApplyWorkflowParams,
    ) -> Result<FeatureDetail, EngineError> {
        let (yaml, source) = match (params.yaml, params.template_id) {
            (Some(y), None) => (y, "custom".to_owned()),
            (None, Some(tid)) => {
                let tpl = find_builtin_template(&tid)
                    .ok_or_else(|| EngineError::NotFound(format!("workflow template '{tid}'")))?;
                (tpl.yaml, "builtin".to_owned())
            }
            _ => {
                return Err(EngineError::InvalidInput(
                    "indicá exactamente uno de yaml o templateId".to_owned(),
                ));
            }
        };

        let _gate = self.shared.lifecycle_gate(&params.feature_id).await;
        let feature = self.shared.store.get_feature(&params.feature_id).await?;
        // The workflow of a started task is fixed.
        if feature.workflow_started_at.is_some() {
            let current = self
                .shared
                .store
                .get_feature_workflow(&params.feature_id)
                .await?;
            if current.is_some_and(|current| current.yaml == yaml) {
                return self.get_feature(&params.feature_id).await;
            }
            return Err(EngineError::InvalidState(
                "la task ya empezó: su workflow no se puede cambiar".to_owned(),
            ));
        }
        let ws = self.shared.store.feature_workspace(&feature.id).await?;
        let known_repos: BTreeSet<String> =
            ws.repositories.iter().map(|r| r.name.clone()).collect();
        let ctx = WorkflowValidationContext {
            known_repos: if known_repos.is_empty() {
                None
            } else {
                Some(known_repos)
            },
            known_providers: None,
            resolved_repos: None,
        };

        let mut workflow =
            parse_and_validate_workflow(&yaml, Some(&ctx)).map_err(EngineError::WorkflowInvalid)?;
        // The task already has its brief: it starts at the first step after it.
        workflow.drop_setter_steps();
        let model_json = serde_json::to_string(&workflow)?;

        self.shared
            .store
            .save_feature_workflow(
                &params.feature_id,
                &workflow.name,
                &source,
                &yaml,
                &model_json,
            )
            .await?;

        self.get_feature(&params.feature_id).await
    }

    /// Ensures isolated worktrees for the feature's repositories, fixes its workflow
    /// and starts execution from the first step.
    pub async fn start_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let feature = self.shared.store.get_feature(feature_id).await?;
        let brief_rec = self
            .shared
            .store
            .get_feature_brief(feature_id, None)
            .await?
            .ok_or_else(|| EngineError::FeatureNotReady("la task no tiene brief".to_owned()))?;

        // A repeated start reuses the snapshot: nothing is resolved or rebuilt again.
        if feature.workflow_started_at.is_some() {
            let receipt = self
                .shared
                .store
                .enable_workflow_execution(
                    feature_id,
                    &StartWorkflow::default(),
                    Some(&self.shared.redactor),
                )
                .await?;
            self.publish_workflow_gate_resolution(receipt);
            self.ensure_runner_spawned(feature_id);
            self.send_cmd(feature_id, RunnerCommand::Resume);
            return self.get_feature(feature_id).await;
        }

        // A task of a plan runs after the tasks it depends on, whoever starts it.
        if let Some(reason @ ("dependencies" | "blocked")) =
            crate::backlog_run::plan_queue(&self.shared, feature_id).await?
        {
            return Err(EngineError::FeatureNotReady(if reason == "blocked" {
                "una task de la que depende está bloqueada".to_owned()
            } else {
                "espera a que terminen las tasks de las que depende".to_owned()
            }));
        }
        let brief: Brief = serde_json::from_str(&brief_rec.brief_json)?;
        let cover = crate::backlog_run::cover_of(&self.shared, feature_id).await?;
        // Decided here, before any agent can write.
        crate::task_size::record_promotion(&self.shared, feature_id).await?;
        let size = crate::task_size::size_of(&self.shared, feature_id)
            .await?
            .map(|(_, size)| size.effective);
        // Confirming the plan approved the brief; an older task never approved stays put.
        if brief_rec.approved_at.is_none() {
            return Err(EngineError::FeatureNotReady(
                "el brief de esta task no fue aprobado".to_owned(),
            ));
        }
        let short = size == Some(ScopeSizeInfo::Small);
        let resolved =
            crate::workflow_resolution::resolve(&self.shared, feature_id, short, cover.is_some())
                .await?;
        let workflow: Workflow = resolved.workflow;
        if cover.is_some() && !crate::backlog_run::can_integrate(&workflow) {
            return Err(EngineError::FeatureNotReady(
                "el workflow no hace commit: las tasks de un backlog no se podrían integrar"
                    .to_owned(),
            ));
        }
        let ws = self.shared.store.feature_workspace(&feature.id).await?;

        // Determine target repositories from explicit workflow repos or the brief.
        let target_repo_names: Vec<String> = match &workflow.repos {
            WorkflowRepos::Explicit(list) => list.clone(),
            WorkflowRepos::Setter => brief
                .affected_repos
                .iter()
                .map(|r| r.repo.clone())
                .collect(),
        };

        // The project may have dropped a repository after the brief was approved.
        let all = self
            .shared
            .store
            .list_repositories(&feature.workspace_id)
            .await?;
        let dropped = all.iter().find(|repo| {
            target_repo_names.contains(&repo.name)
                && !ws.repositories.iter().any(|kept| kept.id == repo.id)
        });
        if let Some(repo) = dropped {
            return Err(EngineError::FeatureNotReady(format!(
                "el proyecto ya no tiene el repositorio '{}' que necesita esta task",
                repo.name
            )));
        }

        if !target_repo_names.is_empty() {
            let ctx = WorkflowValidationContext {
                known_repos: None,
                known_providers: None,
                resolved_repos: Some(target_repo_names.iter().cloned().collect()),
            };
            parse_and_validate_workflow(&resolved.yaml, Some(&ctx))
                .map_err(EngineError::WorkflowInvalid)?;
        }

        let target_repos: Vec<&store::Repository> = ws
            .repositories
            .iter()
            .filter(|r| {
                target_repo_names.is_empty() || target_repo_names.iter().any(|name| name == &r.name)
            })
            .collect();

        // The developer step may name the branch; the default is `feat/{task}`.
        let branch_template = Some(
            workflow
                .steps
                .iter()
                .find_map(|step| step.branch.clone())
                .unwrap_or_else(|| crate::workflow_model::DEFAULT_BRANCH_TEMPLATE.to_owned()),
        );

        // Ensure isolated worktrees for all target git repositories.
        let wt_manager = WorktreeManager::new(self.shared.git_config.clone());
        for repo in target_repos {
            let repo_path = PathBuf::from(&repo.path);
            if !repo_path.join(".git").exists() {
                continue;
            }
            // A task of a backlog starts from what its session already integrated;
            // one delivered on its own, from the task it depends on.
            let stacked = match &cover {
                Some(cover) => {
                    crate::backlog_run::stacked_on(&self.shared, cover, &repo.id).await?
                }
                None => None,
            };
            let session_branch = match &cover {
                Some(cover) if cover.per_task() => stacked.clone(),
                Some(cover) => {
                    let branch = crate::backlog_run::integration_branch(&cover.thread_id);
                    let head = format!("refs/heads/{branch}");
                    wt_manager
                        .cli()
                        .run_raw(&repo_path, ["show-ref", "--verify", "--quiet", &head])
                        .await?
                        .success
                        .then_some(branch)
                }
                None => None,
            };
            let spec = WorktreeSpec {
                workspace_slug: ws.workspace.name.clone(),
                feature_readable_id: feature.readable_id.clone(),
                feature_id: feature.id.clone(),
                feature_slug: feature.title.clone(),
                repo_name: repo.name.clone(),
                repo_path,
                install_cmd: None,
                branch_template: branch_template.clone(),
            };
            let wt = match &session_branch {
                Some(branch) => wt_manager.ensure_checkout_from(spec, branch).await?,
                None => wt_manager.ensure_checkout(spec).await?,
            };
            if let Some(cover) = cover.as_ref().filter(|cover| cover.per_task()) {
                // The worktree starts from one dependency; the work of the others
                // that are not merged yet comes in with a merge.
                let others =
                    crate::backlog_run::also_stacked_on(&self.shared, cover, &repo.id).await?;
                let left_out = crate::backlog_run::merge_dependency_branches(
                    wt_manager.cli(),
                    &wt.path,
                    &others,
                )
                .await;
                for branch in left_out {
                    tracing::warn!(
                        feature_id = %feature.id,
                        branch = %branch,
                        "a dependency branch did not merge into the worktree"
                    );
                }
            }
            self.shared
                .store
                .upsert_feature_worktree(UpsertFeatureWorktree {
                    feature_id: feature.id.clone(),
                    repo_id: repo.id.clone(),
                    path: wt.path.to_string_lossy().into_owned(),
                    branch: wt.branch.clone(),
                    // A stacked task's pull request targets the branch it started from.
                    base_branch: stacked.clone().unwrap_or_else(|| wt.base_branch.clone()),
                    base_sha: wt.base_sha.clone(),
                    manifest_fingerprint: wt.manifest_fingerprint.clone(),
                    state: WorktreeState::Active,
                })
                .await?;
            emit_feature_event(
                &self.shared,
                feature_id,
                FeatureEventKind::Worktree,
                json!({
                    "repoId": repo.id,
                    "repoName": repo.name,
                    "path": wt.path.to_string_lossy(),
                    "branch": wt.branch,
                    "state": "active",
                }),
            )
            .await?;
        }

        let start = StartWorkflow {
            snapshot: resolved.snapshot,
        };
        let receipt = self
            .shared
            .store
            .enable_workflow_execution(feature_id, &start, Some(&self.shared.redactor))
            .await?;
        self.publish_workflow_gate_resolution(receipt);

        self.ensure_runner_spawned(feature_id);
        self.send_cmd(feature_id, RunnerCommand::Resume);

        self.get_feature(feature_id).await
    }

    fn publish_workflow_gate_resolution(&self, receipt: store::EnableWorkflowReceipt) {
        if let Some(resolved) = receipt.resolved_task {
            self.shared
                .events
                .publish(FeatureNotification::TaskResolved {
                    task: task_record_to_protocol(resolved.task),
                    feature_status: core_status_to_protocol(resolved.feature_status),
                    remaining_pending_tasks: resolved.remaining_pending_tasks,
                });
        }
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
    }

    /// Changes the size of a task that has not started.
    pub async fn set_task_size(
        &self,
        params: protocol::FeatureSetSizeParams,
    ) -> Result<FeatureDetail, EngineError> {
        let feature_id = params.feature_id.as_str();
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let feature = self.shared.store.get_feature(feature_id).await?;
        if feature.workflow_started_at.is_some() {
            return Err(EngineError::InvalidState(
                "la task ya empezó: su tamaño no se puede cambiar".to_owned(),
            ));
        }
        if crate::backlog_run::cover_of(&self.shared, feature_id)
            .await?
            .is_some()
        {
            return Err(EngineError::InvalidState(
                "las tasks de un backlog no cambian de recorrido por su tamaño".to_owned(),
            ));
        }
        let latest = self
            .shared
            .store
            .get_feature_brief(feature_id, None)
            .await?
            .ok_or_else(|| {
                EngineError::FeatureNotReady("el brief todavía no fue generado".to_owned())
            })?;
        if latest.version != params.brief_version {
            return Err(EngineError::BriefVersionStale(format!(
                "el brief v{} ya no es el último",
                params.brief_version
            )));
        }
        self.shared
            .store
            .choose_task_size(feature_id, crate::task_size::size_name(params.size))
            .await?;
        crate::task_size::record_promotion(&self.shared, feature_id).await?;
        let detail = self.get_feature(feature_id).await?;
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &feature,
            )));
        Ok(detail)
    }

    pub async fn pause_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let receipt = self
            .shared
            .store
            .apply_feature_command(
                feature_id,
                FeatureCommand::Pause,
                Some(&self.shared.redactor),
            )
            .await?;
        self.send_cmd(feature_id, RunnerCommand::Pause);
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
        self.get_feature(feature_id).await
    }

    /// "Retry the step" of a feature that waits on permission requests: the
    /// runner leaves its wait through a pause and the requests are cancelled, so
    /// the resume that follows runs the step again instead of waiting on an
    /// answer nobody can give (the agent that asked may be gone). The caller
    /// holds the lifecycle gate and ends with the ordinary resume.
    async fn drop_stale_permission_waits(&self, feature_id: &str) -> Result<(), EngineError> {
        let pending = self
            .shared
            .store
            .list_pending_tasks_by_kind(feature_id, HumanTaskKind::Permission)
            .await?;
        if pending.is_empty() {
            return Err(EngineError::InvalidState(
                "la task no espera ningún permiso: respondé lo que pide".to_owned(),
            ));
        }
        let receipt = self
            .shared
            .store
            .apply_feature_command(
                feature_id,
                FeatureCommand::Pause,
                Some(&self.shared.redactor),
            )
            .await?;
        // The runner leaves its wait on this command, before it reads the
        // requests again, so cancelling them below cannot end the step.
        self.send_cmd(feature_id, RunnerCommand::Pause);
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
        for task in pending {
            let cancelled = self
                .shared
                .store
                .cancel_human_task(&task.id, Some(&self.shared.redactor))
                .await?;
            self.shared
                .events
                .publish(FeatureNotification::TaskResolved {
                    task: crate::feature_summary::task_record_to_protocol(cancelled.task),
                    feature_status: protocol::FeatureStatus::Paused,
                    remaining_pending_tasks: cancelled.remaining_pending_tasks,
                });
        }
        Ok(())
    }

    pub async fn resume_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let feature = self.shared.store.get_feature(feature_id).await?;
        if feature.status == "waiting_for_user" {
            self.drop_stale_permission_waits(feature_id).await?;
        }
        if feature.status == "blocked" {
            crate::repo_readiness::refresh_untouched_worktrees(&self.shared, feature_id).await?;
        }
        if feature.status == "blocked"
            && let Some(step_id) = self.shared.store.blocked_cycle_cap_step(feature_id).await?
        {
            let logical_key = format!("technical:{step_id}");
            let receipt = self
                .shared
                .store
                .resume_cycle_cap(
                    feature_id,
                    &step_id,
                    &logical_key,
                    Some(&self.shared.redactor),
                )
                .await?;
            self.shared
                .events
                .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                    &receipt.feature,
                )));
            if let Some(task) = receipt.cancelled_task {
                self.shared
                    .events
                    .publish(FeatureNotification::TaskResolved {
                        task: crate::feature_summary::task_record_to_protocol(task),
                        feature_status: protocol::FeatureStatus::Running,
                        remaining_pending_tasks: 0,
                    });
            }
            self.ensure_runner_spawned(feature_id);
            self.send_cmd(feature_id, RunnerCommand::Resume);
            return self.get_feature(feature_id).await;
        }
        if feature.status == "blocked" {
            let receipt = crate::turn_recovery::resume_blocked(&self.shared, feature_id).await?;
            self.shared
                .events
                .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                    &receipt.feature,
                )));
            for task in receipt.cancelled_tasks {
                self.shared
                    .events
                    .publish(FeatureNotification::TaskResolved {
                        task: crate::feature_summary::task_record_to_protocol(task),
                        feature_status: protocol::FeatureStatus::Running,
                        remaining_pending_tasks: 0,
                    });
            }
            self.ensure_runner_spawned(feature_id);
            self.send_cmd(feature_id, RunnerCommand::Resume);
            return self.get_feature(feature_id).await;
        }
        let receipt = self
            .shared
            .store
            .apply_feature_command(
                feature_id,
                FeatureCommand::Resume,
                Some(&self.shared.redactor),
            )
            .await?;
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
        self.ensure_runner_spawned(feature_id);
        self.send_cmd(feature_id, RunnerCommand::Resume);
        self.get_feature(feature_id).await
    }

    pub async fn cancel_feature(
        &self,
        feature_id: &str,
        reason: Option<String>,
    ) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        // Stop active feature task first.
        let handle = {
            let mut guard = match self.tasks.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.remove(feature_id)
        };
        if let Some(entry) = handle {
            let _ = entry.cmd_tx.try_send(RunnerCommand::Cancel);
            entry.handle.abort();
            // Whatever the runner was using must be gone before its worktrees are.
            let _ = entry.handle.await;
        }
        self.shared.usage_limits.clear_waiting(feature_id);

        // Transition feature to `cancelled` (atomically cancels pending Human Tasks too).
        let receipt = self
            .shared
            .store
            .apply_feature_command(
                feature_id,
                FeatureCommand::Cancel { reason },
                Some(&self.shared.redactor),
            )
            .await?;

        // Clean up clean worktrees and preserve dirty ones.
        let ws = self.shared.store.feature_workspace(feature_id).await?;
        let wt_records = self.shared.store.list_feature_worktrees(feature_id).await?;
        let mut wt_infos = Vec::new();
        let mut repo_ids = Vec::new();
        for rec in &wt_records {
            if rec.state != WorktreeState::Active {
                continue;
            }
            if let Some(repo) = ws.repositories.iter().find(|r| r.id == rec.repo_id) {
                wt_infos.push(WorktreeInfo {
                    repo_path: PathBuf::from(&repo.path),
                    path: PathBuf::from(&rec.path),
                    branch: rec.branch.clone(),
                    base_branch: rec.base_branch.clone(),
                    base_sha: rec.base_sha.clone(),
                    manifest_fingerprint: rec.manifest_fingerprint.clone(),
                    installed: true,
                });
                repo_ids.push(rec.repo_id.clone());
            }
        }

        if !wt_infos.is_empty() {
            let wt_manager = WorktreeManager::new(self.shared.git_config.clone());
            if let Ok(results) = wt_manager.cleanup_on_cancel(&wt_infos).await {
                for (repo_id, (_, result)) in repo_ids.into_iter().zip(results) {
                    let next_state = match result {
                        CleanupResult::Removed => WorktreeState::Removed,
                        CleanupResult::Kept { .. } => WorktreeState::Kept,
                    };
                    let _ = self
                        .shared
                        .store
                        .update_feature_worktree_state(feature_id, &repo_id, next_state)
                        .await;
                }
            }
        }

        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
        self.get_feature(feature_id).await
    }

    pub async fn get_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let feature = self.shared.store.get_feature(feature_id).await?;
        let summary = feature_to_summary(&feature);

        let attachments = self
            .shared
            .store
            .list_feature_attachments(feature_id)
            .await?
            .into_iter()
            .map(|a| FeatureAttachmentInput {
                kind: match a.kind {
                    AttachmentKind::Image => AttachmentKindInfo::Image,
                    AttachmentKind::Link => AttachmentKindInfo::Link,
                    AttachmentKind::File => AttachmentKindInfo::File,
                },
                name: a.name,
                location: a.location,
            })
            .collect();

        // A legacy snapshot shows the feature without its steps; the runner blocks it.
        let workflow = self
            .shared
            .store
            .get_feature_workflow(feature_id)
            .await?
            .and_then(|record| crate::workflow_model::stored_workflow(&record.model_json));
        let (workflow_summary, steps) = match workflow {
            Some(wf) => {
                let step_records = self.shared.store.list_feature_steps(feature_id).await?;
                let cycles = self.shared.store.get_step_cycles(feature_id).await?;

                let mut step_infos = Vec::with_capacity(wf.steps.len());
                for (idx, step) in wf.steps.iter().enumerate() {
                    let req_cycle = required_cycle_for_step(&wf, &cycles, idx);
                    let latest_for_step = step_records
                        .iter()
                        .filter(|r| r.step_id == step.id && r.execution_key.is_empty())
                        .max_by_key(|r| r.cycle);
                    let (status, cycle) = match latest_for_step {
                        Some(r) => (
                            match r.status {
                                StepStatus::Pending => StepExecutionStatus::Pending,
                                StepStatus::Running => StepExecutionStatus::Running,
                                StepStatus::Done => StepExecutionStatus::Done,
                                StepStatus::Failed => StepExecutionStatus::Failed,
                                StepStatus::Skipped => StepExecutionStatus::Skipped,
                            },
                            r.cycle,
                        ),
                        None => (StepExecutionStatus::Pending, req_cycle),
                    };
                    step_infos.push(FeatureStepInfo {
                        id: step.id.clone(),
                        kind: step.protocol_kind(),
                        label: step.label(&wf.agents),
                        status,
                        cycle,
                    });
                }
                (Some(wf.summary()), step_infos)
            }
            None => (None, Vec::new()),
        };

        let worktrees = self
            .shared
            .store
            .list_feature_worktrees(feature_id)
            .await?
            .into_iter()
            .map(|w| FeatureWorktreeInfo {
                repo_id: w.repo_id,
                path: w.path,
                branch: w.branch,
                state: match w.state {
                    WorktreeState::Active => WorktreeStateInfo::Active,
                    WorktreeState::Removed => WorktreeStateInfo::Removed,
                    WorktreeState::Kept => WorktreeStateInfo::Kept,
                },
            })
            .collect();

        // Aggregate deliveries per repo_id (latest commit_sha and pr_url).
        let raw_deliveries = self
            .shared
            .store
            .list_feature_deliveries(feature_id)
            .await?;
        let mut by_repo: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
        for d in raw_deliveries {
            let entry = by_repo.entry(d.repo_id).or_insert((None, None));
            if d.commit_sha.is_some() {
                entry.0 = d.commit_sha;
            }
            if d.pr_url.is_some() {
                entry.1 = d.pr_url;
            }
        }
        let deliveries = by_repo
            .into_iter()
            .map(|(repo_id, (commit_sha, pr_url))| FeatureDeliveryInfo {
                repo_id,
                commit_sha,
                pr_url,
            })
            .collect();

        // Compute clock durations from persisted intervals.
        let intervals = self.shared.store.list_time_intervals(feature_id).await?;
        let clock_intervals: Vec<ClockInterval> = intervals
            .iter()
            .filter_map(|i| {
                Some(ClockInterval {
                    id: i.id.clone(),
                    kind: i.kind,
                    started_at_ms: parse_rfc3339_ms(&i.started_at).ok()?,
                    ended_at_ms: i.ended_at.as_deref().and_then(|s| parse_rfc3339_ms(s).ok()),
                    last_heartbeat_at_ms: i
                        .last_heartbeat_at
                        .as_deref()
                        .and_then(|s| parse_rfc3339_ms(s).ok()),
                })
            })
            .collect();
        let durations = match compute_durations(&clock_intervals, now_epoch_ms()) {
            Ok(d) => FeatureDurationsInfo {
                execution_ms: i64::try_from(d.execution_ms).unwrap_or(i64::MAX),
                elapsed_ms: i64::try_from(d.elapsed_ms).unwrap_or(i64::MAX),
                total_ms: i64::try_from(d.total_ms).unwrap_or(i64::MAX),
            },
            Err(_) => FeatureDurationsInfo::default(),
        };

        let briefs = self.shared.store.list_feature_briefs(feature_id).await?;
        let brief_version = briefs.last().map(|b| b.version);
        let brief_approved_version = briefs
            .iter()
            .rev()
            .find(|b| b.approved_at.is_some())
            .map(|b| b.version);

        Ok(FeatureDetail {
            id: summary.id,
            workspace_id: summary.workspace_id,
            readable_id: summary.readable_id,
            title: summary.title,
            status: summary.status,
            current_step: summary.current_step,
            created_at: summary.created_at,
            updated_at: summary.updated_at,
            description: feature.description,
            attachments,
            workflow: workflow_summary,
            steps,
            worktrees,
            deliveries,
            durations,
            brief_version,
            brief_approved_version,
            delivery_revision: self
                .shared
                .store
                .current_delivery_revision(feature_id)
                .await?
                .map(|revision| revision.revision),
            tasks: crate::task_flow::feature_task_infos(&self.shared, feature_id).await?,
            waiting_for: self
                .shared
                .work_queue
                .waiting_for(feature_id)
                .map(|kind| match kind {
                    crate::work_queue::WorkKind::Agent => protocol::WorkSlotInfo::Agent,
                    crate::work_queue::WorkKind::Heavy => protocol::WorkSlotInfo::Heavy,
                }),
            limit_wait: self.shared.usage_limits.waiting(feature_id).and_then(
                |(provider, until_ms)| {
                    kern_core::format_rfc3339_ms(until_ms)
                        .ok()
                        .map(|reset_at| protocol::LimitWaitInfo { provider, reset_at })
                },
            ),
            fallback: self.shared.usage_limits.fallback(feature_id),
            size: crate::task_size::size_of(&self.shared, feature_id)
                .await?
                .map(|(_, size)| size),
            plan_queue: crate::backlog_run::plan_queue(&self.shared, feature_id)
                .await?
                .map(str::to_owned),
            blocked_dependencies: crate::backlog_run::blocked_dependencies(
                &self.shared,
                feature_id,
            )
            .await?
            .into_iter()
            .map(|dependency| protocol::PlanDependencyInfo {
                feature_id: dependency.feature_id,
                readable_id: dependency.readable_id,
                title: dependency.title,
            })
            .collect(),
        })
    }

    /// What the worktrees of the workspace take on disk.
    pub async fn worktrees(
        &self,
        workspace_id: &str,
    ) -> Result<protocol::WorktreesResult, EngineError> {
        crate::worktree_cleanup::list(&self.shared, workspace_id).await
    }

    /// Frees the worktrees of a task that is about to be deleted.
    pub async fn release_task_worktrees(&self, feature_id: &str) -> Result<u32, EngineError> {
        crate::worktree_cleanup::release(&self.shared, feature_id).await
    }

    /// Deletes what a session of the user left running: stops the orchestrator
    /// of its plan, cancels the tasks that were not finished (which ends their
    /// agents) and removes every worktree, with what was not committed.
    pub async fn discard_thread_work(&self, thread_id: &str) -> Result<(), EngineError> {
        self.shared.proposals.cancel(thread_id);
        for feature_id in self.shared.store.get_thread(thread_id).await?.feature_ids {
            let feature = self.shared.store.get_feature(&feature_id).await?;
            if !matches!(
                feature.status.as_str(),
                "completed" | "failed" | "cancelled"
            ) {
                self.cancel_feature(&feature_id, Some("sesión borrada".to_owned()))
                    .await?;
            }
            crate::worktree_cleanup::discard(&self.shared, &feature_id).await?;
        }
        Ok(())
    }

    /// Cleans the completed features of the workspace and lists what is left.
    pub async fn cleanup_worktrees(
        &self,
        workspace_id: &str,
    ) -> Result<protocol::WorktreesResult, EngineError> {
        let removed = crate::worktree_cleanup::sweep(&self.shared, workspace_id).await?;
        let mut result = self.worktrees(workspace_id).await?;
        result.removed = removed;
        Ok(result)
    }

    /// The limits of the work queue, with what fits this machine.
    pub async fn queue_limits(&self) -> Result<protocol::QueueLimitsResult, EngineError> {
        let customized = crate::queue_settings::load_saved(
            &self.shared.store,
            crate::work_queue::WorkLimits::detect(),
        )
        .await?
        .is_some();
        Ok(crate::queue_settings::result(
            self.shared.work_queue.limits(),
            crate::work_queue::WorkLimits::detect(),
            customized,
        ))
    }

    /// Changes the limits of the work queue, or goes back to the recommended ones.
    /// Running work is never interrupted; raising hands out slots at once.
    pub async fn set_queue_limits(
        &self,
        params: protocol::QueueLimitsSetParams,
    ) -> Result<protocol::QueueLimitsResult, EngineError> {
        let recommended = crate::work_queue::WorkLimits::detect();
        if params.reset == Some(true) {
            crate::queue_settings::clear(&self.shared.store).await?;
            self.shared.work_queue.set_limits(recommended);
            return self.queue_limits().await;
        }
        let limits = crate::queue_settings::requested(&params, self.shared.work_queue.limits())?;
        crate::queue_settings::save(&self.shared.store, limits).await?;
        self.shared.work_queue.set_limits(limits);
        self.queue_limits().await
    }

    /// Applies the limits the user saved, if any. `kernd` calls it at startup.
    pub async fn load_saved_queue_limits(&self) -> Result<(), EngineError> {
        if let Some(limits) = crate::queue_settings::load_saved(
            &self.shared.store,
            crate::work_queue::WorkLimits::detect(),
        )
        .await?
        {
            self.shared.work_queue.set_limits(limits);
        }
        Ok(())
    }

    /// Makes the turns that wait for a usage limit look at the clock again.
    pub fn recheck_usage_limits(&self) {
        self.shared.usage_limits.wake();
    }

    /// Sets or clears the provider and model of one task that has not finished.
    pub async fn set_task_model(
        &self,
        params: protocol::FeatureSetTaskModelParams,
    ) -> Result<protocol::FeatureSetTaskModelResult, EngineError> {
        crate::task_flow::set_task_model(&self.shared, params).await
    }

    /// The tasks of the latest plan with the model each one will use.
    pub async fn planned_tasks(
        &self,
        feature_id: &str,
    ) -> Result<protocol::FeaturePlannedTasksResult, EngineError> {
        self.shared.store.get_feature(feature_id).await?;
        Ok(protocol::FeaturePlannedTasksResult {
            tasks: crate::task_flow::planned_task_infos(&self.shared, feature_id).await?,
        })
    }

    pub async fn feature_summary(&self, feature_id: &str) -> Result<FeatureSummary, EngineError> {
        let feature = self.shared.store.get_feature(feature_id).await?;
        Ok(feature_to_summary(&feature))
    }

    /// The tasks of a thread, each in the column that matches what Kern recorded.
    pub async fn thread_board(
        &self,
        thread_id: &str,
    ) -> Result<protocol::BoardResult, EngineError> {
        crate::thread_board::thread_board(&self.shared, thread_id).await
    }

    /// What the Coordinator can tell the user about a thread now. Each notice
    /// has a key: whoever posts them skips the keys it already told.
    pub async fn thread_notices(
        &self,
        thread_id: &str,
    ) -> Result<Vec<protocol::CoordinatorNoticeItem>, EngineError> {
        crate::coordinator_notices::thread_notices(&self.shared, thread_id).await
    }

    pub async fn thread_backlog(
        &self,
        thread_id: &str,
    ) -> Result<protocol::ThreadBacklogResult, EngineError> {
        crate::thread_backlog::get(&self.shared, thread_id).await
    }

    pub async fn save_thread_backlog(
        &self,
        params: protocol::ThreadBacklogSaveParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::save(&self.shared, params).await
    }

    pub async fn classify_thread_plan(
        &self,
        params: protocol::ThreadPlanClassifyParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::classify(&self.shared, params).await
    }

    pub async fn advise_thread_plan(
        &self,
        params: protocol::ThreadPlanAdviseParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::advise(&self.shared, params).await
    }

    pub async fn set_thread_plan_rules(
        &self,
        params: protocol::ThreadPlanRulesParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::set_rules(&self.shared, params).await
    }

    pub async fn set_thread_plan_agent(
        &self,
        params: protocol::ThreadPlanAgentParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::set_agent(&self.shared, params).await
    }

    pub async fn assign_thread_plan_task(
        &self,
        params: protocol::ThreadPlanAssignParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::assign(&self.shared, params).await
    }

    /// Looks at GitHub for the pull requests of tasks delivered on their own:
    /// a merged one makes its task done.
    pub async fn check_pull_requests(&self) -> Result<usize, EngineError> {
        crate::pr_watch::check_pull_requests(&self.shared).await
    }

    pub async fn set_thread_plan_delivery(
        &self,
        params: protocol::ThreadPlanDeliveryParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::set_delivery(&self.shared, params).await
    }

    /// Changes who works on a plan that has not started.
    pub async fn set_thread_plan_seat(
        &self,
        params: protocol::ThreadPlanSeatParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::set_seat(&self.shared, params).await
    }

    /// Makes the plan again for another level, in the background.
    pub async fn set_thread_plan_level(
        &self,
        params: protocol::ThreadPlanLevelParams,
    ) -> Result<(), EngineError> {
        crate::thread_backlog::set_level(&self.shared, params).await
    }

    /// A new plan for the level the chat chose, in the background. A plan that
    /// already exists is changed from the conversation instead.
    pub async fn propose_plan(
        &self,
        thread_id: &str,
        level: Option<protocol::PlanLevel>,
    ) -> Result<(), EngineError> {
        crate::orchestrator::start_at(&self.shared, thread_id, level).await
    }

    /// Asks the orchestrator for a new version of the backlog, in the background.
    pub async fn propose_backlog(
        &self,
        thread_id: &str,
        message: Option<String>,
    ) -> Result<(), EngineError> {
        crate::orchestrator::start(&self.shared, thread_id, message).await
    }

    /// Asks for a backlog that replaces one task of the session that has not started.
    pub async fn propose_split(
        &self,
        thread_id: &str,
        feature_id: &str,
        message: Option<String>,
    ) -> Result<(), EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let thread = self.shared.store.get_thread(thread_id).await?;
        let feature = self.shared.store.get_feature(feature_id).await?;
        if !thread.feature_ids.iter().any(|id| id == feature_id) {
            return Err(EngineError::InvalidInput(
                "la task no es de esta sesión".to_owned(),
            ));
        }
        if feature.workflow_started_at.is_some()
            || matches!(
                feature.status.as_str(),
                "completed" | "failed" | "cancelled"
            )
        {
            return Err(EngineError::InvalidState(
                "solo se puede dividir una task que no empezó".to_owned(),
            ));
        }
        let mut scope = format!(
            "Split this task into the tasks of a backlog. It replaces the task.\n\n# {}\n{}\n",
            feature.title, feature.description
        );
        if let Some(brief) = self
            .shared
            .store
            .get_feature_brief(feature_id, None)
            .await?
        {
            scope.push_str(&format!("\n# Brief\n{}\n", brief.brief_json));
        }
        if let Some(message) = message {
            scope.push_str(&format!("\n# Request\n{message}\n"));
        }
        let version = self
            .shared
            .store
            .latest_thread_backlog(thread_id)
            .await?
            .map_or(0, |record| record.version);
        crate::orchestrator::start(&self.shared, thread_id, Some(scope)).await?;
        self.shared
            .store
            .request_task_split(feature_id, version)
            .await?;
        // The app shows the proposal where the task is.
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &feature,
            )));
        Ok(())
    }

    pub async fn thread_backlog_versions(
        &self,
        thread_id: &str,
    ) -> Result<protocol::ThreadBacklogVersionsResult, EngineError> {
        crate::thread_backlog::versions(&self.shared, thread_id).await
    }

    /// Creates the tasks of the confirmed stage and starts the ones that can run
    /// now; the scheduler starts the rest as their dependencies finish.
    pub async fn approve_thread_backlog(
        &self,
        thread_id: &str,
        version: u32,
        ignore_local_work: bool,
    ) -> Result<protocol::Backlog, EngineError> {
        if !ignore_local_work && self.confirms_tasks(thread_id, version).await? {
            let repos = crate::repo_readiness::local_work(&self.shared, thread_id).await?;
            if !repos.is_empty() {
                return Err(EngineError::FeatureNotReady(
                    crate::repo_readiness::local_work_reason(&repos),
                ));
            }
        }
        let backlog = crate::thread_backlog::approve(&self.shared, thread_id, version).await?;
        if backlog.version != version && backlog.approved_at.is_none() {
            // A step was confirmed: the orchestrator goes on with the next one.
            crate::orchestrator::start(&self.shared, thread_id, None).await?;
            self.shared
                .events
                .publish(FeatureNotification::ThreadPlanChanged);
            return Ok(backlog);
        }
        self.shared
            .events
            .publish(FeatureNotification::ThreadPlanChanged);
        // The tasks that this backlog replaces must not run as well.
        for feature_id in self.shared.store.get_thread(thread_id).await?.feature_ids {
            let split = self.shared.store.task_size(&feature_id).await?;
            let replaced = split
                .split_after_version
                .is_some_and(|before| before < i64::from(version));
            let feature = self.shared.store.get_feature(&feature_id).await?;
            if replaced && feature.workflow_started_at.is_none() && feature.status != "cancelled" {
                self.cancel_feature(&feature_id, Some("dividida en un backlog".to_owned()))
                    .await?;
            }
        }
        // Confirming is the go-ahead: the first tasks start now, not on the
        // scheduler's next tick, so the board never shows them idle.
        if let Err(err) = self.run_backlog(thread_id).await {
            tracing::warn!(
                error = %self.shared.redactor.redact(&err.to_string()),
                "could not start the tasks of a confirmed plan"
            );
        }
        Ok(backlog)
    }

    /// The repositories of the thread's plan whose checkout has work that the
    /// worktrees of its tasks would not get.
    pub async fn thread_local_work(
        &self,
        thread_id: &str,
    ) -> Result<Vec<protocol::RepoLocalWork>, EngineError> {
        crate::repo_readiness::local_work(&self.shared, thread_id).await
    }

    /// What the machine lacks for the tasks of the thread's plan to run.
    /// `refresh` probes the providers and `gh` again.
    pub async fn thread_environment(
        &self,
        thread_id: &str,
        refresh: bool,
    ) -> Result<Vec<protocol::EnvironmentIssue>, EngineError> {
        crate::env_preflight::check(&self.shared, thread_id, refresh).await
    }

    /// Whether confirming `version` creates tasks, rather than moving the plan
    /// to its next step.
    async fn confirms_tasks(&self, thread_id: &str, version: u32) -> Result<bool, EngineError> {
        let current = crate::thread_backlog::get(&self.shared, thread_id)
            .await?
            .backlog;
        Ok(current.is_some_and(|backlog| {
            backlog.version == version
                && backlog.approved_at.is_none()
                && backlog.phase == protocol::BacklogPhase::Tasks
                && backlog.items.iter().any(|item| item.feature_id.is_none())
        }))
    }

    /// Starts, in every session with a confirmed backlog, the tasks that can run
    /// now. The state is all in the database, so running it again repeats nothing.
    pub async fn run_backlogs(&self) -> Result<(), EngineError> {
        for thread_id in self.shared.store.threads_with_confirmed_backlog().await? {
            if let Err(err) = self.run_backlog(&thread_id).await {
                tracing::warn!(
                    error = %self.shared.redactor.redact(&err.to_string()),
                    "could not start the tasks of a session"
                );
            }
        }
        Ok(())
    }

    /// The user chose to start `feature_id` without the blocked tasks it
    /// waits for. Kern starts it on the next pass of the plan, if nothing
    /// else holds it.
    pub async fn skip_blocked_dependencies(
        &self,
        feature_id: &str,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let blocked = crate::backlog_run::blocked_dependencies(&self.shared, feature_id).await?;
        if blocked.is_empty() {
            return Err(EngineError::FeatureNotReady(
                "no espera a ninguna task bloqueada".to_owned(),
            ));
        }
        let keys: Vec<String> = blocked
            .iter()
            .map(|dependency| dependency.key.clone())
            .collect();
        self.shared
            .store
            .skip_plan_dependencies(feature_id, &keys)
            .await?;
        let thread = self.shared.store.thread_of_feature(feature_id).await?;
        self.run_backlog(&thread.id).await?;
        let detail = self.get_feature(feature_id).await?;
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &self.shared.store.get_feature(feature_id).await?,
            )));
        Ok(detail)
    }

    async fn run_backlog(&self, thread_id: &str) -> Result<(), EngineError> {
        let _gate = self
            .shared
            .lifecycle_gate(&format!("schedule:{thread_id}"))
            .await;
        let (tasks, items, decisions) =
            crate::backlog_run::scheduled_tasks(&self.shared, thread_id).await?;
        let limit = self.shared.work_queue.limits().agents;
        for key in kern_core::schedule(&tasks, limit, decisions).start {
            let Some(feature_id) = items
                .iter()
                .find(|item| item.key == key)
                .and_then(|item| item.feature_id.clone())
            else {
                continue;
            };
            // One task with a workflow that cannot start does not hold the rest.
            if let Err(err) = self.start_feature(&feature_id).await {
                tracing::warn!(
                    feature_id = %feature_id,
                    error = %self.shared.redactor.redact(&err.to_string()),
                    "could not start a task of a backlog"
                );
            }
        }
        Ok(())
    }

    /// Keeps the confirmed backlogs moving.
    pub fn start_scheduler(&self) {
        let engine = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(3));
            let mut ticks: u64 = 0;
            loop {
                tick.tick().await;
                ticks = ticks.wrapping_add(1);
                if let Err(err) = engine.run_backlogs().await {
                    tracing::warn!(
                        error = %engine.shared.redactor.redact(&err.to_string()),
                        "backlog scheduler"
                    );
                }
                // About once a minute: a provider installed or logged in since
                // may unblock the tasks no provider could start.
                if ticks.is_multiple_of(20) {
                    engine.heal_on_provider_change().await;
                }
            }
        });
    }

    pub async fn thread_delivery(
        &self,
        thread_id: &str,
    ) -> Result<protocol::StageDelivery, EngineError> {
        crate::stage_delivery::get(&self.shared, thread_id).await
    }

    pub async fn approve_thread_delivery(
        &self,
        params: protocol::ThreadDeliveryApproveParams,
    ) -> Result<protocol::StageDelivery, EngineError> {
        crate::stage_delivery::approve(&self.shared, params).await
    }

    pub async fn reject_thread_delivery(
        &self,
        params: protocol::ThreadDeliveryRejectParams,
    ) -> Result<protocol::StageDelivery, EngineError> {
        crate::stage_delivery::reject(&self.shared, params).await
    }

    pub async fn thread_waves(
        &self,
        thread_id: &str,
    ) -> Result<protocol::ThreadWavesResult, EngineError> {
        crate::thread_backlog::waves(&self.shared, thread_id).await
    }

    pub async fn list_features(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<FeatureSummary>, EngineError> {
        let features = self.shared.store.list_features(workspace_id).await?;
        Ok(features.iter().map(feature_to_summary).collect())
    }

    /// A brief version of a task, the latest one without `version`. Read-only:
    /// the brief comes from the plan the user confirmed.
    pub async fn get_brief(
        &self,
        feature_id: &str,
        version: Option<u32>,
    ) -> Result<BriefVersion, EngineError> {
        let rec = self
            .shared
            .store
            .get_feature_brief(feature_id, version)
            .await?
            .ok_or_else(|| EngineError::NotFound(format!("brief for feature {feature_id}")))?;
        let brief: Brief = serde_json::from_str(&rec.brief_json)?;
        Ok(BriefVersion {
            version: rec.version,
            brief,
            created_at: rec.created_at,
            approved_at: rec.approved_at,
        })
    }

    /// Wakes up a feature runner waiting on a Human Task resolution.
    pub fn notify_task_resolved(&self, feature_id: &str, task_id: &str) {
        self.ensure_runner_spawned(feature_id);
        self.send_cmd(
            feature_id,
            RunnerCommand::TaskResolved {
                task_id: task_id.to_owned(),
            },
        );
    }

    /// Resumes all non-terminal features (`running`, `waiting_for_user`, `interrupted`)
    /// from their persisted checkpoints after a daemon restart.
    pub async fn resume_all_on_startup(&self) -> Result<Vec<String>, EngineError> {
        self.stop_orphan_agents().await;
        let features = self.shared.store.list_non_terminal_features().await?;
        let mut resumed_ids = Vec::new();

        for feature in features {
            // Waiting for an answer that no longer exists holds the task
            // forever: it is blocked with a way out instead.
            if feature.status == "waiting_for_user"
                && self
                    .shared
                    .store
                    .count_pending_human_tasks(&feature.id)
                    .await?
                    == 0
            {
                crate::feature_summary::block_feature_with_keyed_technical_task(
                    &self.shared,
                    &feature.id,
                    feature.current_step.as_deref().unwrap_or("engine"),
                    "technical:stale_wait",
                    crate::feature_summary::STALE_WAIT_REASON,
                )
                .await?;
                continue;
            }
            if !matches!(
                feature.status.as_str(),
                "running" | "waiting_for_user" | "interrupted"
            ) {
                continue;
            }

            // Only resume features managed by the workflow engine (those with an
            // applied workflow or a brief), and those the Setter left without a
            // brief, so their runner blocks them. Standalone/legacy orphaned features
            // without any engine checkpoint stay `interrupted` from `recover_on_startup`.
            let has_workflow = self
                .shared
                .store
                .get_feature_workflow(&feature.id)
                .await?
                .is_some();
            let has_brief = self
                .shared
                .store
                .get_feature_brief(&feature.id, None)
                .await?
                .is_some();
            let left_by_setter =
                crate::workflow_model::is_setter_step(feature.current_step.as_deref());
            if !has_workflow && !has_brief && !left_by_setter {
                continue;
            }

            // Cancel orphaned `permission` Human Tasks whose live provider session died on restart.
            let orphan_perms = self
                .shared
                .store
                .list_pending_tasks_by_kind(&feature.id, HumanTaskKind::Permission)
                .await?;
            for task in orphan_perms {
                let _ = self
                    .shared
                    .store
                    .cancel_human_task(&task.id, Some(&self.shared.redactor))
                    .await;
            }

            // Re-read status and transition `interrupted` -> `running` / `waiting_for_user`.
            let refreshed = self.shared.store.get_feature(&feature.id).await?;
            if refreshed.status == "interrupted" {
                let receipt = self
                    .shared
                    .store
                    .apply_feature_command(
                        &feature.id,
                        FeatureCommand::Resume,
                        Some(&self.shared.redactor),
                    )
                    .await?;
                self.shared
                    .events
                    .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                        &receipt.feature,
                    )));
            }

            self.ensure_runner_spawned(&feature.id);
            resumed_ids.push(feature.id);
        }

        // A new kernd may have what the last one lacked (a fix, a PATH).
        self.retry_start_blocks("kernd volvió a arrancar").await;
        Ok(resumed_ids)
    }

    /// Resumes, by itself, each task blocked because no provider could start,
    /// while it has tries left. `why` is what may have fixed it.
    pub async fn retry_start_blocks(&self, why: &str) -> Vec<String> {
        let blocked = match crate::start_heal::start_blocked(&self.shared).await {
            Ok(blocked) => blocked,
            Err(err) => {
                tracing::warn!(
                    error = %self.shared.redactor.redact(&err.to_string()),
                    "could not list the tasks blocked at start"
                );
                return Vec::new();
            }
        };
        let mut resumed = Vec::new();
        for feature_id in blocked {
            if !self.shared.start_heal.take_retry(&feature_id) {
                continue;
            }
            let note = crate::feature_runner::emit_feature_event(
                &self.shared,
                &feature_id,
                protocol::FeatureEventKind::Escalation,
                serde_json::json!({
                    "stage": "start_retry",
                    "reason": format!("Kern la reanuda sola: {why}."),
                }),
            )
            .await;
            if let Err(err) = note {
                tracing::warn!(
                    error = %self.shared.redactor.redact(&err.to_string()),
                    "could not record a retry"
                );
            }
            match self.resume_feature(&feature_id).await {
                Ok(_) => resumed.push(feature_id),
                Err(err) => tracing::warn!(
                    error = %self.shared.redactor.redact(&err.to_string()),
                    "could not resume a task blocked at start"
                ),
            }
        }
        resumed
    }

    /// Retries the tasks blocked at start when what the providers say about
    /// themselves changed since the last look. Probes nothing while no task
    /// is blocked that way.
    pub async fn heal_on_provider_change(&self) {
        let blocked = crate::start_heal::start_blocked(&self.shared)
            .await
            .unwrap_or_default();
        if blocked.is_empty() {
            return;
        }
        let snapshot = self.shared.providers.list().await;
        let fingerprint = crate::start_heal::fingerprint(&snapshot.providers);
        if self.shared.start_heal.providers_changed(fingerprint) {
            self.retry_start_blocks("cambió algún provider instalado o con sesión")
                .await;
        }
    }

    /// Stops every feature without changing its state, so that the next `kernd`
    /// resumes it.
    pub async fn shutdown(&self) {
        let entries: Vec<FeatureTaskEntry> = {
            let mut guard = match self.tasks.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.drain().map(|(_, entry)| entry).collect()
        };
        for entry in &entries {
            entry.handle.abort();
        }
        for entry in entries {
            let _ = entry.handle.await;
        }
    }

    /// Two agents must never write one worktree: whatever the previous `kernd`
    /// left running is stopped before anything runs again.
    async fn stop_orphan_agents(&self) {
        let Some(ledger) = self.shared.process_ledger.clone() else {
            return;
        };
        match tokio::task::spawn_blocking(move || ledger.reap_orphans()).await {
            Ok(report) if !report.entries.is_empty() => {
                tracing::info!(?report, "checked process groups left by the previous kernd");
            }
            Ok(_) => {}
            Err(err) => tracing::warn!(error = %err, "could not stop orphaned process groups"),
        }
    }

    fn ensure_runner_spawned(&self, feature_id: &str) {
        let mut guard = match self.tasks.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(existing) = guard.get(feature_id)
            && !existing.handle.is_finished()
            && !existing.cmd_tx.is_closed()
        {
            return;
        }
        let (tx, rx) = mpsc::channel(64);
        let shared = self.shared.clone();
        let fid = feature_id.to_owned();
        let handle = tokio::spawn(async move {
            run_feature_loop(shared, fid, rx).await;
        });
        guard.insert(
            feature_id.to_owned(),
            FeatureTaskEntry { cmd_tx: tx, handle },
        );
    }

    fn send_cmd(&self, feature_id: &str, cmd: RunnerCommand) {
        let tx = {
            let guard = match self.tasks.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard.get(feature_id).map(|e| e.cmd_tx.clone())
        };
        if let Some(tx) = tx {
            let _ = tx.try_send(cmd);
        }
    }

    pub async fn feature_findings(
        &self,
        feature_id: &str,
    ) -> Result<protocol::FeatureFindingsResult, EngineError> {
        crate::review_flow::build_findings(&self.shared, feature_id).await
    }

    pub async fn feature_report(
        &self,
        feature_id: &str,
    ) -> Result<protocol::FeatureReport, EngineError> {
        crate::review_flow::build_report(&self.shared, feature_id).await
    }

    pub async fn reopen_feature(
        &self,
        feature_id: &str,
        revision: u32,
        reason: &str,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        crate::review_flow::reopen_feature(&self.shared, feature_id, revision, reason).await?;
        self.ensure_runner_spawned(feature_id);
        self.notify_task_resolved(feature_id, "");
        self.get_feature(feature_id).await
    }
}

pub(crate) fn now_epoch_ms() -> i64 {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    i64::try_from(nanos.div_euclid(1_000_000)).unwrap_or(0)
}
