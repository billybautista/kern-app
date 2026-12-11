//! F-12e: the model of each task, retry and going up a size, usage limits and
//! the limits of the work queue.
//!
//! Nothing sleeps: the engine and the scripted providers wake one hub, the
//! tests look at the persisted state each time it rings, and the usage-limit
//! waits read a clock the tests move by hand.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, AuthState, BoxFuture, ErrorClass,
    ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus, RedactedEventSender,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::work_queue::WorkLimits;
use engine::{EngineConfig, EngineEvents, EngineHandle, FeatureNotification};
use git::GitConfig;
use kern_core::{Clock, EnvPolicy, FakeClock, format_rfc3339_ms};
use protocol::{
    FeatureApplyWorkflowParams, FeatureDetail, FeatureSetTaskModelParams, FeatureStatus,
    QueueLimitsSetParams, TaskStatusInfo, WorkSlotInfo,
};
use serde_json::{Value, json};
use store::{FeaturePlanRecord, NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio::sync::{Notify, Semaphore};

// --- repository and workflow fixtures ---

fn git_ok(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_temp_repo(dir: &Path, name: &str) -> PathBuf {
    let bare = dir.join(format!("{name}.git"));
    let repo = dir.join(name);
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Engine Test"]);
    git_ok(&repo, &["config", "user.email", "engine@kern.local"]);
    std::fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    repo
}

fn git_config(root: &Path) -> GitConfig {
    GitConfig::new(root.join("worktrees"))
        .with_gh_bin(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../git/tests/fixtures/fake-gh.sh"),
        )
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env(
            "FAKE_GH_STATE_DIR",
            root.join("gh-state").to_string_lossy().into_owned(),
        )
}

const WORKFLOW: &str = "\
name: Tasks
description: Feature por tasks.
repos: setter
agents:
  - id: developer
    name: developer
    provider: dev_p
    models:
      small:
        provider: cheap_p
        model: mini
      delicate:
        provider: top_p
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: developer
    agent: developer
";

/// The same workflow with a read-only Architect before the Developer.
fn workflow_with_architect() -> String {
    WORKFLOW
        .replace(
            "  - id: developer\n    name: developer",
            "  - id: architect\n    name: architect\n    provider: dev_p\n    permissions: read\n    responsibility: Plan\n    deliverable: plan\n  - id: developer\n    name: developer",
        )
        .replace(
            "  - id: developer\n    agent: developer",
            "  - id: architect\n    agent: architect\n  - id: developer\n    agent: developer",
        )
}

/// `t1` is small, `t2` normal and `t3` delicate.
fn sized_plan() -> Value {
    json!({"repos": [{
        "repo": "app",
        "tasks": [
            {"id": "t1", "title": "Primera", "size": "small", "criteria": ["AC-1"]},
            {"id": "t2", "title": "Segunda", "size": "normal", "dependsOn": ["t1"],
             "criteria": ["AC-2"]},
            {"id": "t3", "title": "Tercera", "size": "delicate", "dependsOn": ["t2"],
             "criteria": ["AC-3"]}
        ]
    }]})
}

/// One task of the given size.
fn single_task_plan(size: &str) -> Value {
    json!({"repos": [{
        "repo": "app",
        "tasks": [{"id": "t1", "title": "Única", "size": size, "criteria": ["AC-1"]}]
    }]})
}

fn brief() -> String {
    json!({
        "affectedRepos": [{"repo": "app", "reason": "Cambia app", "changes": ["Algo"]}],
        "summary": "Implementa el cambio pedido.",
        "useCases": [
            {"title": "Principal", "description": "Funciona", "edgeCase": false},
            {"title": "Vacío", "description": "Rechaza vacío", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Uno", "verification": "manual"},
            {"id": "AC-2", "statement": "Dos", "verification": "manual"},
            {"id": "AC-3", "statement": "Tres", "verification": "manual"}
        ],
        "questions": []
    })
    .to_string()
}

// --- the hub that wakes the tests ---

#[derive(Default)]
struct Hub(Notify, Mutex<Vec<FeatureNotification>>);

struct HubEvents(Arc<Hub>);

impl EngineEvents for HubEvents {
    fn publish(&self, notification: FeatureNotification) {
        self.0.1.lock().unwrap().push(notification);
        self.0.0.notify_waiters();
    }
}

/// Dropped with the last runner of its engine, so a test can wait for it.
impl Drop for HubEvents {
    fn drop(&mut self) {
        self.0.0.notify_waiters();
    }
}

/// Looks at `condition` every time the hub rings, until it holds.
async fn until<F, Fut>(hub: &Hub, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let wait = async {
        loop {
            let ring = hub.0.notified();
            tokio::pin!(ring);
            ring.as_mut().enable();
            if condition().await {
                return;
            }
            ring.await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("the condition never held");
}

// --- the scripted provider ---

#[derive(Clone)]
enum Behavior {
    Reply(String),
    /// The provider warns its quota is about to run out, then replies.
    ReplyWithWarning {
        text: String,
        reset_at: Option<String>,
    },
    /// Reply once the test lets one gated turn through.
    Gated(String),
    /// Stay open until the engine interrupts the turn.
    Hold,
    /// Fail with an ordinary error once the test lets one gated turn through.
    GatedFail(String),
    Fail {
        class: ErrorClass,
        message: String,
        reset_at: Option<String>,
    },
    /// Touch a file outside the worktree and then fail.
    FailAfterWriting(PathBuf),
}

struct TurnCall {
    role: String,
    prompt: String,
}

#[derive(Clone, Debug)]
struct SessionSeen {
    role: String,
    model: Option<String>,
    jobs: Option<String>,
    resumed: bool,
}

struct ScriptInner {
    id: String,
    hub: Arc<Hub>,
    behave: Box<dyn Fn(&TurnCall) -> Behavior + Send + Sync>,
    sessions: Mutex<Vec<SessionSeen>>,
    session_roles: Mutex<HashMap<String, String>>,
    turns: Mutex<Vec<(String, String, String)>>,
    in_flight: AtomicUsize,
    /// Turns that started while another one of this provider was still running.
    overlapped: AtomicUsize,
    gate: Semaphore,
    interrupted: Notify,
    /// Its CLI cannot start, as when the sandbox refuses what it needs.
    broken: AtomicBool,
    /// It says it is not installed, so Kern never picks it as a stand-in.
    missing: AtomicBool,
}

#[derive(Clone)]
struct ScriptProvider(Arc<ScriptInner>);

impl ScriptProvider {
    fn new(
        id: &str,
        hub: &Arc<Hub>,
        behave: impl Fn(&TurnCall) -> Behavior + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(ScriptInner {
            id: id.to_owned(),
            hub: Arc::clone(hub),
            behave: Box::new(behave),
            sessions: Mutex::new(Vec::new()),
            session_roles: Mutex::new(HashMap::new()),
            turns: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            overlapped: AtomicUsize::new(0),
            gate: Semaphore::new(0),
            interrupted: Notify::new(),
            broken: AtomicBool::new(false),
            missing: AtomicBool::new(false),
        }))
    }

    /// Takes it out of the stand-ins: a task can still run on it by name.
    fn not_installed(&self) {
        self.0.missing.store(true, Ordering::SeqCst);
    }

    fn break_start(&self) {
        self.0.broken.store(true, Ordering::SeqCst);
    }

    fn fix_start(&self) {
        self.0.broken.store(false, Ordering::SeqCst);
    }

    fn let_through(&self, turns: usize) {
        self.0.gate.add_permits(turns);
    }

    fn prompts(&self, role: &str) -> Vec<String> {
        self.0
            .turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(item, _, _)| item == role)
            .map(|(_, _, prompt)| prompt.clone())
            .collect()
    }

    /// The tasks it was asked to do, in order.
    fn tasks(&self) -> Vec<String> {
        self.prompts("developer")
            .iter()
            .map(|prompt| task_of(prompt))
            .collect()
    }

    fn turn_count(&self) -> usize {
        self.0.turns.lock().unwrap().len()
    }

    fn sessions(&self, role: &str) -> Vec<SessionSeen> {
        self.0
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item.role == role)
            .cloned()
            .collect()
    }

    fn remember(&self, request: &SessionRequest, id: &str, resumed: bool) {
        self.0
            .session_roles
            .lock()
            .unwrap()
            .insert(id.to_owned(), request.role.clone());
        self.0.sessions.lock().unwrap().push(SessionSeen {
            role: request.role.clone(),
            model: request.model.clone(),
            jobs: request.env_overrides.get("CARGO_BUILD_JOBS").cloned(),
            resumed,
        });
    }
}

fn completed(text: &str) -> AgentEvent {
    AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: text.to_owned(),
        structured_output: None,
    }
}

impl AgentProvider for ScriptProvider {
    fn id(&self) -> &str {
        &self.0.id
    }
    fn display_name(&self) -> &str {
        "Script"
    }
    fn models(&self) -> Vec<ProviderModel> {
        vec![ProviderModel {
            id: "script".to_owned(),
            name: "Script".to_owned(),
            is_default: true,
            efforts: Vec::new(),
        }]
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        let installed = !self.0.missing.load(Ordering::SeqCst);
        Box::pin(async move {
            Ok(ProviderStatus {
                installed,
                version: Some("1.0.0".to_owned()),
                authenticated: AuthState::Authenticated,
                binary_path: None,
                status_note: None,
            })
        })
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            live_session: true,
            resume: true,
            structured_output: true,
            steer: false,
            interrupt: true,
            interactive_permissions: true,
            token_usage: false,
            cost: false,
        }
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        if self.0.broken.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(AgentError::JsonRpc {
                    code: -32603,
                    message: "language server failed to start: bind: operation not permitted"
                        .to_owned(),
                    data: None,
                })
            });
        }
        let id = format!("{}-{}", self.0.id, self.0.sessions.lock().unwrap().len());
        self.remember(&request, &id, false);
        let provider = self.0.id.clone();
        Box::pin(async move { Ok(SessionHandle { id, provider }) })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        self.remember(&request, &session_id, true);
        let provider = self.0.id.clone();
        Box::pin(async move {
            Ok(SessionHandle {
                id: session_id,
                provider,
            })
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let inner = Arc::clone(&self.0);
        let role = inner
            .session_roles
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
            .unwrap_or_default();
        let session_id = session.id.clone();
        Box::pin(async move {
            let behavior = (inner.behave)(&TurnCall {
                role: role.clone(),
                prompt: input.prompt.clone(),
            });
            inner
                .turns
                .lock()
                .unwrap()
                .push((role, session_id, input.prompt));
            if inner.in_flight.fetch_add(1, Ordering::SeqCst) > 0 {
                inner.overlapped.fetch_add(1, Ordering::SeqCst);
            }
            inner.hub.0.notify_waiters();
            let (mut sender, stream) = RedactedEventSender::channel(kern_core::Redactor::new(), 16);
            tokio::spawn(async move {
                match behavior {
                    Behavior::Reply(text) => {
                        let _ = sender.send(completed(&text)).await;
                    }
                    Behavior::ReplyWithWarning { text, reset_at } => {
                        let _ = sender.send(AgentEvent::UsageWarning { reset_at }).await;
                        let _ = sender.send(completed(&text)).await;
                    }
                    Behavior::Gated(text) => {
                        if let Ok(permit) = inner.gate.acquire().await {
                            permit.forget();
                        }
                        let _ = sender.send(completed(&text)).await;
                    }
                    Behavior::Hold => inner.interrupted.notified().await,
                    Behavior::GatedFail(message) => {
                        if let Ok(permit) = inner.gate.acquire().await {
                            permit.forget();
                        }
                        let _ = sender
                            .send(AgentEvent::TurnFailed {
                                error_class: ErrorClass::Agent,
                                message,
                                reset_at: None,
                                exit_code: None,
                            })
                            .await;
                    }
                    Behavior::Fail {
                        class,
                        message,
                        reset_at,
                    } => {
                        let _ = sender
                            .send(AgentEvent::TurnFailed {
                                error_class: class,
                                message,
                                reset_at,
                                exit_code: None,
                            })
                            .await;
                    }
                    Behavior::FailAfterWriting(path) => {
                        let _ = std::fs::write(path, "stray");
                        let _ = sender
                            .send(AgentEvent::TurnFailed {
                                error_class: ErrorClass::Agent,
                                message: "escribió afuera".to_owned(),
                                reset_at: None,
                                exit_code: None,
                            })
                            .await;
                    }
                }
                sender.finish().await;
                inner.in_flight.fetch_sub(1, Ordering::SeqCst);
                inner.hub.0.notify_waiters();
            });
            Ok(stream)
        })
    }
    fn steer_turn(
        &self,
        _session: &SessionHandle,
        _message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt_turn(&self, _session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.0.interrupted.notify_one();
        Box::pin(async { Ok(()) })
    }
    fn respond_to_request(
        &self,
        _session: &SessionHandle,
        _response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self, _session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
}

// --- the environment ---

type Script = Box<dyn Fn(&TurnCall) -> Behavior + Send + Sync>;

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
    engine: EngineHandle,
    engine_events: Weak<HubEvents>,
    workspace_id: String,
    hub: Arc<Hub>,
    clock: Arc<FakeClock>,
    dev: ScriptProvider,
    cheap: ScriptProvider,
    top: ScriptProvider,
    providers: ProviderRegistry,
}

struct Scripts {
    dev: Script,
    cheap: Script,
    top: Script,
}

impl Scripts {
    fn all(behave: fn(&TurnCall) -> Behavior) -> Self {
        Self {
            dev: Box::new(behave),
            cheap: Box::new(behave),
            top: Box::new(behave),
        }
    }
}

const START_MS: i64 = 1_800_000_000_000;

fn engine_config(env_root: &Path, store: &Store, providers: ProviderRegistry) -> EngineConfig {
    let mut cfg = EngineConfig::new(store.clone(), providers, git_config(env_root));
    cfg.data_dir = env_root.join("kern-data");
    cfg
}

fn new_clock() -> Arc<FakeClock> {
    Arc::new(FakeClock::new(START_MS))
}

async fn environment(limits: WorkLimits, scripts: Scripts) -> Env {
    environment_at(limits, new_clock(), scripts).await
}

async fn environment_at(limits: WorkLimits, clock: Arc<FakeClock>, scripts: Scripts) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let repo = init_temp_repo(&root, "app");
    let store = Store::open(&root.join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F12e".to_owned(),
            root_path: Some(root.to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let hub = Arc::new(Hub::default());
    let dev = ScriptProvider::new("dev_p", &hub, scripts.dev);
    let cheap = ScriptProvider::new("cheap_p", &hub, scripts.cheap);
    let top = ScriptProvider::new("top_p", &hub, scripts.top);
    let providers = ProviderRegistry::new(vec![
        Arc::new(dev.clone()),
        Arc::new(cheap.clone()),
        Arc::new(top.clone()),
    ]);
    let mut cfg = engine_config(&root, &store, providers.clone());
    cfg.work_limits = limits;
    let events = Arc::new(HubEvents(Arc::clone(&hub)));
    let engine_events = Arc::downgrade(&events);
    cfg.events = events;
    cfg.clock = clock.clone();
    Env {
        engine: EngineHandle::new(cfg),
        engine_events,
        _dir: dir,
        root,
        store,
        workspace_id: ws.workspace.id,
        hub,
        clock,
        dev,
        cheap,
        top,
        providers,
    }
}

/// A new kernd on the same database.
fn restart(env: &Env) -> EngineHandle {
    let mut cfg = engine_config(&env.root, &env.store, env.providers.clone());
    cfg.work_limits = WorkLimits::new(2, 1);
    cfg.events = Arc::new(HubEvents(Arc::clone(&env.hub)));
    cfg.clock = env.clock.clone();
    EngineHandle::new(cfg)
}

/// A feature approved up to the developer step, with its plan saved.
async fn approved_feature(env: &Env, title: &str, plan: &Value) -> String {
    approved_feature_with(env, title, plan, WORKFLOW).await
}

async fn approved_feature_with(env: &Env, title: &str, plan: &Value, workflow: &str) -> String {
    let id = approved_feature_without_plan(env, title, workflow).await;
    save_plan(env, &id, plan).await;
    id
}

async fn approved_feature_without_plan(env: &Env, title: &str, workflow: &str) -> String {
    let feature = env
        .engine
        .create_task_for_tests(&env.workspace_id, title, "Feature de prueba.", &brief())
        .await
        .unwrap();
    env.engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(workflow.to_owned()),
            template_id: None,
        })
        .await
        .unwrap();
    feature.id
}

