//! F-12d: plan tasks, one session per task, and the shared work queue.
//!
//! Nothing waits on a clock: the engine and the scripted provider wake one hub
//! and the tests look at the persisted state each time it rings.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestKind, AgentRequestResponse, AuthState,
    BoxFuture, FakeProvider, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    RedactedEventSender, SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::work_queue::WorkLimits;
use engine::{
    CrashPoint, EngineConfig, EngineEvents, EngineHandle, FeatureNotification, KernStepContext,
    KernStepKind, KernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskResponse};
use protocol::{
    FeatureApplyWorkflowParams, FeatureCreateParams, FeatureDetail, FeatureStatus, TaskStatusInfo,
    WorkSlotInfo,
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
  - id: setter
    name: setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 2
";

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

fn brief_turn() -> String {
    let brief = json!({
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
    });
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: brief.to_string(),
        structured_output: Some(brief),
    })
    .unwrap()
}

/// Three tasks, listed out of order: `t3` needs `t2`, which needs `t1`.
fn three_task_plan() -> Value {
    json!({"repos": [{
        "repo": "app",
        "tasks": [
            {"id": "t3", "title": "Tercera", "dependsOn": ["t2"], "criteria": ["AC-3"],
             "context": "contexto de t3"},
            {"id": "t1", "title": "Primera", "criteria": ["AC-1"], "context": "contexto de t1",
             "files": ["src/uno.rs"], "tests": ["cargo test uno"]},
            {"id": "t2", "title": "Segunda", "dependsOn": ["t1"], "criteria": ["AC-2"]}
        ]
    }]})
}

// --- the hub that wakes the tests ---

#[derive(Default)]
struct Hub(Notify);

struct HubEvents(Arc<Hub>);

impl EngineEvents for HubEvents {
    fn publish(&self, _notification: FeatureNotification) {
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
    /// Reply once the test lets one gated turn through.
    Gated(String),
    /// Stay open until the engine interrupts the turn.
    Hold,
    /// Ask the user, wait for the answer, then reply.
    Ask(String),
}

struct TurnCall {
    role: String,
    prompt: String,
}

#[derive(Clone, Debug)]
struct SessionSeen {
    role: String,
    working_dir: PathBuf,
    env_overrides: std::collections::BTreeMap<String, String>,
    env_allows_jobs: bool,
    resumed: bool,
}

struct ScriptInner {
    id: String,
    resume: bool,
    hub: Arc<Hub>,
    behave: Box<dyn Fn(&TurnCall) -> Behavior + Send + Sync>,
    sessions: Mutex<Vec<SessionSeen>>,
    session_roles: Mutex<HashMap<String, String>>,
    closed: Mutex<Vec<String>>,
    turns: Mutex<Vec<(String, String, String)>>,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    gate: Semaphore,
    interrupted: Notify,
    answered: Notify,
}

#[derive(Clone)]
struct ScriptProvider(Arc<ScriptInner>);

impl ScriptProvider {
    fn new(
        id: &str,
        resume: bool,
        hub: &Arc<Hub>,
        behave: impl Fn(&TurnCall) -> Behavior + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(ScriptInner {
            id: id.to_owned(),
            resume,
            hub: Arc::clone(hub),
            behave: Box::new(behave),
            sessions: Mutex::new(Vec::new()),
            session_roles: Mutex::new(HashMap::new()),
            closed: Mutex::new(Vec::new()),
            turns: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            gate: Semaphore::new(0),
            interrupted: Notify::new(),
            answered: Notify::new(),
        }))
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

    fn max_in_flight(&self) -> usize {
        self.0.max_in_flight.load(Ordering::SeqCst)
    }

