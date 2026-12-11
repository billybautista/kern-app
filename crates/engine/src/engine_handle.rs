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
    FeatureCreateParams, FeatureDeliveryInfo, FeatureDetail, FeatureDurationsInfo,
    FeatureEventKind, FeatureStepInfo, FeatureSummary, FeatureWorktreeInfo, ScopeSizeInfo,
    StepExecutionStatus, WorktreeStateInfo,
};
use serde_json::json;
use store::{
    AttachmentKind, NewFeatureAttachment, StartWorkflow, StepStatus, Store, TaskTarget,
    UpsertFeatureStep, UpsertFeatureWorktree, WorktreeState,
};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio::task::JoinHandle;

use crate::builtin_templates::find_builtin_template;
use crate::error::EngineError;
use crate::events::{
    AgentTurnObserver, CrashPoint, DefaultKernStepRunner, EngineEvents, FeatureNotification,
    KernStepRunner, NoopAgentTurnObserver, NoopEngineEvents,
};
use crate::feature_runner::{RunnerCommand, emit_feature_event, run_feature_loop};
use crate::role_assignments::{
    overlay_role_settings, persist_workflow_assignments, snapshot_setter_assignment,
};
use crate::setter::{
    SETTER_STEP, approve_brief_version, core_status_to_protocol, feature_to_summary,
    task_record_to_protocol,
};
use crate::step_planner::{post_brief_start_index, required_cycle_for_step};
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
    pub kern_runner: Arc<dyn KernStepRunner>,
    pub redactor: Redactor,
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
    pub qa_runner: Arc<dyn crate::qa_session::QaRunner>,
    /// Agent and heavy slots. Defaults to what the RAM of the machine allows.
    pub work_limits: crate::work_queue::WorkLimits,
    /// Process groups the previous `kernd` left alive are stopped from it at startup.
    pub process_ledger: Option<agents::ProcessLedger>,
    /// Time without use after which the services of a feature close.
    pub test_session_idle: std::time::Duration,
    /// Time source for the usage-limit waits.
    pub clock: Arc<dyn kern_core::Clock>,
    /// Replaces the silence limits of every workspace. Only tests set it.
    pub idle_policy: Option<agents::IdlePolicy>,
}