async fn save_plan(env: &Env, feature_id: &str, plan: &Value) {
    env.store
        .save_feature_plan(&FeaturePlanRecord {
            feature_id: feature_id.to_owned(),
            step_id: "architect".to_owned(),
            cycle: 1,
            plan_json: plan.to_string(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        })
        .await
        .unwrap();
}

async fn detail(env: &Env, feature_id: &str) -> FeatureDetail {
    env.engine.get_feature(feature_id).await.unwrap()
}

async fn until_status(env: &Env, feature_id: &str, status: FeatureStatus) {
    until_status_of(&env.engine, &env.hub, feature_id, status).await;
}

async fn until_status_of(engine: &EngineHandle, hub: &Hub, id: &str, status: FeatureStatus) {
    until(hub, || async {
        engine.get_feature(id).await.unwrap().status == status
    })
    .await;
}

async fn until_limit_wait(env: &Env, feature_id: &str) -> protocol::LimitWaitInfo {
    until(&env.hub, || async {
        detail(env, feature_id).await.limit_wait.is_some()
    })
    .await;
    detail(env, feature_id).await.limit_wait.unwrap()
}

async fn until_task(env: &Env, feature_id: &str, task: &str, status: TaskStatusInfo) {
    until(&env.hub, || async {
        detail(env, feature_id)
            .await
            .tasks
            .iter()
            .any(|item| item.id == task && item.status == status)
    })
    .await;
}

async fn task_info(env: &Env, feature_id: &str, task: &str) -> protocol::FeatureTaskInfo {
    detail(env, feature_id)
        .await
        .tasks
        .into_iter()
        .find(|item| item.id == task)
        .unwrap()
}

async fn repo_id(env: &Env) -> String {
    env.store
        .get_workspace(&env.workspace_id)
        .await
        .unwrap()
        .repositories[0]
        .id
        .clone()
}

async fn choose(
    env: &Env,
    feature_id: &str,
    task: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<protocol::FeatureSetTaskModelResult, engine::EngineError> {
    env.engine
        .set_task_model(FeatureSetTaskModelParams {
            feature_id: feature_id.to_owned(),
            repo_id: repo_id(env).await,
            task_id: task.to_owned(),
            provider: provider.map(str::to_owned),
            model: model.map(str::to_owned),
        })
        .await
}

fn task_of(prompt: &str) -> String {
    prompt
        .split("# Tu task: `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or("")
        .to_owned()
}

fn reply(call: &TurnCall) -> Behavior {
    match task_of(&call.prompt).as_str() {
        "" => Behavior::Reply("hecho".to_owned()),
        task => Behavior::Reply(format!("Resumen de {task}")),
    }
}

fn fail_with(class: ErrorClass, message: &str) -> Behavior {
    Behavior::Fail {
        class,
        message: message.to_owned(),
        reset_at: None,
    }
}

/// The provider reached its usage limit and says when it ends.
fn limit_in(clock: &FakeClock, seconds: i64) -> Behavior {
    Behavior::Fail {
        class: ErrorClass::RateLimit,
        message: "usage limit".to_owned(),
        reset_at: Some(format_rfc3339_ms(clock.now_ms() + seconds * 1_000).unwrap()),
    }
}

/// The provider reached its usage limit and gives no time.
fn limit_without_time() -> Behavior {
    fail_with(ErrorClass::RateLimit, "too many requests")
}

/// Moves the clock and makes the waiting turns look at it.
fn advance(env: &Env, seconds: i64) {
    env.clock.advance_secs(seconds);
    env.engine.recheck_usage_limits();
}

async fn escalations(env: &Env, feature_id: &str) -> Vec<Value> {
    env.store
        .list_feature_events(feature_id)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "escalation")
        .map(|event| serde_json::from_str::<Value>(&event.payload_json).unwrap())
        .filter(|payload| payload["stage"] == "task_model")
        .collect()
}

// --- AC-1 ---

fn known_providers() -> engine::WorkflowValidationContext {
    engine::WorkflowValidationContext {
        known_providers: Some(["dev_p", "cheap_p", "top_p"].map(str::to_owned).into()),
        ..Default::default()
    }
}

fn line_of(yaml: &str, needle: &str) -> u32 {
    let index = yaml.lines().position(|line| line.contains(needle)).unwrap();
    u32::try_from(index + 1).unwrap()
}

#[test]
fn ac_1_models_parse_and_the_wrong_ones_fail_with_their_line_and_field() {
    let workflow = engine::parse_and_validate_workflow(WORKFLOW, Some(&known_providers())).unwrap();
    let models = workflow.agents[0].models.as_ref().unwrap();
    let small = models.small.as_ref().unwrap();
    assert_eq!(
        (small.provider.as_str(), small.model.as_deref()),
        ("cheap_p", Some("mini"))
    );
    assert!(models.normal.is_none(), "a size left out uses the agent");
    assert_eq!(models.delicate.as_ref().unwrap().provider, "top_p");

    let unknown = WORKFLOW.replace("provider: cheap_p", "provider: nada");
    let issues =
        engine::parse_and_validate_workflow(&unknown, Some(&known_providers())).unwrap_err();
    let issue = issues
        .iter()
        .find(|issue| issue.code == "unknown_provider")
        .unwrap();
    assert_eq!(issue.field, "agents[0].models.small.provider");
    assert_eq!(issue.line, line_of(&unknown, "provider: nada"));
    assert!(issue.message.contains("nada"));

    let size = WORKFLOW.replace("      small:", "      tiny:");
    let issues = engine::parse_and_validate_workflow(&size, None).unwrap_err();
    let issue = issues
        .iter()
        .find(|issue| issue.code == "unknown_size")
        .unwrap();
    assert_eq!(issue.field, "agents[0].models.tiny");
    assert_eq!(issue.line, line_of(&size, "tiny:"));

    let read_only = workflow_with_architect().replace(
        "    provider: dev_p\n    permissions: read\n",
        "    provider: dev_p\n    models:\n      small:\n        provider: cheap_p\n    permissions: read\n",
    );
    let issues = engine::parse_and_validate_workflow(&read_only, None).unwrap_err();
    let issue = issues
        .iter()
        .find(|issue| issue.code == "models_on_read_only")
        .unwrap();
    assert_eq!(issue.field, "agents[0].models");
    assert_eq!(issue.line, line_of(&read_only, "small:"));

    let no_provider = WORKFLOW.replace("        provider: cheap_p\n", "");
    let issues = engine::parse_and_validate_workflow(&no_provider, None).unwrap_err();
    assert!(
        issues
            .iter()
            .any(|issue| issue.field == "agents[0].models.small.provider"
                && issue.code == "missing_field")
    );
}

#[tokio::test]
async fn ac_1_each_task_uses_the_model_of_its_size_or_the_one_of_the_agent() {
    let env = environment(WorkLimits::new(2, 1), Scripts::all(reply)).await;
    let id = approved_feature(&env, "Tamaños", &sized_plan()).await;

    // The task rows do not exist before the Developer starts: the plan shows what each uses.
    let planned = env.engine.planned_tasks(&id).await.unwrap().tasks;
    let used: Vec<_> = planned
        .iter()
        .map(|task| {
            (
                task.id.as_str(),
                task.provider.as_str(),
                task.model.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        used,
        [
            ("t1", "cheap_p", Some("mini")),
            ("t2", "dev_p", None),
            ("t3", "top_p", None)
        ]
    );
    assert!(planned.iter().all(|task| !task.model_chosen
        && task.attempts == 0
        && task.status == TaskStatusInfo::Pending
        && task.step_id == "developer"));
    assert!(detail(&env, &id).await.tasks.is_empty());

    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    assert_eq!(env.cheap.tasks(), ["t1"]);
    assert_eq!(env.dev.tasks(), ["t2"]);
    assert_eq!(env.top.tasks(), ["t3"]);
    assert_eq!(
        env.cheap.sessions("developer")[0].model.as_deref(),
        Some("mini")
    );
    assert_eq!(env.dev.sessions("developer")[0].model, None);
    let shown: Vec<_> = detail(&env, &id)
        .await
        .tasks
        .iter()
        .map(|task| task.provider.clone())
        .collect();
    assert_eq!(shown, ["cheap_p", "dev_p", "top_p"]);
}

// --- AC-2 ---

#[tokio::test]
async fn ac_2_changing_the_model_of_a_pending_task_applies_when_it_starts_and_a_finished_one_cannot_change()
 {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(|call| {
            if task_of(&call.prompt) == "t1" {
                Behavior::Gated("Resumen de t1".to_owned())
            } else {
                reply(call)
            }
        }),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Elección", &sized_plan()).await;

    let unknown = choose(&env, &id, "t1", Some("nada"), None)
        .await
        .unwrap_err();
    assert!(
        matches!(unknown, engine::EngineError::InvalidInput(ref text) if text.contains("nada"))
    );
    let alone = choose(&env, &id, "t1", None, Some("solo-modelo")).await;
    assert!(matches!(alone, Err(engine::EngineError::InvalidInput(_))));
    let missing = choose(&env, &id, "zzz", Some("top_p"), None).await;
    assert!(matches!(missing, Err(engine::EngineError::NotFound(_))));

    // Before the plan is approved there are no task rows: the choice waits for them.
    let set = choose(&env, &id, "t3", Some("cheap_p"), Some("x"))
        .await
        .unwrap();
    assert!(!set.applies_to_next_attempt);
    assert!(set.message.contains("cuando empiece"), "{}", set.message);
    assert!(set.task.model_chosen && set.task.provider == "cheap_p");
    choose(&env, &id, "t2", Some("top_p"), None).await.unwrap();
    let cleared = choose(&env, &id, "t2", None, None).await.unwrap();
    assert!(!cleared.task.model_chosen && cleared.task.provider == "dev_p");

    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { env.cheap.turn_count() == 1 }).await;
    let running = choose(&env, &id, "t1", Some("top_p"), None).await.unwrap();
    assert!(running.applies_to_next_attempt);
    assert!(
        running.message.contains("próximo intento"),
        "{}",
        running.message
    );

    env.cheap.let_through(1);
    until_task(&env, &id, "t1", TaskStatusInfo::Done).await;
    let finished = choose(&env, &id, "t1", Some("dev_p"), None)
        .await
        .unwrap_err();
    assert!(
        matches!(finished, engine::EngineError::Store(_))
            && finished.to_string().contains("ya terminó"),
        "{finished}"
    );
    let cleared_done = choose(&env, &id, "t1", None, None).await;
    assert!(cleared_done.is_err(), "a finished task keeps its model");

    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(
        env.cheap.tasks(),
        ["t1", "t3"],
        "the running attempt kept its model"
    );
    let models: Vec<_> = env
        .cheap
        .sessions("developer")
        .iter()
        .map(|session| session.model.clone())
        .collect();
    assert_eq!(models, [Some("mini".to_owned()), Some("x".to_owned())]);
    assert_eq!(
        env.dev.tasks(),
        ["t2"],
        "the cleared choice went back to the size"
    );
    assert!(env.top.tasks().is_empty());
}

#[tokio::test]
async fn ac_2_a_choice_made_while_a_task_runs_applies_to_its_next_attempt() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(|call| {
            if task_of(&call.prompt) == "t1" {
                Behavior::GatedFail("se rompió".to_owned())
            } else {
                reply(call)
            }
        }),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Intento", &sized_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { env.cheap.turn_count() == 1 }).await;

    let result = choose(&env, &id, "t1", Some("top_p"), Some("fuerte"))
        .await
        .unwrap();
    assert!(result.applies_to_next_attempt);
    env.cheap.let_through(1);
    until_status(&env, &id, FeatureStatus::Completed).await;

    assert_eq!(env.cheap.tasks(), ["t1"]);
    assert_eq!(
        env.top.tasks(),
        ["t1", "t3"],
        "the second attempt used the choice"
    );
    assert_eq!(
        env.top.sessions("developer")[0].model.as_deref(),
        Some("fuerte")
    );
    let info = task_info(&env, &id, "t1").await;
    assert!(info.model_chosen && info.attempts == 1);
    assert!(
        escalations(&env, &id).await.is_empty(),
        "a chosen model is not left"
    );
}

#[tokio::test]
async fn ac_2_a_choice_survives_a_restart_and_a_plan_resync() {
    let held = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&held);
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(move |call| {
            if task_of(&call.prompt) == "t1" && counter.fetch_add(1, Ordering::SeqCst) == 0 {
                Behavior::Hold
            } else {
                reply(call)
            }
        }),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Reinicio", &sized_plan()).await;
    choose(&env, &id, "t2", Some("top_p"), Some("guardado"))
        .await
        .unwrap();
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { env.cheap.turn_count() == 1 }).await;
    env.engine.pause_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Paused).await;

    let restarted = restart(&env);
    // One kernd at a time, as `kernd.lock` guarantees: the pause is saved before
    // the old runner stops, and it would go on if it saw the feature resumed.
    drop(env.engine);
    until(&env.hub, || async { env.engine_events.strong_count() == 0 }).await;
    let planned = restarted.planned_tasks(&id).await.unwrap().tasks;
    let t2 = planned.iter().find(|task| task.id == "t2").unwrap();
    assert!(t2.model_chosen && t2.provider == "top_p" && t2.model.as_deref() == Some("guardado"));

    // Resuming reads the same plan again: the rows stay and so does the choice.
    restarted.resume_feature(&id).await.unwrap();
    until_status_of(&restarted, &env.hub, &id, FeatureStatus::Completed).await;
    assert_eq!(env.top.tasks(), ["t2", "t3"]);
    assert_eq!(
        env.top.sessions("developer")[0].model.as_deref(),
        Some("guardado")
    );
    assert_eq!(
        env.cheap.tasks(),
        ["t1", "t1"],
        "only the interrupted task ran again"
    );
    assert!(
        restarted
            .get_feature(&id)
            .await
            .unwrap()
            .tasks
            .iter()
            .any(|task| task.id == "t2" && task.model_chosen)
    );
}