    fn remember(&self, request: &SessionRequest, id: &str, resumed: bool) {
        self.0
            .session_roles
            .lock()
            .unwrap()
            .insert(id.to_owned(), request.role.clone());
        self.0.sessions.lock().unwrap().push(SessionSeen {
            role: request.role.clone(),
            working_dir: request.working_dir.clone(),
            env_overrides: request.env_overrides.clone(),
            env_allows_jobs: request.env_policy.is_permitted("CARGO_BUILD_JOBS"),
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
        Box::pin(async {
            Ok(ProviderStatus {
                installed: true,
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
            resume: self.0.resume,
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
        let id = format!("s-{}", self.0.sessions.lock().unwrap().len());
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
            let now = inner.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            inner.max_in_flight.fetch_max(now, Ordering::SeqCst);
            inner.hub.0.notify_waiters();
            let (mut sender, stream) = RedactedEventSender::channel(kern_core::Redactor::new(), 16);
            tokio::spawn(async move {
                match behavior {
                    Behavior::Reply(text) => {
                        let _ = sender.send(completed(&text)).await;
                    }
                    Behavior::Gated(text) => {
                        if let Ok(permit) = inner.gate.acquire().await {
                            permit.forget();
                        }
                        let _ = sender.send(completed(&text)).await;
                    }
                    Behavior::Hold => inner.interrupted.notified().await,
                    Behavior::Ask(text) => {
                        let _ = sender
                            .send(AgentEvent::Request {
                                request_id: "q1".to_owned(),
                                kind: AgentRequestKind::Question,
                                title: "¿Cómo seguimos?".to_owned(),
                                details: None,
                                payload: json!({}),
                            })
                            .await;
                        inner.answered.notified().await;
                        let _ = sender.send(completed(&text)).await;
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
        self.0.answered.notify_one();
        Box::pin(async { Ok(()) })
    }
    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.0.closed.lock().unwrap().push(session.id);
        Box::pin(async { Ok(()) })
    }
}

// --- the kern runner that counts and can hold the checks ---

struct CheckRunner {
    calls: AtomicUsize,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    gate: Option<Semaphore>,
    hub: Arc<Hub>,
}

impl CheckRunner {
    fn new(hub: &Arc<Hub>, gated: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            gate: gated.then(|| Semaphore::new(0)),
            hub: Arc::clone(hub),
        })
    }
}

struct SharedRunner(Arc<CheckRunner>);

impl KernStepRunner for SharedRunner {
    fn run(&self, _ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        let runner = Arc::clone(&self.0);
        Box::pin(async move {
            runner.calls.fetch_add(1, Ordering::SeqCst);
            let now = runner.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            runner.max_in_flight.fetch_max(now, Ordering::SeqCst);
            runner.hub.0.notify_waiters();
            if let Some(gate) = &runner.gate
                && let Ok(permit) = gate.acquire().await
            {
                permit.forget();
            }
            runner.in_flight.fetch_sub(1, Ordering::SeqCst);
            runner.hub.0.notify_waiters();
            StepResult::Passed {
                output: Some(json!({"ok": true})),
            }
        })
    }
}

// --- the environment ---

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    store: Store,
    engine: EngineHandle,
    workspace_id: String,
    hub: Arc<Hub>,
    dev: ScriptProvider,
    runner: Arc<CheckRunner>,
    providers: ProviderRegistry,
}

struct Options {
    limits: WorkLimits,
    resume: bool,
    gate_checks: bool,
    install: Option<String>,
    crash: Option<engine::CrashHook>,
}

impl Options {
    fn new(agents: usize, heavy: usize) -> Self {
        Self {
            limits: WorkLimits::new(agents, heavy),
            resume: true,
            gate_checks: false,
            install: None,
            crash: None,
        }
    }
}

fn engine_config(env_root: &Path, store: &Store, providers: ProviderRegistry) -> EngineConfig {
    let mut cfg = EngineConfig::new(store.clone(), providers, git_config(env_root));
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.data_dir = env_root.join("kern-data");
    cfg
}

async fn environment(
    options: Options,
    dev_behavior: impl Fn(&TurnCall) -> Behavior + Send + Sync + 'static,
) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let repo = init_temp_repo(&root, "app");
    let store = Store::open(&root.join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F12d".to_owned(),
            root_path: Some(root.to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands {
                    install: options.install.clone(),
                    ..RepoCommands::default()
                },
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let hub = Arc::new(Hub::default());
    let dev = ScriptProvider::new("dev_p", options.resume, &hub, dev_behavior);
    let setter = FakeProvider::from_jsonl_turns([brief_turn()]).with_id("setter_p");
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]);
    let mut cfg = engine_config(&root, &store, providers.clone());
    cfg.work_limits = options.limits;
    cfg.events = Arc::new(HubEvents(Arc::clone(&hub)));
    let runner = CheckRunner::new(&hub, options.gate_checks);
    cfg.kern_runner = Arc::new(SharedRunner(Arc::clone(&runner)));
    if let Some(crash) = options.crash {
        cfg.crash_hook = Some(crash);
    }
    Env {
        engine: EngineHandle::new(cfg),
        _dir: dir,
        root,
        store,
        workspace_id: ws.workspace.id,
        hub,
        dev,
        runner,
        providers,
    }
}

/// A feature approved up to the developer step, with its plan saved.
async fn approved_feature(env: &Env, title: &str, plan: &Value) -> String {
    approved_feature_with(env, title, Some(plan), WORKFLOW).await
}

async fn approved_feature_with(
    env: &Env,
    title: &str,
    plan: Option<&Value>,
    workflow: &str,
) -> String {
    let feature = env
        .engine
        .create_feature(FeatureCreateParams {
            workspace_id: env.workspace_id.clone(),
            title: title.to_owned(),
            description: "Feature de prueba.".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    until(&env.hub, || async {
        env.store
            .find_pending_task(&feature.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    env.engine.brief_approve(&feature.id, 1).await.unwrap();
    env.engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(workflow.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    if let Some(plan) = plan {
        env.store
            .save_feature_plan(&FeaturePlanRecord {
                feature_id: feature.id.clone(),
                step_id: "architect".to_owned(),
                cycle: 1,
                plan_json: plan.to_string(),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .await
            .unwrap();
    }
    feature.id
}

async fn detail(env: &Env, feature_id: &str) -> FeatureDetail {
    env.engine.get_feature(feature_id).await.unwrap()
}

async fn until_status(env: &Env, feature_id: &str, status: FeatureStatus) {
    let reached = tokio::time::timeout(
        Duration::from_secs(20),
        until(&env.hub, || async {
            detail(env, feature_id).await.status == status
        }),
    )
    .await;
    if reached.is_err() {
        let feature = detail(env, feature_id).await;
        let inbox = env
            .store
            .list_inbox(store::InboxFilter {
                workspace_id: None,
                feature_id: Some(feature_id.to_owned()),
            })
            .await
            .unwrap();
        let titles: Vec<_> = inbox
            .iter()
            .map(|task| (task.title.clone(), task.instructions_md.clone()))
            .collect();
        panic!(
            "wanted {status:?}, found {:?} at {:?}; steps {:?}; inbox {titles:?}",
            feature.status, feature.current_step, feature.steps
        );
    }
}

async fn until_waiting(env: &Env, feature_id: &str, slot: WorkSlotInfo) {
    until(&env.hub, || async {
        detail(env, feature_id).await.waiting_for == Some(slot)
    })
    .await;
}

fn task_of(prompt: &str) -> String {
    prompt
        .split("# Tu task: `")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or("")
        .to_owned()
}

fn reply_per_task(call: &TurnCall) -> Behavior {
    if call.role != "developer" {
        return Behavior::Reply("hecho".to_owned());
    }
    match task_of(&call.prompt).as_str() {
        "" => Behavior::Reply("arreglado".to_owned()),
        task => Behavior::Reply(format!("Resumen de {task}")),
    }
}

fn statuses(feature: &FeatureDetail) -> Vec<(String, TaskStatusInfo)> {
    feature
        .tasks
        .iter()
        .map(|task| (task.id.clone(), task.status))
        .collect()
}

// --- AC-2 ---

#[tokio::test]
async fn ac_2_tasks_run_in_order_in_one_worktree_with_a_session_each_and_checks_run_once() {
    let env = environment(Options::new(2, 1), reply_per_task).await;
    let id = approved_feature(&env, "Tres tasks", &three_task_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("developer");
    let order: Vec<String> = prompts.iter().map(|prompt| task_of(prompt)).collect();
    assert_eq!(order, ["t1", "t2", "t3"], "dependencies decide the order");

    assert!(prompts[0].contains("contexto de t1") && prompts[0].contains("src/uno.rs"));
    assert!(!prompts[0].contains("Resumen de"), "nothing is done yet");
    assert!(prompts[1].contains("`t1` — Primera: Resumen de t1"));
    assert!(!prompts[1].contains("contexto de t3"), "only its own task");
    assert!(prompts[2].contains("Resumen de t1") && prompts[2].contains("Resumen de t2"));

    let sessions = env.dev.sessions("developer");
    assert_eq!(sessions.len(), 3, "one new session per task");
    assert!(sessions.iter().all(|session| !session.resumed));
    assert_eq!(
        env.dev.0.closed.lock().unwrap().len(),
        3,
        "a finished task leaves no live session behind"
    );
    let worktrees = env.store.list_feature_worktrees(&id).await.unwrap();
    assert_eq!(worktrees.len(), 1);
    assert!(
        sessions
            .iter()
            .all(|session| session.working_dir.as_path() == Path::new(&worktrees[0].path)),
        "the same worktree for every task"
    );

    let feature = detail(&env, &id).await;
    assert_eq!(
        statuses(&feature),
        [
            ("t1".to_owned(), TaskStatusInfo::Done),
            ("t2".to_owned(), TaskStatusInfo::Done),
            ("t3".to_owned(), TaskStatusInfo::Done)
        ]
    );
    assert_eq!(
        env.runner.calls.load(Ordering::SeqCst),
        1,
        "checks run once"
    );

    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns.len(), 1, "one repo turn for all its tasks");
    let output = turns[0].output_json.clone().unwrap();
    assert!(output.contains("Resumen de t1") && output.contains("Resumen de t3"));
}

#[tokio::test]
async fn ac_2_a_plan_without_tasks_still_runs_in_a_single_turn() {
    let env = environment(Options::new(2, 1), reply_per_task).await;
    let id = approved_feature(&env, "Sin tasks", &json!({"repos": [{"repo": "app"}]})).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;
    assert_eq!(env.dev.prompts("developer").len(), 1);
    assert!(detail(&env, &id).await.tasks.is_empty());
}

// --- AC-3 ---

async fn pause_in_the_second_task(resume: bool) {
    let mut options = Options::new(2, 1);
    options.resume = resume;
    let first_time = Arc::new(AtomicBool::new(true));
    let env = environment(options, move |call| {
        if call.role == "developer"
            && task_of(&call.prompt) == "t2"
            && first_time.swap(false, Ordering::SeqCst)
        {
            return Behavior::Hold;
        }
        reply_per_task(call)
    })
    .await;
    let id = approved_feature(&env, "Pausa", &three_task_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        env.dev.prompts("developer").len() == 2
    })
    .await;

    env.engine.pause_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Paused).await;
    until(&env.hub, || async {
        statuses(&detail(&env, &id).await)
            .get(1)
            .is_some_and(|(_, status)| *status == TaskStatusInfo::Running)
    })
    .await;
    let paused = detail(&env, &id).await;
    assert_eq!(
        statuses(&paused),
        [
            ("t1".to_owned(), TaskStatusInfo::Done),
            ("t2".to_owned(), TaskStatusInfo::Running),
            ("t3".to_owned(), TaskStatusInfo::Pending)
        ]
    );

    env.engine.resume_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("developer");
    let order: Vec<String> = prompts.iter().map(|prompt| task_of(prompt)).collect();
    assert_eq!(order, ["t1", "t2", "t2", "t3"], "t1 is not run again");
    assert!(!prompts[1].contains("interrumpió"));
    assert!(prompts[2].contains("interrumpió"));
    assert!(prompts[2].contains("git status") && prompts[2].contains("git diff"));
    let sessions = env.dev.sessions("developer");
    assert!(
        sessions.iter().all(|session| !session.resumed),
        "an interrupted task runs in a new session even when the provider can resume (resume: {resume})"
    );
    assert_eq!(sessions.len(), 4, "t1, t2, t2 again and t3");
    assert!(
        statuses(&detail(&env, &id).await)
            .iter()
            .all(|(_, status)| *status == TaskStatusInfo::Done)
    );
}

#[tokio::test]
async fn ac_3_pausing_in_the_second_task_runs_that_task_again_and_does_not_repeat_the_first() {
    pause_in_the_second_task(true).await;
}

#[tokio::test]
async fn ac_3_pausing_in_the_second_task_opens_a_new_session_also_when_the_provider_cannot_resume()
{
    pause_in_the_second_task(false).await;
}

#[tokio::test]
async fn ac_3_restarting_between_two_tasks_continues_with_the_next_one() {
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut options = Options::new(2, 1);
    options.crash = Some(Arc::new(move |point| {
        matches!(point, CrashPoint::AfterTaskDone { task_id, .. } if task_id == "t1")
            && !flag.swap(true, Ordering::SeqCst)
    }));
    let env = environment(options, reply_per_task).await;
    let id = approved_feature(&env, "Reinicio", &three_task_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        statuses(&detail(&env, &id).await)
            .first()
            .is_some_and(|(_, status)| *status == TaskStatusInfo::Done)
    })
    .await;
    assert!(crashed.load(Ordering::SeqCst));
    assert_eq!(env.dev.prompts("developer").len(), 1);

    // A new kernd on the same database.
    let mut cfg = engine_config(&env.root, &env.store, env.providers.clone());
    cfg.work_limits = WorkLimits::new(2, 1);
    cfg.events = Arc::new(HubEvents(Arc::clone(&env.hub)));
    cfg.kern_runner = Arc::new(SharedRunner(Arc::clone(&env.runner)));
    let restarted = EngineHandle::new(cfg);
    drop(env.engine);
    restarted.resume_all_on_startup().await.unwrap();
    until(&env.hub, || async {
        restarted.get_feature(&id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let order: Vec<String> = env
        .dev
        .prompts("developer")
        .iter()
        .map(|prompt| task_of(prompt))
        .collect();
    assert_eq!(
        order,
        ["t1", "t2", "t3"],
        "t1 is not repeated after the restart"
    );
}

#[tokio::test]
async fn ac_3_a_crash_in_the_middle_of_a_task_continues_with_that_task_and_a_notice() {
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut options = Options::new(2, 1);
    options.crash = Some(Arc::new(move |point| {
        matches!(point, CrashPoint::MidAgentTurnBeforeCheckoutGuard { step_id, .. } if step_id == "developer")
            && !flag.swap(true, Ordering::SeqCst)
    }));
    let env = environment(options, reply_per_task).await;
    let id = approved_feature(&env, "Caída", &three_task_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async { crashed.load(Ordering::SeqCst) }).await;

    let mut cfg = engine_config(&env.root, &env.store, env.providers.clone());
    cfg.events = Arc::new(HubEvents(Arc::clone(&env.hub)));
    cfg.kern_runner = Arc::new(SharedRunner(Arc::clone(&env.runner)));
    let restarted = EngineHandle::new(cfg);
    drop(env.engine);
    restarted.resume_all_on_startup().await.unwrap();
    until_status_of(&restarted, &env.hub, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("developer");
    let order: Vec<String> = prompts.iter().map(|prompt| task_of(prompt)).collect();
    assert_eq!(
        order,
        ["t1", "t1", "t2", "t3"],
        "t1 runs again, then the rest"
    );
    assert!(!prompts[0].contains("interrumpió"));
    assert!(prompts[1].contains("interrumpió"));
    assert!(prompts[1].contains("git status") && prompts[1].contains("git diff"));
    assert!(
        prompts[1].contains("contexto de t1"),
        "the usual prompt of the task"
    );
    assert!(
        !prompts[2].contains("interrumpió"),
        "only the interrupted task gets the notice"
    );
    assert!(
        env.dev
            .sessions("developer")
            .iter()
            .all(|session| !session.resumed),
        "a new session, never the one that died"
    );
    let turns = env
        .store
        .list_repo_turns(&id, "developer", 1)
        .await
        .unwrap();
    assert_eq!(turns[0].recoveries, 0);
}

async fn until_status_of(engine: &EngineHandle, hub: &Hub, id: &str, status: FeatureStatus) {
    until(hub, || async {
        engine.get_feature(id).await.unwrap().status == status
    })
    .await;
}

// --- AC-4 ---

#[tokio::test]
async fn ac_4_two_features_never_run_more_agents_than_the_slots_and_the_queue_shows_it() {
    let env = environment(Options::new(1, 1), |call| {
        if call.role == "developer" {
            Behavior::Gated("listo".to_owned())
        } else {
            Behavior::Reply("hecho".to_owned())
        }
    })
    .await;
    let plan = json!({"repos": [{"repo": "app"}]});
    let first = approved_feature(&env, "Primera", &plan).await;
    let second = approved_feature(&env, "Segunda", &plan).await;
    env.engine.start_feature(&first).await.unwrap();
    env.engine.start_feature(&second).await.unwrap();

    until(&env.hub, || async {
        env.dev.0.in_flight.load(Ordering::SeqCst) == 1
    })
    .await;
    let waiting = {
        let mut waiting = None;
        for id in [&first, &second] {
            if detail(&env, id).await.waiting_for == Some(WorkSlotInfo::Agent) {
                waiting = Some(id.clone());
            }
        }
        waiting
    };
    let waiting = match waiting {
        Some(id) => id,
        None => {
            // The queue may not have registered the second request yet.
            until(&env.hub, || async {
                detail(&env, &first).await.waiting_for.is_some()
                    || detail(&env, &second).await.waiting_for.is_some()
            })
            .await;
            if detail(&env, &first).await.waiting_for.is_some() {
                first.clone()
            } else {
                second.clone()
            }
        }
    };
    assert_eq!(env.dev.turn_count(), 1, "only one agent turn started");

    env.dev.let_through(2);
    until_status(&env, &first, FeatureStatus::Completed).await;
    until_status(&env, &second, FeatureStatus::Completed).await;
    assert_eq!(env.dev.max_in_flight(), 1, "never more agents than slots");
    assert_eq!(detail(&env, &waiting).await.waiting_for, None);
}

#[tokio::test]
async fn ac_4_two_features_never_run_more_heavy_jobs_than_the_slots() {
    let mut options = Options::new(2, 1);
    options.gate_checks = true;
    let env = environment(options, reply_per_task).await;
    let runner = Arc::clone(&env.runner);
    let plan = json!({"repos": [{"repo": "app"}]});
    let first = approved_feature(&env, "Primera", &plan).await;
    let second = approved_feature(&env, "Segunda", &plan).await;
    env.engine.start_feature(&first).await.unwrap();
    env.engine.start_feature(&second).await.unwrap();

    until(&env.hub, || async {
        runner.in_flight.load(Ordering::SeqCst) == 1
    })
    .await;
    // The second feature reaches its checks and waits for the heavy slot.
    until(&env.hub, || async {
        let one = detail(&env, &first).await.waiting_for;
        let two = detail(&env, &second).await.waiting_for;
        one == Some(WorkSlotInfo::Heavy) || two == Some(WorkSlotInfo::Heavy)
    })
    .await;
    assert_eq!(runner.in_flight.load(Ordering::SeqCst), 1);

    runner.gate.as_ref().unwrap().add_permits(2);
    until_status(&env, &first, FeatureStatus::Completed).await;
    until_status(&env, &second, FeatureStatus::Completed).await;
    assert_eq!(runner.max_in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(runner.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ac_4_waiting_for_the_user_frees_the_agent_slot() {
    let asked = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&asked);
    let env = environment(Options::new(1, 1), move |call| {
        if call.role == "developer" && !flag.swap(true, Ordering::SeqCst) {
            Behavior::Ask("terminado tras la respuesta".to_owned())
        } else {
            Behavior::Reply("listo".to_owned())
        }
    })
    .await;
    let plan = json!({"repos": [{"repo": "app"}]});
    let asking = approved_feature(&env, "Pregunta", &plan).await;
    env.engine.start_feature(&asking).await.unwrap();
    let question = {
        until(&env.hub, || async {
            env.store
                .find_pending_task(&asking, "developer")
                .await
                .unwrap()
                .is_some()
        })
        .await;
        env.store
            .find_pending_task(&asking, "developer")
            .await
            .unwrap()
            .unwrap()
    };

    // With one agent slot, this feature can only run if the question freed it.
    let other = approved_feature(&env, "Otra", &plan).await;
    env.engine.start_feature(&other).await.unwrap();
    until_status(&env, &other, FeatureStatus::Completed).await;
    assert_ne!(
        detail(&env, &asking).await.status,
        FeatureStatus::Completed,
        "the first feature still waits for the user"
    );

    env.store
        .respond_human_task(
            &question.id,
            HumanTaskResponse {
                selected_option: None,
                text: Some("seguí".to_owned()),
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    env.engine.notify_task_resolved(&asking, &question.id);
    until_status(&env, &asking, FeatureStatus::Completed).await;
}

#[tokio::test]
async fn ac_4_cancelling_in_the_queue_leaves_no_slot_taken() {
    let env = environment(Options::new(1, 1), |call| {
        if call.role == "developer" {
            Behavior::Gated("listo".to_owned())
        } else {
            Behavior::Reply("hecho".to_owned())
        }
    })
    .await;
    let plan = json!({"repos": [{"repo": "app"}]});
    let running = approved_feature(&env, "Corre", &plan).await;
    let queued = approved_feature(&env, "En cola", &plan).await;
    env.engine.start_feature(&running).await.unwrap();
    until(&env.hub, || async { env.dev.turn_count() == 1 }).await;
    env.engine.start_feature(&queued).await.unwrap();
    until_waiting(&env, &queued, WorkSlotInfo::Agent).await;

    env.engine.cancel_feature(&queued, None).await.unwrap();
    assert_eq!(detail(&env, &queued).await.waiting_for, None);
    env.dev.let_through(2);
    until_status(&env, &running, FeatureStatus::Completed).await;

    // The cancelled request did not keep the slot: a new feature gets it.
    let later = approved_feature(&env, "Después", &plan).await;
    env.engine.start_feature(&later).await.unwrap();
    until_status(&env, &later, FeatureStatus::Completed).await;
    assert_eq!(env.dev.max_in_flight(), 1);
    assert_eq!(detail(&env, &queued).await.status, FeatureStatus::Cancelled);
}

#[tokio::test]
async fn ac_4_a_feature_paused_in_the_queue_resumes_without_blocking() {
    let env = environment(Options::new(1, 1), |call| {
        if call.role == "developer" {
            Behavior::Gated("listo".to_owned())
        } else {
            Behavior::Reply("hecho".to_owned())
        }
    })
    .await;
    let plan = json!({"repos": [{"repo": "app"}]});
    let running = approved_feature(&env, "Corre", &plan).await;
    let queued = approved_feature(&env, "En cola", &plan).await;
    env.engine.start_feature(&running).await.unwrap();
    until(&env.hub, || async { env.dev.turn_count() == 1 }).await;
    env.engine.start_feature(&queued).await.unwrap();
    until_waiting(&env, &queued, WorkSlotInfo::Agent).await;

    env.engine.pause_feature(&queued).await.unwrap();
    until_status(&env, &queued, FeatureStatus::Paused).await;
    until(&env.hub, || async {
        detail(&env, &queued).await.waiting_for.is_none()
    })
    .await;

    env.dev.let_through(2);
    until_status(&env, &running, FeatureStatus::Completed).await;
    env.engine.resume_feature(&queued).await.unwrap();
    until_status(&env, &queued, FeatureStatus::Completed).await;
    assert_eq!(
        env.dev.prompts("developer").len(),
        2,
        "its write turn started once, after the resume"
    );
}

#[tokio::test]
async fn ac_4_a_pause_while_the_reinstall_waits_neither_blocks_nor_repeats_the_task() {
    let mut options = Options::new(2, 1);
    options.gate_checks = true;
    options.install = Some("true".to_owned());
    let env = environment(options, |call| {
        if call.prompt.contains("Instala") {
            Behavior::Gated("listo".to_owned())
        } else {
            Behavior::Reply("listo".to_owned())
        }
    })
    .await;
    let installs = approved_feature(&env, "Instala", &three_task_plan()).await;
    let busy = approved_feature(&env, "Ocupa", &json!({"repos": [{"repo": "app"}]})).await;
    env.engine.start_feature(&installs).await.unwrap();
    until(&env.hub, || async { env.dev.turn_count() == 1 }).await;
    // The other feature keeps the only heavy slot with its checks.
    env.engine.start_feature(&busy).await.unwrap();
    until(&env.hub, || async {
        env.runner.in_flight.load(Ordering::SeqCst) == 1
    })
    .await;

    // The first task changes a manifest, so Kern has to install before closing it.
    let worktree = env.store.list_feature_worktrees(&installs).await.unwrap()[0]
        .path
        .clone();
    std::fs::write(Path::new(&worktree).join("Cargo.toml"), "[package]\n").unwrap();
    env.dev.let_through(1);
    until_waiting(&env, &installs, WorkSlotInfo::Heavy).await;
    env.engine.pause_feature(&installs).await.unwrap();
    until_status(&env, &installs, FeatureStatus::Paused).await;

    env.runner.gate.as_ref().unwrap().add_permits(2);
    until(&env.hub, || async {
        statuses(&detail(&env, &installs).await)[0].1 == TaskStatusInfo::Done
    })
    .await;
    until_status(&env, &busy, FeatureStatus::Completed).await;
    let paused = detail(&env, &installs).await;
    assert_eq!(paused.status, FeatureStatus::Paused);
    assert_eq!(statuses(&paused)[1].1, TaskStatusInfo::Pending);

    env.dev.let_through(2);
    env.engine.resume_feature(&installs).await.unwrap();
    until_status(&env, &installs, FeatureStatus::Completed).await;
    let order: Vec<String> = env
        .dev
        .prompts("developer")
        .iter()
        .filter(|prompt| prompt.contains("Instala"))
        .map(|prompt| task_of(prompt))
        .collect();
    assert_eq!(order, ["t1", "t2", "t3"]);
}

// --- AC-6 ---

#[tokio::test]
async fn ac_6_agent_sessions_get_the_parallelism_limits() {
    let env = environment(Options::new(2, 1), reply_per_task).await;
    let id = approved_feature(&env, "Límites", &three_task_plan()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let jobs = (cores / 2).max(1).to_string();
    let sessions = env.dev.sessions("developer");
    assert!(!sessions.is_empty());
    for session in sessions {
        assert!(session.env_allows_jobs, "the env policy lets them through");
        for (name, value) in [
            ("CARGO_BUILD_JOBS", jobs.clone()),
            ("MAKEFLAGS", format!("-j{jobs}")),
            ("GOMAXPROCS", jobs.clone()),
            ("VITEST_MAX_WORKERS", jobs.clone()),
        ] {
            if std::env::var_os(name).is_none() {
                assert_eq!(session.env_overrides.get(name), Some(&value), "{name}");
            } else {
                assert!(
                    !session.env_overrides.contains_key(name),
                    "{name} is the user's"
                );
            }
        }
    }
}

// --- AC-1 through the Architect ---

#[tokio::test]
async fn ac_1_a_brief_criterion_without_a_task_gets_one_correction_and_then_the_plan_is_used() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    let env = environment(Options::new(2, 1), move |call| {
        if call.role != "architect" {
            return reply_per_task(call);
        }
        let mut plan = three_task_plan();
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            // AC-3 is left without a task.
            plan["repos"][0]["tasks"].as_array_mut().unwrap().remove(0);
            plan["repos"][0]["tasks"][1]["dependsOn"] = json!([]);
        }
        Behavior::Reply(plan.to_string())
    })
    .await;
    let id = approved_feature_with(&env, "Plan", None, &workflow_with_architect()).await;
    env.engine.start_feature(&id).await.unwrap();
    until_status(&env, &id, FeatureStatus::Completed).await;

    let prompts = env.dev.prompts("architect");
    assert_eq!(prompts.len(), 2, "one correction, in the same step");
    assert!(
        prompts[1].contains("AC-3") && prompts[1].contains("ninguna task"),
        "{}",
        prompts[1]
    );
    let order: Vec<String> = env
        .dev
        .prompts("developer")
        .iter()
        .map(|prompt| task_of(prompt))
        .collect();
    assert_eq!(order, ["t1", "t2", "t3"]);
}

#[tokio::test]
async fn ac_1_a_plan_that_still_misses_a_criterion_after_the_correction_fails_the_step() {
    let env = environment(Options::new(2, 1), |call| {
        if call.role != "architect" {
            return reply_per_task(call);
        }
        let mut plan = three_task_plan();
        plan["repos"][0]["tasks"].as_array_mut().unwrap().remove(0);
        plan["repos"][0]["tasks"][1]["dependsOn"] = json!([]);
        Behavior::Reply(plan.to_string())
    })
    .await;
    let id = approved_feature_with(&env, "Plan malo", None, &workflow_with_architect()).await;
    env.engine.start_feature(&id).await.unwrap();
    until(&env.hub, || async {
        let feature = detail(&env, &id).await;
        feature.status == FeatureStatus::Blocked || feature.status == FeatureStatus::Failed
    })
    .await;
    assert_eq!(env.dev.prompts("architect").len(), 2);
    assert!(env.dev.prompts("developer").is_empty());
}