impl EngineConfig {
    pub fn new(store: Store, providers: ProviderRegistry, git_config: GitConfig) -> Self {
        let redactor = Redactor::new();
        let qa_runner = crate::qa_session::PlaywrightQaRunner::new(store.clone(), redactor.clone());
        Self {
            store,
            providers,
            git_config,
            events: Arc::new(NoopEngineEvents),
            kern_runner: Arc::new(DefaultKernStepRunner),
            redactor,
            setter_provider: None,
            backlog_workflow: None,
            crash_hook: None,
            agent_turns: Arc::new(NoopAgentTurnObserver),
            data_dir: std::env::temp_dir().join("kern-engine-data"),
            browser_install_command: crate::setup_flow::BROWSER_INSTALL_COMMAND.to_owned(),
            rustup_program: "rustup".to_owned(),
            qa_runner,
            work_limits: crate::work_queue::WorkLimits::detect(),
            process_ledger: None,
            test_session_idle: crate::test_session::DEFAULT_IDLE_TIMEOUT,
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
    pub(crate) stage_verifications: crate::orchestrator::SessionJobs,
    pub(crate) git_config: GitConfig,
    pub(crate) events: Arc<dyn EngineEvents>,
    pub(crate) kern_runner: Arc<dyn KernStepRunner>,
    pub(crate) redactor: Redactor,
    pub(crate) setter_provider: Option<String>,
    pub(crate) backlog_workflow: Option<String>,
    pub(crate) crash_hook: Option<CrashHook>,
    pub(crate) agent_turns: Arc<dyn AgentTurnObserver>,
    lifecycle: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    pub(crate) data_dir: PathBuf,
    pub(crate) browser_install_command: String,
    pub(crate) rustup_program: String,
    pub(crate) qa_runner: Arc<dyn crate::qa_session::QaRunner>,
    pub(crate) work_queue: crate::work_queue::WorkQueue,
    /// Cores of the machine, for the process limits of the tools of an agent session.
    cores: usize,
    pub(crate) process_ledger: Option<agents::ProcessLedger>,
    pub(crate) test_sessions: crate::test_session::TestSessions,
    pub(crate) usage_limits: crate::usage_limits::UsageLimits,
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

    pub(crate) fn resolve_setter_provider(&self) -> Result<Arc<dyn AgentProvider>, EngineError> {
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
            "no agent provider registered for Setter".to_owned(),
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

fn test_env_path(data_dir: &std::path::Path, workspace_id: &str) -> Result<PathBuf, EngineError> {
    if workspace_id.is_empty()
        || workspace_id.contains('/')
        || workspace_id.contains('\\')
        || workspace_id.contains("..")
    {
        return Err(EngineError::InvalidInput(
            "el id del workspace no es un nombre de archivo válido".to_owned(),
        ));
    }
    Ok(data_dir.join(format!("{workspace_id}.test.env")))
}

fn read_test_env(path: &std::path::Path) -> BTreeMap<String, String> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    kern_core::parse_dotenv_values(&content)
        .into_iter()
        .collect()
}

fn write_test_env(
    path: &std::path::Path,
    values: &BTreeMap<String, String>,
) -> Result<(), EngineError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    }
    let tmp = path.with_extension("tmp");
    let mut body = String::new();
    for (name, value) in values {
        body.push_str(name);
        body.push('=');
        body.push_str(&value.replace(['\n', '\r'], ""));
        body.push('\n');
    }
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
        file.write_all(body.as_bytes())
            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    }
    std::fs::rename(&tmp, path).map_err(|err| EngineError::InvalidState(err.to_string()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    Ok(())
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

impl EngineHandle {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            shared: EngineShared {
                store: config.store,
                providers: config.providers,
                proposals: Default::default(),
                stage_verifications: Default::default(),
                git_config: config.git_config,
                events: config.events,
                kern_runner: config.kern_runner,
                redactor: config.redactor,
                setter_provider: config.setter_provider,
                backlog_workflow: config.backlog_workflow,
                crash_hook: config.crash_hook,
                agent_turns: config.agent_turns,
                lifecycle: Arc::new(Mutex::new(HashMap::new())),
                data_dir: config.data_dir,
                browser_install_command: config.browser_install_command,
                rustup_program: config.rustup_program,
                qa_runner: config.qa_runner,
                work_queue: crate::work_queue::WorkQueue::new(config.work_limits),
                cores: std::thread::available_parallelism().map_or(1, usize::from),
                test_sessions: crate::test_session::TestSessions::new(
                    config.test_session_idle,
                    config.process_ledger.clone(),
                ),
                process_ledger: config.process_ledger,
                usage_limits: crate::usage_limits::UsageLimits::default(),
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

    /// Creates a new feature in `running` status on step `setter`, persists attachments,
    /// and spawns its per-feature task to run the read-only Setter.
    pub async fn create_feature(
        &self,
        params: FeatureCreateParams,
    ) -> Result<FeatureDetail, EngineError> {
        let workspace_id = params.workspace_id.clone();
        self.create_feature_in(TaskTarget::Workspace(&workspace_id), params)
            .await
    }

    /// Same as [`Self::create_feature`], in the thread or project of `target`, which also
    /// decides the workspace.
    pub async fn create_feature_in(
        &self,
        target: TaskTarget<'_>,
        params: FeatureCreateParams,
    ) -> Result<FeatureDetail, EngineError> {
        let now_ms = now_epoch_ms();
        let (feature, _) = self
            .shared
            .store
            .create_running_feature_in(
                target,
                &params.title,
                &params.description,
                SETTER_STEP,
                now_ms,
            )
            .await?;

        if let Some(atts) = params.attachments {
            let new_atts: Vec<NewFeatureAttachment> = atts
                .into_iter()
                .map(|a| NewFeatureAttachment {
                    kind: match a.kind {
                        AttachmentKindInfo::Image => AttachmentKind::Image,
                        AttachmentKindInfo::Link => AttachmentKind::Link,
                        AttachmentKindInfo::File => AttachmentKind::File,
                    },
                    name: a.name,
                    location: a.location,
                })
                .collect();
            self.shared
                .store
                .add_feature_attachments(&feature.id, &new_atts)
                .await?;
        }

        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &feature,
            )));

        snapshot_setter_assignment(&self.shared, &feature).await?;
        self.ensure_runner_spawned(&feature.id);
        self.get_feature(&feature.id).await
    }

    /// Validates and persists a workflow (either raw YAML or built-in/repo `templateId`)
    /// onto `feature_id`.
    pub async fn apply_workflow(
        &self,
        params: FeatureApplyWorkflowParams,
    ) -> Result<FeatureDetail, EngineError> {
        let selected = [
            params.yaml.is_some(),
            params.template_id.is_some(),
            params.draft_revision.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count();
        if selected != 1 {
            return Err(EngineError::InvalidInput(
                "indicá exactamente uno de yaml, templateId o draftRevision".to_owned(),
            ));
        }
        if let Some(revision) = params.draft_revision {
            let feature = self.shared.store.get_feature(&params.feature_id).await?;
            if feature.workflow_started_at.is_some() {
                return Err(EngineError::InvalidState(
                    "la task ya empezó: su workflow no se puede cambiar".to_owned(),
                ));
            }
            crate::suggestion::apply_draft(&self.shared, &params.feature_id, revision).await?;
            return self.get_feature(&params.feature_id).await;
        }
        let (yaml, source) = match (params.yaml, params.template_id) {
            (Some(y), None) => (y, "custom".to_owned()),
            (None, Some(tid)) => {
                let tpl = find_builtin_template(&tid)
                    .ok_or_else(|| EngineError::NotFound(format!("workflow template '{tid}'")))?;
                (tpl.yaml, "builtin".to_owned())
            }
            _ => {
                return Err(EngineError::InvalidInput(
                    "indicá exactamente uno de yaml, templateId o draftRevision".to_owned(),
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
        if source == "builtin" {
            let settings = self
                .shared
                .store
                .list_workspace_role_settings(&feature.workspace_id)
                .await?;
            overlay_role_settings(&mut workflow, &settings);
            persist_workflow_assignments(&self.shared, &params.feature_id, &workflow).await?;
        }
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

    /// Ensures isolated worktrees for the feature's repositories, resolves the pending
    /// `workflow` approval task, marks Setter & Brief steps done, and starts execution.
    pub async fn start_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let feature = self.shared.store.get_feature(feature_id).await?;
        let brief_rec = self
            .shared
            .store
            .get_feature_brief(feature_id, None)
            .await?
            .ok_or_else(|| {
                EngineError::FeatureNotReady("el brief todavía no fue generado".to_owned())
            })?;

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
        let unapproved = brief_rec.approved_at.is_none();
        if unapproved {
            if size.is_none() {
                return Err(EngineError::FeatureNotReady(
                    "el brief debe estar aprobado antes de iniciar el workflow".to_owned(),
                ));
            }
            if !brief.questions.is_empty()
                || self
                    .shared
                    .store
                    .pending_brief_adjustment(feature_id)
                    .await?
                    .is_some()
            {
                return Err(EngineError::FeatureNotReady(
                    "respondé las preguntas y esperá el brief nuevo antes de iniciar".to_owned(),
                ));
            }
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

        // Determine target repositories from explicit workflow repos or Setter brief.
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

        // Mark setter + approval: brief steps as done only the first time start is accepted.
        // A normal task still has to approve its brief, with the plan.
        let start_idx = match post_brief_start_index(&workflow) {
            start if unapproved && !short => start.min(1),
            start => start,
        };
        let prelude: Vec<UpsertFeatureStep> = workflow
            .steps
            .iter()
            .take(start_idx)
            .enumerate()
            .map(|(idx, step)| UpsertFeatureStep {
                feature_id: feature_id.to_owned(),
                step_index: i64::try_from(idx).unwrap_or(0),
                step_id: step.id.clone(),
                cycle: 1,
                execution_key: String::new(),
                status: StepStatus::Done,
                output_json: None,
                findings_json: None,
            })
            .collect();
        let start = StartWorkflow {
            prelude_steps: prelude,
            snapshot: resolved.snapshot,
            approve_brief: (unapproved && short).then_some(brief_rec.version),
            answer_brief_task: unapproved,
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
        for resolved in receipt.brief_task.into_iter().chain(receipt.resolved_task) {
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
        // The runner may be in an agent turn, with the services waiting for the next test.
        self.shared.test_sessions.of(feature_id).close().await;
        self.shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
        self.get_feature(feature_id).await
    }

    pub async fn resume_feature(&self, feature_id: &str) -> Result<FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        let feature = self.shared.store.get_feature(feature_id).await?;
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
                        task: crate::setter::task_record_to_protocol(task),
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
                        task: crate::setter::task_record_to_protocol(task),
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

    pub async fn suggest_workflow(
        &self,
        feature_id: &str,
    ) -> Result<protocol::FeatureSuggestWorkflowResult, EngineError> {
        crate::suggestion::suggest_workflow(&self.shared, feature_id).await
    }

    pub async fn update_workflow_draft(
        &self,
        params: protocol::FeatureUpdateWorkflowDraftParams,
    ) -> Result<protocol::FeatureUpdateWorkflowDraftResult, EngineError> {
        crate::suggestion::update_workflow_draft(&self.shared, params).await
    }

    pub async fn install_browser(&self) -> Result<protocol::BrowserInstallResult, EngineError> {
        let path = self.shared.data_dir.join("browsers");
        let log = crate::setup_flow::install_browser(
            &self.shared.data_dir,
            &self.shared.browser_install_command,
        )
        .await
        .map_err(EngineError::InvalidState)?;
        let _ = log;
        Ok(protocol::BrowserInstallResult {
            status: "installed".to_owned(),
            path: path.display().to_string(),
        })
    }

    pub async fn set_test_users(
        &self,
        workspace_id: &str,
        variables: &[(String, String)],
    ) -> Result<Vec<String>, EngineError> {
        self.shared.store.get_workspace(workspace_id).await?;
        let path = test_env_path(&self.shared.data_dir, workspace_id)?;
        let mut merged = read_test_env(&path);
        for (name, value) in variables {
            if !valid_env_name(name) {
                return Err(EngineError::InvalidInput(format!(
                    "nombre de variable inválido: {name}"
                )));
            }
            merged.insert(name.clone(), value.clone());
        }
        write_test_env(&path, &merged)?;
        let names: Vec<String> = merged.keys().cloned().collect();
        self.shared
            .store
            .upsert_test_user_names(workspace_id, &names)
            .await?;
        Ok(self.shared.store.list_test_user_names(workspace_id).await?)
    }

    pub async fn list_test_user_names(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<String>, EngineError> {
        self.shared.store.get_workspace(workspace_id).await?;
        Ok(self.shared.store.list_test_user_names(workspace_id).await?)
    }

    pub async fn remove_test_user_names(
        &self,
        workspace_id: &str,
        names: &[String],
    ) -> Result<Vec<String>, EngineError> {
        self.shared.store.get_workspace(workspace_id).await?;
        let path = test_env_path(&self.shared.data_dir, workspace_id)?;
        let mut merged = read_test_env(&path);
        for name in names {
            merged.remove(name);
        }
        write_test_env(&path, &merged)?;
        self.shared
            .store
            .remove_test_user_names(workspace_id, names)
            .await?;
        Ok(self.shared.store.list_test_user_names(workspace_id).await?)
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
        self.shared.test_sessions.forget(feature_id).await;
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

        let wf_rec = self.shared.store.get_feature_workflow(feature_id).await?;
        let (workflow_summary, steps) = match wf_rec {
            Some(rec) => {
                let wf: Workflow = serde_json::from_str(&rec.model_json)?;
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

    pub async fn save_thread_plan_workflow(
        &self,
        params: protocol::ThreadPlanSaveWorkflowParams,
    ) -> Result<protocol::Backlog, EngineError> {
        crate::thread_backlog::save_workflow(&self.shared, params).await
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
    ) -> Result<protocol::Backlog, EngineError> {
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
            loop {
                tick.tick().await;
                if let Err(err) = engine.run_backlogs().await {
                    tracing::warn!(
                        error = %engine.shared.redactor.redact(&err.to_string()),
                        "backlog scheduler"
                    );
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

    pub async fn verify_thread_delivery(
        &self,
        thread_id: &str,
    ) -> Result<protocol::StageDelivery, EngineError> {
        crate::stage_delivery::start_verification(&self.shared, thread_id).await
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

    pub async fn list_brief_versions(
        &self,
        feature_id: &str,
    ) -> Result<Vec<BriefVersion>, EngineError> {
        let records = self.shared.store.list_feature_briefs(feature_id).await?;
        let mut out = Vec::with_capacity(records.len());
        for rec in records {
            let brief: Brief = serde_json::from_str(&rec.brief_json)?;
            out.push(BriefVersion {
                version: rec.version,
                brief,
                created_at: rec.created_at,
                approved_at: rec.approved_at,
            });
        }
        Ok(out)
    }

    /// Cancels any pending brief approval/question task, records the user message,
    /// and dispatches a follow-up Setter turn to generate brief version `n+1`.
    pub async fn brief_message(&self, feature_id: &str, text: String) -> Result<(), EngineError> {
        let feature = self.shared.store.get_feature(feature_id).await?;
        if matches!(
            feature.status.as_str(),
            "completed" | "failed" | "cancelled"
        ) {
            return Err(EngineError::InvalidState(format!(
                "feature {feature_id} is in terminal status '{}'",
                feature.status
            )));
        }

        let latest = self
            .shared
            .store
            .get_feature_brief(feature_id, None)
            .await?;
        if latest.as_ref().is_some_and(|b| b.approved_at.is_some()) {
            return Err(EngineError::InvalidState(
                "brief is already approved".to_owned(),
            ));
        }

        let receipt = match self
            .shared
            .store
            .accept_brief_adjustment(feature_id, &text, None, Some(&self.shared.redactor))
            .await
        {
            Ok(receipt) => receipt,
            Err(store::StoreError::InvalidState(msg)) => {
                return Err(EngineError::InvalidState(msg));
            }
            Err(other) => return Err(other.into()),
        };
        for cancelled in receipt.cancelled_tasks {
            self.shared
                .events
                .publish(FeatureNotification::TaskResolved {
                    task: task_record_to_protocol(cancelled.task),
                    feature_status: core_status_to_protocol(cancelled.feature_status),
                    remaining_pending_tasks: cancelled.remaining_pending_tasks,
                });
        }

        self.ensure_runner_spawned(feature_id);
        self.send_cmd(
            feature_id,
            RunnerCommand::BriefMessage {
                text: receipt.message.text,
            },
        );
        Ok(())
    }

    pub async fn brief_approve(
        &self,
        feature_id: &str,
        version: u32,
    ) -> Result<BriefVersion, EngineError> {
        approve_brief_version(&self.shared, feature_id, version).await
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
            if !matches!(
                feature.status.as_str(),
                "running" | "waiting_for_user" | "interrupted"
            ) {
                continue;
            }

            // Only resume features managed by the workflow engine (those with an
            // applied workflow, a brief, or actively in the initial `setter` step).
            // Standalone/legacy orphaned features without any engine checkpoint stay
            // `interrupted` from `recover_on_startup`.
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
            let in_setter = feature.current_step.as_deref() == Some(SETTER_STEP);
            if !has_workflow && !has_brief && !in_setter {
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

        Ok(resumed_ids)
    }

    /// Stops every feature without changing its state, so that the next `kernd`
    /// resumes it, and closes the services they left running.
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
        self.shared.test_sessions.close_all().await;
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

    pub async fn confirm_manual(
        &self,
        feature_id: &str,
        revision: u32,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let gate = self.shared.lifecycle_gate(feature_id).await;
        if crate::review_flow::confirm_manual(&self.shared, feature_id, revision).await? {
            self.notify_task_resolved(feature_id, "");
        }
        drop(gate);
        crate::worktree_cleanup::clean_completed(&self.shared, feature_id).await;
        self.get_feature(feature_id).await
    }

    pub async fn reject_criterion(
        &self,
        feature_id: &str,
        revision: u32,
        criterion_id: &str,
        reason: &str,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        crate::review_flow::reject_criterion(
            &self.shared,
            feature_id,
            revision,
            criterion_id,
            reason,
        )
        .await?;
        self.notify_task_resolved(feature_id, "");
        self.get_feature(feature_id).await
    }

    pub async fn request_change(
        &self,
        feature_id: &str,
        revision: u32,
        description: &str,
        repo_id: Option<&str>,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let _gate = self.shared.lifecycle_gate(feature_id).await;
        crate::review_flow::request_change(
            &self.shared,
            feature_id,
            revision,
            description,
            repo_id,
        )
        .await?;
        self.notify_task_resolved(feature_id, "");
        self.get_feature(feature_id).await
    }

    pub async fn complete_as_is(
        &self,
        feature_id: &str,
        revision: u32,
        reason: &str,
    ) -> Result<protocol::FeatureDetail, EngineError> {
        let gate = self.shared.lifecycle_gate(feature_id).await;
        crate::review_flow::complete_as_is(&self.shared, feature_id, revision, reason).await?;
        self.notify_task_resolved(feature_id, "");
        drop(gate);
        crate::worktree_cleanup::clean_completed(&self.shared, feature_id).await;
        self.get_feature(feature_id).await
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