// --- AC-3 ---

#[tokio::test]
async fn ac_3_a_failed_task_runs_again_with_the_same_model_and_finished_tasks_are_not_repeated() {
    let failures = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&failures);
    let scripts = Scripts {
        dev: Box::new(move |call| {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                fail_with(ErrorClass::Agent, "el test falló feo")
            } else {
                reply(call)
            }
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Reintento", &sized_plan()).await;
    let command = |request_id: &str, status: &str| store::DelegatedCommandRecord {
        id: format!("row-{request_id}"),
        feature_id: id.clone(),
        request_id: request_id.to_owned(),
        repo_id: String::new(),
        step_id: "developer".to_owned(),
        cycle: 1,
        purpose: "test".to_owned(),
        command: "pnpm test".to_owned(),
        variable_names_json: "[]".to_owned(),
        criteria_json: "[]".to_owned(),
        status: status.to_owned(),
        decision: None,
        exit_code: Some(1),
        output_text: Some("old".to_owned()),
        logical_key: None,
        created_at: "2026-01-01T00:00:00Z".to_owned(),
        finished_at: None,
    };
    let repo = repo_id(&env).await;
    for (request_id, status) in [("task-t2/c1", "executed"), ("task-t2/c2", "running")] {
        let mut record = command(request_id, status);
        record.repo_id.clone_from(&repo);
        env.store.upsert_delegated_command(&record).await.unwrap();
    }
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    let stored = |request_id: &'static str| env.store.get_delegated_command(&id, request_id);
    assert!(
        stored("task-t2/c1").await.unwrap().is_none(),
        "a new attempt never gets the output of an earlier one"
    );
    assert!(
        stored("task-t2/c2").await.unwrap().is_some(),
        "a command that never reported back is still uncertain"
    );

    assert_eq!(
        env.cheap.tasks(),
        ["t1"],
        "the finished task is not repeated"
    );
    assert_eq!(env.dev.tasks(), ["t2", "t2"], "same model, second attempt");
    assert_eq!(env.top.tasks(), ["t3"]);
    let prompts = env.dev.prompts("developer");
    assert!(!prompts[0].contains("Intento anterior fallido"));
    assert!(
        prompts[1].contains("Intento anterior fallido") && prompts[1].contains("el test falló feo")
    );
    assert!(prompts[1].contains("git status") && prompts[1].contains("git diff"));
    let sessions = env.dev.sessions("developer");
    assert_eq!(sessions.len(), 2);
    assert!(
        sessions.iter().all(|session| !session.resumed),
        "a new session each attempt"
    );
    let info = task_info(&env, &id, "t2").await;
    assert_eq!((info.attempts, info.escalated), (1, false));
    assert!(escalations(&env, &id).await.is_empty());
}

fn small_task_scripts(cheap: Script, dev: Script) -> Scripts {
    Scripts {
        dev,
        cheap,
        top: Box::new(reply),
    }
}

#[tokio::test]
async fn ac_3_two_failures_go_up_one_size_once_and_leave_the_event_with_its_reason() {
    let scripts = small_task_scripts(
        Box::new(|_| fail_with(ErrorClass::Agent, "no pude")),
        Box::new(reply),
    );
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Subir", &sized_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    assert_eq!(
        env.cheap.tasks(),
        ["t1", "t1"],
        "two failures with the same model"
    );
    assert_eq!(
        env.dev.tasks(),
        ["t1", "t2"],
        "then once with the size above"
    );
    let third = &env.dev.prompts("developer")[0];
    assert!(
        third.contains("no pude"),
        "the new attempt knows the failure"
    );

    let events = escalations(&env, &id).await;
    assert_eq!(events.len(), 1, "it goes up once");
    assert_eq!(events[0]["taskId"], "t1");
    assert_eq!(events[0]["from"], "cheap_p/mini");
    assert_eq!(events[0]["to"], "dev_p");
    let reason = events[0]["reason"].as_str().unwrap();
    assert!(
        reason.contains("t1") && reason.contains("2 veces"),
        "{reason}"
    );
    let info = task_info(&env, &id, "t1").await;
    assert_eq!((info.attempts, info.escalated), (2, true));
}

#[tokio::test]
async fn ac_3_if_the_size_above_fails_too_the_step_fails_as_before() {
    let scripts = small_task_scripts(
        Box::new(|_| fail_with(ErrorClass::Agent, "no pude")),
        Box::new(|_| fail_with(ErrorClass::Agent, "tampoco")),
    );
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Falla", &sized_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_task(&env, &id, "t1", TaskStatusInfo::Failed).await;

    assert_eq!((env.cheap.turn_count(), env.dev.turn_count()), (2, 1));
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 3);
    assert_eq!(escalations(&env, &id).await.len(), 1);
    assert!(
        env.top.tasks().is_empty(),
        "nothing runs after the failed step"
    );
}

/// One task that always fails with `class`, with the given plan and an optional choice.
async fn failing_task(class: ErrorClass, plan: &Value, chosen: Option<&str>) -> (Env, String) {
    let scripts = Scripts {
        dev: Box::new(move |_| fail_with(class, "falló")),
        cheap: Box::new(move |_| fail_with(class, "falló")),
        top: Box::new(move |_| fail_with(class, "falló")),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Falla", plan).await;
    if let Some(provider) = chosen {
        choose(&env, &id, "t1", Some(provider), None).await.unwrap();
    }
    env.engine.start_feature(&id).await.unwrap();
    until_task(&env, &id, "t1", TaskStatusInfo::Failed).await;
    (env, id)
}

fn total_turns(env: &Env) -> usize {
    env.dev.turn_count() + env.cheap.turn_count() + env.top.turn_count()
}

#[tokio::test]
async fn ac_3_a_chosen_model_and_the_biggest_size_are_not_left_after_two_failures() {
    let (env, id) = failing_task(
        ErrorClass::Agent,
        &single_task_plan("small"),
        Some("cheap_p"),
    )
    .await;
    assert_eq!(total_turns(&env), 2, "retried once, never moved up");
    assert!(escalations(&env, &id).await.is_empty());
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 2);

    let (env, id) = failing_task(ErrorClass::Agent, &single_task_plan("delicate"), None).await;
    assert_eq!(env.top.turn_count(), 2);
    assert_eq!(total_turns(&env), 2, "nothing above delicate");
    assert!(escalations(&env, &id).await.is_empty());
}

#[tokio::test]
async fn ac_3_environment_fatal_and_authentication_errors_are_not_retried() {
    let (env, id) = failing_task(ErrorClass::Fatal, &single_task_plan("normal"), None).await;
    assert_eq!(total_turns(&env), 1);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
    // A provider that cannot run is no attempt of the task: each installed
    // provider gets one turn, none of them twice, and then the step stops.
    for class in [ErrorClass::Environment, ErrorClass::Auth] {
        let (env, id) = failing_task(class, &single_task_plan("normal"), None).await;
        assert_eq!(
            (
                env.dev.turn_count(),
                env.cheap.turn_count(),
                env.top.turn_count()
            ),
            (1, 1, 1),
            "{class:?}"
        );
        assert_eq!(task_info(&env, &id, "t1").await.attempts, 0, "{class:?}");
    }
}

#[tokio::test]
async fn ac_3_a_write_outside_the_allowed_area_is_not_retried() {
    let stray = Arc::new(OnceLock::new());
    let path = Arc::clone(&stray);
    let scripts = Scripts {
        dev: Box::new(move |_| match path.get() {
            Some(path) => Behavior::FailAfterWriting(PathBuf::clone(path)),
            None => Behavior::Hold,
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    stray.set(env.root.join("app").join("stray.txt")).unwrap();
    let id = approved_feature(&env, "Afuera", &single_task_plan("normal")).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Blocked).await;
    assert_eq!(env.dev.turn_count(), 1);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

#[tokio::test]
async fn ac_3_pausing_a_turn_is_not_a_failure() {
    let held = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&held);
    let scripts = Scripts {
        dev: Box::new(move |call| {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                Behavior::Hold
            } else {
                reply(call)
            }
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = approved_feature(&env, "Pausa", &single_task_plan("normal")).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { env.dev.turn_count() == 1 }).await;
    env.engine.pause_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Paused).await;
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

// --- AC-4 ---

/// The cheap provider is at its limit on its first `limited` turns.
fn limited_cheap(clock: &Arc<FakeClock>, limited: usize, at: Option<i64>) -> Script {
    let clock = Arc::clone(clock);
    let calls = Arc::new(AtomicUsize::new(0));
    Box::new(move |call| {
        if calls.fetch_add(1, Ordering::SeqCst) < limited {
            match at {
                Some(seconds) => limit_in(&clock, seconds),
                None => limit_without_time(),
            }
        } else {
            reply(call)
        }
    })
}

/// A feature whose only task is small, so it runs on the cheap provider.
async fn small_feature(env: &Env, title: &str) -> String {
    approved_feature(env, title, &single_task_plan("small")).await
}

async fn waiting_env(limited: usize, at: Option<i64>, limits: WorkLimits) -> (Env, String) {
    let clock = new_clock();
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: limited_cheap(&clock, limited, at),
        top: Box::new(reply),
    };
    let env = environment_at(limits, clock, scripts).await;
    // With nothing else installed the task waits for its model.
    env.dev.not_installed();
    env.top.not_installed();
    let id = small_feature(&env, "Límite").await;
    env.engine.start_feature(&id).await.unwrap();
    (env, id)
}

#[tokio::test]
async fn ac_4_a_usage_limit_holds_only_the_tasks_of_that_provider_and_uses_no_attempt() {
    // One agent slot: the waiting feature must not hold it.
    let (env, limited) = waiting_env(1, Some(3600), WorkLimits::new(1, 1)).await;
    let wait = until_limit_wait(&env, &limited).await;
    assert_eq!(wait.provider, "cheap_p");
    assert_eq!(
        wait.reset_at,
        format_rfc3339_ms(START_MS + 3_600_000).unwrap()
    );
    let feature = detail(&env, &limited).await;
    assert_eq!(
        feature.status,
        FeatureStatus::Running,
        "the clock keeps running, as in the queue"
    );
    assert_eq!(feature.waiting_for, None, "it is not in line for a slot");
    assert_eq!(task_info(&env, &limited, "t1").await.attempts, 0);

    let free = approved_feature(&env, "Otro provider", &single_task_plan("normal")).await;
    env.engine.start_feature(&free).await.unwrap();
    until_status(&env, &free, FeatureStatus::Completed).await;
    assert_eq!(env.dev.tasks(), ["t1"]);
    assert_eq!(env.cheap.turn_count(), 1, "it still waits");
    assert!(detail(&env, &limited).await.limit_wait.is_some());

    advance(&env, 3_601);
    until_status(&env, &limited, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.tasks(), ["t1", "t1"]);
    let after = detail(&env, &limited).await;
    assert!(after.limit_wait.is_none());
    let info = task_info(&env, &limited, "t1").await;
    assert_eq!(
        (info.attempts, info.escalated),
        (0, false),
        "a limit is not a failure"
    );
    let developer = after
        .steps
        .iter()
        .find(|step| step.id == "developer")
        .unwrap();
    assert_eq!(developer.cycle, 1, "and it uses no cycle");
    assert!(escalations(&env, &limited).await.is_empty());
}

#[tokio::test]
async fn ac_4_without_a_reset_time_it_waits_five_minutes_and_doubles_while_it_repeats() {
    let (env, id) = waiting_env(2, None, WorkLimits::new(2, 1)).await;
    let first = until_limit_wait(&env, &id).await;
    assert_eq!(
        first.reset_at,
        format_rfc3339_ms(START_MS + 300_000).unwrap()
    );

    advance(&env, 301);
    let expected = format_rfc3339_ms(START_MS + 301_000 + 600_000).unwrap();
    until(&env.hub, || async {
        detail(&env, &id)
            .await
            .limit_wait
            .is_some_and(|wait| wait.reset_at == expected)
    })
    .await;
    assert_eq!(env.cheap.turn_count(), 2);

    advance(&env, 601);
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 3);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

#[tokio::test]
async fn ac_4_changing_the_model_of_a_waiting_task_wakes_it_at_once() {
    let (env, id) = waiting_env(1, Some(3600), WorkLimits::new(2, 1)).await;
    until_limit_wait(&env, &id).await;

    let result = choose(&env, &id, "t1", Some("dev_p"), None).await.unwrap();
    assert!(result.applies_to_next_attempt);
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.dev.tasks(), ["t1"], "it did not wait for the reset");
    assert_eq!(env.cheap.turn_count(), 1);
    assert!(detail(&env, &id).await.limit_wait.is_none());
}

#[tokio::test]
async fn ac_4_pause_and_cancel_work_while_a_task_waits_for_a_limit() {
    let (env, id) = waiting_env(1, Some(3600), WorkLimits::new(2, 1)).await;
    until_limit_wait(&env, &id).await;

    env.engine.pause_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Paused).await;
    until(&env.hub, || async {
        detail(&env, &id).await.limit_wait.is_none()
    })
    .await;
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);

    env.engine.resume_feature(&id).await.unwrap();
    until_limit_wait(&env, &id).await;
    assert_eq!(env.cheap.turn_count(), 1, "the provider is still limited");

    env.engine.cancel_feature(&id, None).await.unwrap();
    until_status(&env, &id, FeatureStatus::Cancelled).await;
    until(&env.hub, || async {
        detail(&env, &id).await.limit_wait.is_none()
    })
    .await;
    assert_eq!(env.cheap.turn_count(), 1);
}

#[tokio::test]
async fn ac_4_a_limit_in_a_turn_without_tasks_waits_and_runs_the_turn_again() {
    let clock = new_clock();
    let limited = Arc::clone(&clock);
    let calls = Arc::new(AtomicUsize::new(0));
    let scripts = Scripts {
        dev: Box::new(move |call| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                limit_in(&limited, 1800)
            } else {
                reply(call)
            }
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    env.cheap.not_installed();
    env.top.not_installed();
    let id = approved_feature(&env, "Sin tasks", &json!({"repos": [{"repo": "app"}]})).await;
    env.engine.start_feature(&id).await.unwrap();
    let wait = until_limit_wait(&env, &id).await;
    assert_eq!(wait.provider, "dev_p");
    let waiting = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(
        (waiting[0].status, waiting[0].interrupted),
        (store::RepoTurnStatus::Pending, true),
        "closing the app while it waits does not count as a crash"
    );

    advance(&env, 1_801);
    until_status(&env, &id, FeatureStatus::Completed).await;
    let prompts = env.dev.prompts("developer");
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("interrumpió"),
        "a write turn knows its worktree may hold work"
    );
    let sessions = env.dev.sessions("developer");
    assert!(sessions.iter().all(|session| !session.resumed));
    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns[0].recoveries, 0, "a limit is not a recovery");
}

#[tokio::test]
async fn ac_4_a_limit_in_a_read_only_turn_waits_and_repeats_it() {
    let clock = new_clock();
    let limited = Arc::clone(&clock);
    let calls = Arc::new(AtomicUsize::new(0));
    let scripts = Scripts {
        dev: Box::new(move |call| {
            if call.role != "architect" {
                return reply(call);
            }
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                limit_in(&limited, 900)
            } else {
                Behavior::Reply(sized_plan().to_string())
            }
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    env.cheap.not_installed();
    env.top.not_installed();
    let id = approved_feature_without_plan(&env, "Arquitecto", &workflow_with_architect()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_limit_wait(&env, &id).await;
    assert_eq!(env.dev.prompts("architect").len(), 1);

    advance(&env, 901);
    until_status(&env, &id, FeatureStatus::Completed).await;
    let prompts = env.dev.prompts("architect");
    assert_eq!(prompts.len(), 2);
    assert!(
        !prompts[1].contains("interrumpió"),
        "a read turn has no partial work"
    );
    assert_eq!(env.cheap.tasks(), ["t1"]);
}

// --- AC-5 ---

async fn gated_feature(env: &Env, title: &str) -> String {
    approved_feature(env, title, &json!({"repos": [{"repo": "app"}]})).await
}

fn gated_developer() -> Scripts {
    let gated: fn(&TurnCall) -> Behavior = |call| {
        if call.role == "developer" {
            Behavior::Gated("listo".to_owned())
        } else {
            reply(call)
        }
    };
    Scripts::all(gated)
}

#[tokio::test]
async fn ac_5_lowering_the_limits_with_work_running_interrupts_nothing_and_raising_starts_at_once()
{
    let env = environment(WorkLimits::new(2, 1), gated_developer()).await;
    let first = gated_feature(&env, "Primera").await;
    let second = gated_feature(&env, "Segunda").await;
    let third = gated_feature(&env, "Tercera").await;
    env.engine.start_feature(&first).await.unwrap();
    env.engine.start_feature(&second).await.unwrap();
    until(&env.hub, || async {
        env.dev.0.in_flight.load(Ordering::SeqCst) == 2
    })
    .await;

    let lowered = env
        .engine
        .set_queue_limits(QueueLimitsSetParams {
            agents: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!((lowered.current.agents, lowered.current.heavy), (1, 1));
    assert!(lowered.customized);
    assert_eq!(
        env.dev.0.in_flight.load(Ordering::SeqCst),
        2,
        "what runs keeps running"
    );
    for id in [&first, &second] {
        assert_eq!(detail(&env, id).await.status, FeatureStatus::Running);
    }

    env.engine.start_feature(&third).await.unwrap();
    until(&env.hub, || async {
        detail(&env, &third).await.waiting_for == Some(WorkSlotInfo::Agent)
    })
    .await;
    env.dev.let_through(1);
    until(&env.hub, || async {
        env.dev.0.in_flight.load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(
        detail(&env, &third).await.waiting_for,
        Some(WorkSlotInfo::Agent),
        "one agent runs and the limit is one"
    );

    env.engine
        .set_queue_limits(QueueLimitsSetParams {
            agents: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    until(&env.hub, || async { env.dev.turn_count() == 3 }).await;
    env.dev.let_through(2);
    for id in [&first, &second, &third] {
        until_status(&env, id, FeatureStatus::Completed).await;
    }
}

#[tokio::test]
async fn ac_5_the_limits_are_read_changed_reset_bounded_and_kept_after_a_restart() {
    let env = environment(WorkLimits::new(2, 1), Scripts::all(reply)).await;
    let recommended = WorkLimits::detect();
    let initial = env.engine.queue_limits().await.unwrap();
    assert_eq!((initial.current.agents, initial.current.heavy), (2, 1));
    assert!(!initial.customized);
    assert_eq!(
        (
            initial.recommended.agents as usize,
            initial.recommended.heavy as usize
        ),
        (recommended.agents, recommended.heavy)
    );
    assert_eq!((initial.max.agents, initial.max.heavy), (8, 4));

    for (agents, heavy) in [(0, 1), (9, 1), (1, 0), (1, 5)] {
        let bad = env
            .engine
            .set_queue_limits(QueueLimitsSetParams {
                agents: Some(agents),
                heavy: Some(heavy),
                reset: None,
            })
            .await;
        assert!(
            matches!(bad, Err(engine::EngineError::InvalidInput(_))),
            "{agents}/{heavy}"
        );
    }
    assert_eq!(
        env.engine.queue_limits().await.unwrap().current,
        initial.current
    );

    let changed = env
        .engine
        .set_queue_limits(QueueLimitsSetParams {
            agents: Some(3),
            heavy: Some(2),
            reset: None,
        })
        .await
        .unwrap();
    assert_eq!((changed.current.agents, changed.current.heavy), (3, 2));

    // A new kernd reads what was saved.
    let restarted = restart(&env);
    assert_eq!(restarted.queue_limits().await.unwrap().current.agents, 2);
    restarted.load_saved_queue_limits().await.unwrap();
    let kept = restarted.queue_limits().await.unwrap();
    assert_eq!((kept.current.agents, kept.current.heavy), (3, 2));
    assert!(kept.customized);

    let reset = restarted
        .set_queue_limits(QueueLimitsSetParams {
            reset: Some(true),
            agents: Some(7),
            heavy: None,
        })
        .await
        .unwrap();
    assert_eq!(
        (reset.current.agents as usize, reset.current.heavy as usize),
        (recommended.agents, recommended.heavy)
    );
    assert!(!reset.customized);
    let again = restart(&env);
    again.load_saved_queue_limits().await.unwrap();
    assert!(!again.queue_limits().await.unwrap().customized);
}

#[tokio::test]
async fn ac_5_new_sessions_get_the_process_limits_of_the_current_number_of_agents() {
    let env = environment(WorkLimits::new(2, 1), Scripts::all(reply)).await;
    let plan = json!({"repos": [{"repo": "app"}]});
    let first = approved_feature(&env, "Dos agentes", &plan).await;
    env.engine.start_feature(&first).await.unwrap();
    until_status(&env, &first, FeatureStatus::Completed).await;
    env.engine
        .set_queue_limits(QueueLimitsSetParams {
            agents: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    let second = approved_feature(&env, "Un agente", &plan).await;
    env.engine.start_feature(&second).await.unwrap();
    until_status(&env, &second, FeatureStatus::Completed).await;

    let jobs: Vec<Option<usize>> = env
        .dev
        .sessions("developer")
        .iter()
        .map(|session| session.jobs.as_deref().and_then(|text| text.parse().ok()))
        .collect();
    assert_eq!(jobs.len(), 2);
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    // A variable the user set for the test process is left alone.
    if let [Some(two), Some(one)] = jobs[..] {
        assert_eq!(two, (cores / 2).max(1));
        assert_eq!(one, cores);
    }
}

// --- F-10b: silence and usage limits ---

/// An engine of the same environment whose turns give up after a short silence.
fn with_short_silence(env: &mut Env) {
    let mut cfg = engine_config(&env.root, &env.store, env.providers.clone());
    cfg.events = Arc::new(HubEvents(Arc::clone(&env.hub)));
    cfg.clock = env.clock.clone();
    cfg.idle_policy = Some(agents::IdlePolicy {
        warn_after: Duration::from_millis(200),
        timeout: Duration::from_millis(600),
        tick: Duration::from_millis(20),
    });
    env.engine = EngineHandle::new(cfg);
}

#[tokio::test]
async fn f10b_a_silent_turn_is_interrupted_and_retried_once_it_left_nothing_running() {
    let calls = Arc::new(AtomicUsize::new(0));
    let scripts = Scripts {
        dev: Box::new(move |call| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Behavior::Hold
            } else {
                reply(call)
            }
        }),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let mut env = environment(WorkLimits::new(2, 1), scripts).await;
    with_short_silence(&mut env);
    let id = approved_feature(&env, "Silencio", &single_task_plan("normal")).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    assert_eq!(env.dev.tasks(), ["t1", "t1"]);
    assert_eq!(env.dev.0.overlapped.load(Ordering::SeqCst), 0);
    assert!(env.dev.prompts("developer")[1].contains("without activity"));
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 1);

    let seen = env.hub.1.lock().unwrap().clone();
    let idle: Vec<_> = seen
        .iter()
        .filter_map(|item| match item {
            FeatureNotification::TurnIdle(params) => Some(params),
            _ => None,
        })
        .collect();
    assert_eq!(idle.len(), 1, "one warning per period of silence");
    assert_eq!(idle[0].feature_id.as_deref(), Some(id.as_str()));
    assert_eq!(idle[0].step_id.as_deref(), Some("developer"));
    let turn_of_events: std::collections::BTreeSet<_> = seen
        .iter()
        .filter_map(|item| match item {
            FeatureNotification::FeatureEvent(params) => params.turn_id.clone(),
            _ => None,
        })
        .collect();
    assert!(turn_of_events.len() >= 2, "each attempt is another turn");

    let stored: Vec<String> = env
        .store
        .list_feature_events(&id)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "agent_event")
        .map(|event| event.payload_json)
        .collect();
    assert!(stored.iter().any(|payload| payload.contains("turn_failed")));
    assert!(
        stored
            .iter()
            .any(|payload| payload.contains("turn_completed"))
    );
}

// --- model fallbacks ---

/// The workflow whose developer goes on with `top_p` when its model cannot run.
fn workflow_with_fallback() -> String {
    WORKFLOW.replace(
        "  - id: developer\n    name: developer\n    provider: dev_p\n",
        "  - id: developer\n    name: developer\n    provider: dev_p\n    fallbacks:\n      - provider: top_p\n",
    )
}

async fn small_feature_with_fallback(env: &Env, title: &str) -> String {
    approved_feature_with(
        env,
        title,
        &single_task_plan("small"),
        &workflow_with_fallback(),
    )
    .await
}

async fn fallback_events(env: &Env, feature_id: &str) -> Vec<Value> {
    env.store
        .list_feature_events(feature_id)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "escalation")
        .map(|event| serde_json::from_str::<Value>(&event.payload_json).unwrap())
        .filter(|payload| payload["stage"] == "model_fallback")
        .collect()
}

#[tokio::test]
async fn a_limit_goes_on_with_the_next_model_without_waiting_or_spending_an_attempt() {
    let clock = new_clock();
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: limited_cheap(&clock, 1, Some(3600)),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    let id = small_feature_with_fallback(&env, "Respaldo").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    assert_eq!(env.cheap.turn_count(), 1);
    assert_eq!(env.top.tasks(), ["t1"], "the fallback did the task");
    let info = task_info(&env, &id, "t1").await;
    assert_eq!((info.attempts, info.escalated), (0, false));
    assert!(
        escalations(&env, &id).await.is_empty(),
        "a fallback is no escalation"
    );
    let told = fallback_events(&env, &id).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["from"], "cheap_p (mini)");
    assert_eq!(told[0]["to"], "top_p");
    assert_eq!(
        told[0]["until"],
        format_rfc3339_ms(START_MS + 3_600_000).unwrap()
    );

    let shown = detail(&env, &id).await.fallback.unwrap();
    assert_eq!(
        (shown.provider.as_str(), shown.to.as_str()),
        ("top_p", "top_p")
    );
    assert_eq!(shown.from, "cheap_p (mini)");

    // While the primary is limited the next task goes straight to the fallback.
    let second = small_feature_with_fallback(&env, "Sigue").await;
    env.engine.start_feature(&second).await.unwrap();
    until_status(&env, &second, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 1);
    assert_eq!(env.top.tasks(), ["t1", "t1"]);

    // Once it recovers, the primary takes the work again.
    advance(&env, 3_601);
    let third = small_feature_with_fallback(&env, "Vuelve").await;
    env.engine.start_feature(&third).await.unwrap();
    until_status(&env, &third, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.tasks(), ["t1", "t1"]);
    assert_eq!(env.top.turn_count(), 2);
    assert!(fallback_events(&env, &third).await.is_empty());
    assert!(detail(&env, &third).await.fallback.is_none());
}

/// `reply`, preceded by a quota warning that resets in `seconds`, the first time.
fn warning_once(clock: &Arc<FakeClock>, seconds: i64) -> Script {
    let clock = Arc::clone(clock);
    let calls = Arc::new(AtomicUsize::new(0));
    Box::new(move |call| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            Behavior::ReplyWithWarning {
                text: format!("Resumen de {}", task_of(&call.prompt)),
                reset_at: Some(format_rfc3339_ms(clock.now_ms() + seconds * 1_000).unwrap()),
            }
        } else {
            reply(call)
        }
    })
}

#[tokio::test]
async fn a_quota_warning_moves_the_next_task_to_the_next_model_until_the_reset() {
    let clock = new_clock();
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: warning_once(&clock, 3600),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;

    // The turn that warned finishes on its own model.
    let first = small_feature_with_fallback(&env, "Aviso").await;
    env.engine.start_feature(&first).await.unwrap();
    until_status(&env, &first, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.tasks(), ["t1"]);
    assert_eq!(env.top.turn_count(), 0);
    assert!(fallback_events(&env, &first).await.is_empty());

    // The next one goes to the fallback without waiting or spending an attempt.
    let second = small_feature_with_fallback(&env, "Sigue").await;
    env.engine.start_feature(&second).await.unwrap();
    until_status(&env, &second, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 1);
    assert_eq!(env.top.tasks(), ["t1"]);
    let info = task_info(&env, &second, "t1").await;
    assert_eq!((info.attempts, info.escalated), (0, false));
    let told = fallback_events(&env, &second).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["from"], "cheap_p (mini)");
    assert_eq!(told[0]["to"], "top_p");
    assert_eq!(
        told[0]["until"],
        format_rfc3339_ms(START_MS + 3_600_000).unwrap()
    );
    assert!(
        told[0]["reason"].as_str().unwrap().contains("cuota"),
        "{told:?}"
    );

    // After the reset the primary takes the work again.
    advance(&env, 3_601);
    let third = small_feature_with_fallback(&env, "Vuelve").await;
    env.engine.start_feature(&third).await.unwrap();
    until_status(&env, &third, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.tasks(), ["t1", "t1"]);
    assert!(fallback_events(&env, &third).await.is_empty());
}

#[tokio::test]
async fn a_quota_warning_with_no_other_model_still_runs_on_the_warned_one() {
    let clock = new_clock();
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: warning_once(&clock, 3600),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    env.dev.not_installed();
    env.top.not_installed();
    for title in ["Primero", "Segundo"] {
        let id = small_feature(&env, title).await;
        env.engine.start_feature(&id).await.unwrap();
        until_status(&env, &id, FeatureStatus::Completed).await;
        assert!(fallback_events(&env, &id).await.is_empty());
    }
    assert_eq!(env.cheap.tasks(), ["t1", "t1"]);
}

#[tokio::test]
async fn a_limited_model_without_fallbacks_goes_on_with_an_installed_stand_in() {
    let clock = new_clock();
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: limited_cheap(&clock, 1, Some(3600)),
        top: Box::new(reply),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    let id = small_feature(&env, "Suplente").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    // It did not wait for the reset: another installed provider did the task,
    // with the model of its catalog closest in level.
    assert_eq!(env.cheap.turn_count(), 1);
    assert_eq!(env.dev.tasks(), ["t1"]);
    let info = task_info(&env, &id, "t1").await;
    assert_eq!((info.attempts, info.escalated), (0, false));
    let told = fallback_events(&env, &id).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["from"], "cheap_p (mini)");
    assert_eq!(told[0]["to"], "dev_p (script)");
    assert!(
        told[0]["reason"]
            .as_str()
            .unwrap()
            .contains("nivel parecido"),
        "{told:?}"
    );
}

#[tokio::test]
async fn with_every_model_limited_the_task_waits_for_the_first_one_back() {
    let clock = new_clock();
    let top_clock = Arc::clone(&clock);
    let top_calls = Arc::new(AtomicUsize::new(0));
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: limited_cheap(&clock, 1, Some(3600)),
        top: Box::new(move |call| {
            if top_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                limit_in(&top_clock, 1800)
            } else {
                reply(call)
            }
        }),
    };
    let env = environment_at(WorkLimits::new(2, 1), clock, scripts).await;
    env.dev.not_installed();
    let id = small_feature_with_fallback(&env, "Todos").await;
    env.engine.start_feature(&id).await.unwrap();

    let wait = until_limit_wait(&env, &id).await;
    assert_eq!(wait.provider, "top_p");
    assert_eq!(
        wait.reset_at,
        format_rfc3339_ms(START_MS + 1_800_000).unwrap()
    );

    advance(&env, 1_801);
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 1, "cheap_p is still limited");
    assert_eq!(env.top.turn_count(), 2);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

#[tokio::test]
async fn a_provider_that_cannot_log_in_is_skipped_for_the_next_model() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(|_| fail_with(ErrorClass::Auth, "sin sesión")),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    let id = small_feature_with_fallback(&env, "Sin login").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 1);
    assert_eq!(env.top.tasks(), ["t1"]);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

#[tokio::test]
async fn a_provider_that_cannot_start_is_skipped_for_the_next_model() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    env.cheap.break_start();
    let id = small_feature_with_fallback(&env, "No arranca").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 0);
    assert_eq!(env.top.tasks(), ["t1"]);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
}

#[tokio::test]
async fn a_provider_that_cannot_start_without_a_fallback_goes_on_with_another_installed_one() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    env.cheap.break_start();
    let id = small_feature(&env, "Sin respaldo").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.turn_count(), 0);
    assert_eq!(env.dev.turn_count() + env.top.turn_count(), 1);
    assert_eq!(task_info(&env, &id, "t1").await.attempts, 0);
    let notes: Vec<Value> = env
        .store
        .list_feature_events(&id)
        .await
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "escalation")
        .map(|event| serde_json::from_str::<Value>(&event.payload_json).unwrap())
        .filter(|payload| payload["stage"] == "model_fallback")
        .collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let reason = notes[0]["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("no está en su cadena"), "{reason}");
}

#[tokio::test]
async fn a_provider_that_cannot_start_with_nothing_else_installed_says_how_to_go_on() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    env.cheap.break_start();
    env.dev.break_start();
    env.top.break_start();
    let id = small_feature(&env, "Sin respaldo").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Blocked).await;
    let blocks = env
        .store
        .list_pending_tasks_by_kind(&id, kern_core::HumanTaskKind::TechnicalBlock)
        .await
        .unwrap();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let text = &blocks[0].instructions_md;
    assert!(text.contains("no pudo arrancar con"), "{text}");
    assert!(text.contains("bind: operation not permitted"), "{text}");
    assert!(text.contains("probó"), "{text}");
    assert!(text.contains("Cambiar modelo"), "{text}");
    assert!(
        !text.contains("Error interno del ejecutor"),
        "a provider that cannot start is no engine error: {text}"
    );
}

#[tokio::test]
async fn a_task_blocked_at_start_is_resumed_by_kern_once_a_provider_can_start() {
    let scripts = Scripts {
        dev: Box::new(reply),
        cheap: Box::new(reply),
        top: Box::new(reply),
    };
    let env = environment(WorkLimits::new(2, 1), scripts).await;
    env.cheap.break_start();
    env.dev.break_start();
    env.top.break_start();
    let id = small_feature(&env, "Vuelve sola").await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Blocked).await;

    // Nothing changed: the retry blocks again, and the tries run out. Each
    // try waits out the minute a provider that failed is skipped.
    let mut tries = 0;
    loop {
        advance(&env, 61);
        if env.engine.retry_start_blocks("prueba").await.is_empty() {
            break;
        }
        tries += 1;
        until_status(&env, &id, FeatureStatus::Blocked).await;
    }
    assert_eq!(tries, engine::start_heal::MAX_AUTO_RETRIES);

    // A fresh engine (a new kernd) has its own tries; the provider works now.
    env.cheap.fix_start();
    advance(&env, 61);
    let again = restart(&env);
    assert_eq!(again.retry_start_blocks("prueba").await, vec![id.clone()]);
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.cheap.tasks(), ["t1"]);
}
