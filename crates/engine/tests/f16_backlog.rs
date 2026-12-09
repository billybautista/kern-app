#![allow(clippy::unwrap_used, clippy::expect_used)]

//! F-16c and F-16d: the tasks of a confirmed backlog, from start to delivery.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, BoxFuture, FakeProvider,
    PermissionMode, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{
    EngineConfig, EngineHandle, KernStepContext, KernStepKind, KernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskResponse};
use serde_json::json;
use store::{ChatPermission, NewChat, NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

fn fake_gh_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("git")
        .join("tests")
        .join("fixtures")
        .join("fake-gh.sh")
}

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn integration_dir(repo: &Path) -> PathBuf {
    let list = git_ok(repo, &["worktree", "list", "--porcelain"]);
    let entry = list
        .split("\n\n")
        .find(|entry| {
            entry
                .lines()
                .any(|line| line.starts_with("branch refs/heads/kern/session-"))
        })
        .expect("integration worktree");
    PathBuf::from(
        entry
            .lines()
            .next()
            .unwrap()
            .strip_prefix("worktree ")
            .unwrap(),
    )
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

fn test_git_config(worktrees_root: &Path, gh_state: &Path) -> GitConfig {
    GitConfig::new(worktrees_root)
        .with_gh_bin(fake_gh_path())
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env("FAKE_GH_STATE_DIR", gh_state.to_string_lossy().into_owned())
}

fn simple_turn_jsonl(text: &str) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-agent".to_owned(),
        final_text: text.to_owned(),
        structured_output: None,
    })
    .unwrap()
}

type OnTurnHook = Arc<dyn Fn(&str, &Path, usize) + Send + Sync>;

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct SessionMeta {
    role: String,
    instructions: String,
    writable_roots: Vec<PathBuf>,
    permission: PermissionMode,
}

/// Programmable spy provider that wraps `FakeProvider` and executes an optional
/// side-effect callback (`on_turn`) with the session's `working_dir` and `role`.
#[derive(Clone)]
struct ProgrammableProvider {
    inner: FakeProvider,
    session_dirs: Arc<Mutex<std::collections::HashMap<String, (String, PathBuf)>>>,
    turn_log: Arc<Mutex<Vec<(String, String)>>>,
    session_log: Arc<Mutex<Vec<SessionMeta>>>,
    on_turn: Option<OnTurnHook>,
}

impl ProgrammableProvider {
    fn new(inner: FakeProvider) -> Self {
        Self {
            inner,
            session_dirs: Arc::new(Mutex::new(std::collections::HashMap::new())),
            turn_log: Arc::new(Mutex::new(Vec::new())),
            session_log: Arc::new(Mutex::new(Vec::new())),
            on_turn: None,
        }
    }

    fn turns_for_role(&self, role: &str) -> Vec<String> {
        self.turn_log
            .lock()
            .unwrap()
            .iter()
            .filter(|(r, _)| r == role)
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn with_on_turn(mut self, f: impl Fn(&str, &Path, usize) + Send + Sync + 'static) -> Self {
        self.on_turn = Some(Arc::new(f));
        self
    }
}

impl AgentProvider for ProgrammableProvider {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn display_name(&self) -> &str {
        self.inner.display_name()
    }
    fn models(&self) -> Vec<ProviderModel> {
        self.inner.models()
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        self.inner.status()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        let dir = request.working_dir.clone();
        let meta = SessionMeta {
            role: role.clone(),
            instructions: request.instructions.clone(),
            writable_roots: request.writable_roots.clone(),
            permission: request.permission_mode,
        };
        let map = Arc::clone(&self.session_dirs);
        let session_log = Arc::clone(&self.session_log);
        let fut = self.inner.open_session(request);
        Box::pin(async move {
            let handle = fut.await?;
            map.lock().unwrap().insert(handle.id.clone(), (role, dir));
            session_log.lock().unwrap().push(meta);
            Ok(handle)
        })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let role = request.role.clone();
        let dir = request.working_dir.clone();
        let meta = SessionMeta {
            role: role.clone(),
            instructions: request.instructions.clone(),
            writable_roots: request.writable_roots.clone(),
            permission: request.permission_mode,
        };
        let map = Arc::clone(&self.session_dirs);
        let session_log = Arc::clone(&self.session_log);
        let fut = self.inner.resume_session(session_id, request);
        Box::pin(async move {
            let handle = fut.await?;
            map.lock().unwrap().insert(handle.id.clone(), (role, dir));
            session_log.lock().unwrap().push(meta);
            Ok(handle)
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let (role, dir) = self
            .session_dirs
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
            .unwrap_or_else(|| ("unknown".to_owned(), PathBuf::new()));
        let count = {
            let mut log = self.turn_log.lock().unwrap();
            log.push((role.clone(), input.prompt.clone()));
            log.iter().filter(|(r, _)| r == &role).count()
        };
        if let Some(cb) = &self.on_turn {
            cb(&role, &dir, count);
        }
        self.inner.start_turn(session, input)
    }
    fn steer_turn(
        &self,
        session: &SessionHandle,
        message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.steer_turn(session, message)
    }
    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.interrupt_turn(session)
    }
    fn respond_to_request(
        &self,
        session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.respond_to_request(session, response)
    }
    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.close(session)
    }
}

struct StubKernRunner {
    pass: bool,
    finding: String,
    calls: AtomicUsize,
    store: Option<Store>,
}

impl KernStepRunner for StubKernRunner {
    fn run(&self, ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let pass = self.pass;
        let finding = format!("{} (run {n})", self.finding);
        let store = self.store.clone();
        Box::pin(async move {
            if pass {
                if let Some(store) = store {
                    let rows: Vec<store::VerificationResultRecord> = ctx
                        .repos
                        .iter()
                        .map(|repo| store::VerificationResultRecord {
                            id: store::new_row_id(),
                            feature_id: ctx.feature_id.clone(),
                            repo_id: repo.repo_id.clone(),
                            step_id: ctx.step_id.clone(),
                            cycle: ctx.cycle,
                            check_name: Some("test".to_owned()),
                            command: Some("stub-test".to_owned()),
                            status: "passed".to_owned(),
                            diagnosis: None,
                            log_ref: None,
                            created_at: String::new(),
                        })
                        .collect();
                    let _ = store.insert_verification_results(&rows).await;
                }
                StepResult::Passed {
                    output: Some(json!({"ok": true})),
                }
            } else {
                StepResult::Failed {
                    findings: vec![finding],
                }
            }
        })
    }
}

const WORKFLOW: &str = "\
name: Backlog flow
description: Developer, checks, delivery approval, commit, pull request and manual verification.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: dev_p
    permissions: read
    responsibility: Write the brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Implement the task in its worktree.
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
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
  - id: manual_verification
    kern: manual_verification
    on_failure:
      go_to: developer
      max_cycles: 2
";

fn item(key: &str, depends_on: &[&str], path: &str) -> protocol::BacklogItem {
    protocol::BacklogItem {
        key: key.to_owned(),
        title: format!("Task {key}"),
        summary: "Add a file".to_owned(),
        criteria: vec!["The file passes `stub-test`".to_owned()],
        zones: vec![protocol::BacklogZone {
            repo: "app".to_owned(),
            paths: vec![path.to_owned()],
        }],
        depends_on: depends_on.iter().map(|k| (*k).to_owned()).collect(),
        size: protocol::TaskSizeInfo::Small,
        stage: None,
        feature_id: None,
        developer_plan: Vec::new(),
    }
}

struct Session {
    dir: tempfile::TempDir,
    store: Store,
    engine: EngineHandle,
    thread: String,
    features: Vec<String>,
}

/// A project with one repository and a session whose backlog was just confirmed.
async fn confirmed(
    dev: ProgrammableProvider,
    runner: impl FnOnce(Store) -> Arc<dyn KernStepRunner>,
    items: Vec<protocol::BacklogItem>,
) -> Session {
    confirmed_in(None, dev, runner, items).await
}

/// Same, in a project that has its own workflow.
async fn confirmed_in(
    project_workflow: Option<String>,
    dev: ProgrammableProvider,
    runner: impl FnOnce(Store) -> Arc<dyn KernStepRunner>,
    items: Vec<protocol::BacklogItem>,
) -> Session {
    setup(project_workflow, dev, runner, items, &[("app", None)]).await
}

async fn confirmed_in_repos(
    dev: ProgrammableProvider,
    runner: impl FnOnce(Store) -> Arc<dyn KernStepRunner>,
    items: Vec<protocol::BacklogItem>,
    repos: &[(&str, Option<&str>)],
) -> Session {
    setup(None, dev, runner, items, repos).await
}

async fn setup(
    project_workflow: Option<String>,
    dev: ProgrammableProvider,
    runner: impl FnOnce(Store) -> Arc<dyn KernStepRunner>,
    items: Vec<protocol::BacklogItem>,
    repos: &[(&str, Option<&str>)],
) -> Session {
    let dir = tempfile::tempdir().unwrap();
    let repositories: Vec<_> = repos
        .iter()
        .map(|(name, install)| NewRepository {
            name: (*name).to_owned(),
            path: init_temp_repo(dir.path(), name)
                .to_string_lossy()
                .into_owned(),
            stack: RepoStack::Rust,
            package_manager: None,
            commands: RepoCommands {
                install: install.map(str::to_owned),
                ..Default::default()
            },
            port: None,
            env_files: vec![],
        })
        .collect();
    let repo_path = dir.path().join(repos[0].0);
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    std::fs::create_dir_all(&gh_state).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Backlog WS".to_owned(),
            root_path: None,
            repositories,
        })
        .await
        .unwrap();

    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(dev)]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg.kern_runner = runner(store.clone());
    cfg.setter_provider = Some("dev_p".to_owned());
    cfg.backlog_workflow = Some(WORKFLOW.to_owned());
    let engine = EngineHandle::new(cfg);

    let project = store
        .create_project(
            &ws.workspace.id,
            "Tienda",
            None,
            Some(
                &ws.repositories
                    .iter()
                    .map(|repo| repo.id.clone())
                    .collect::<Vec<_>>(),
            ),
        )
        .await
        .unwrap();
    if project_workflow.is_some() {
        let update = store::ProjectUpdate {
            workflow_yaml: project_workflow,
            ..store::ProjectUpdate::default()
        };
        store.update_project(&project.id, update).await.unwrap();
    }
    let chat = store
        .create_chat_in_project(
            NewChat {
                id: None,
                workspace_id: Some(ws.workspace.id.clone()),
                repo_id: None,
                provider: "dev_p".to_owned(),
                model: None,
                effort: None,
                permission: ChatPermission::ReadOnly,
                title: "Reportes".to_owned(),
                working_dir: repo_path.to_string_lossy().into_owned(),
                worktree_branch: None,
            },
            Some(&project.id),
        )
        .await
        .unwrap();
    let thread = store.thread_of_chat(&chat.id).await.unwrap().id;
    engine
        .save_thread_backlog(protocol::ThreadBacklogSaveParams {
            thread_id: thread.clone(),
            items,
        })
        .await
        .unwrap();
    let confirmed = engine.approve_thread_backlog(&thread, 1).await.unwrap();
    let features: Vec<String> = confirmed
        .items
        .iter()
        .map(|item| item.feature_id.clone().unwrap())
        .collect();

    Session {
        dir,
        store,
        engine,
        thread,
        features,
    }
}

fn passing(store: Store) -> Arc<dyn KernStepRunner> {
    Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store),
    })
}

/// Runs the scheduler until `done` says so.
async fn drive<F, Fut>(session: &Session, mut done: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let started = std::time::Instant::now();
    loop {
        session.engine.run_backlogs().await.unwrap();
        if done().await {
            return;
        }
        let mut seen = Vec::new();
        for feature in &session.features {
            let status = session.store.get_feature(feature).await.unwrap().status;
            let steps = session.store.list_feature_steps(feature).await.unwrap();
            seen.push((
                status,
                steps
                    .into_iter()
                    .map(|step| (step.step_id, step.findings_json))
                    .collect::<Vec<_>>(),
            ));
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{seen:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn all_completed(store: &Store, features: &[String]) -> bool {
    for feature in features {
        if store.get_feature(feature).await.unwrap().status != "completed" {
            return false;
        }
    }
    true
}

#[tokio::test]
async fn a_confirmed_backlog_runs_in_order_and_is_delivered_once() {
    delivered_once(None).await;
}

#[tokio::test]
async fn ac_7_the_workflow_of_the_project_is_delivered_once_per_stage() {
    delivered_once(Some(
        WORKFLOW.replace("name: Backlog flow", "name: Del proyecto"),
    ))
    .await;
}

async fn delivered_once(project_workflow: Option<String>) {
    let expected = match project_workflow {
        Some(_) => "Del proyecto",
        None => "Backlog flow",
    };
    // The second task must find the work of the first one in its worktree.
    let saw_first = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&saw_first);
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("Done")).with_id("dev_p"),
    )
    .with_on_turn(move |_, working_dir, count| {
        let file = if count == 1 {
            "api/one.txt"
        } else {
            saw.store(working_dir.join("api/one.txt").exists(), Ordering::SeqCst);
            "web/two.txt"
        };
        let path = working_dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "done\n").unwrap();
    });
    let session = confirmed_in(
        project_workflow,
        dev,
        passing,
        vec![item("api", &[], "api"), item("web", &["api"], "web")],
    )
    .await;
    let Session {
        dir,
        store,
        engine,
        thread,
        features,
    } = &session;
    let (thread, bare, repo_path) = (
        thread.clone(),
        dir.path().join("app.git"),
        dir.path().join("app"),
    );
    drive(&session, || all_completed(store, features)).await;

    assert!(saw_first.load(Ordering::SeqCst));
    for feature in features {
        let detail = engine.get_feature(feature).await.unwrap();
        assert_eq!(detail.workflow.unwrap().name, expected);
        assert!(detail.size.is_none());
    }
    // No approval was asked, and nothing left the machine.
    for feature in features {
        assert_eq!(store.count_pending_human_tasks(feature).await.unwrap(), 0);
    }
    assert_eq!(git_ok(&bare, &["branch", "--list", "kern/*", "feat/*"]), "");
    assert_eq!(git_ok(&repo_path, &["status", "--porcelain"]), "");

    let stage = engine.thread_delivery(&thread).await.unwrap();
    assert!(stage.ready, "{stage:?}");
    assert_eq!(stage.wave_seconds.len(), 2);
    let approve = |heads, verified| protocol::ThreadDeliveryApproveParams {
        thread_id: thread.clone(),
        heads,
        verified,
    };
    assert!(
        engine
            .approve_thread_delivery(approve(stage.heads.clone(), false))
            .await
            .is_err()
    );
    // A new draft may describe the next stage, but cannot confirm it before delivery.
    let mut items = engine
        .thread_backlog(&thread)
        .await
        .unwrap()
        .backlog
        .unwrap()
        .items;
    let mut next = item("next", &["web"], "next");
    next.stage = Some("Second".to_owned());
    items.push(next);
    let draft = store
        .save_thread_backlog(
            &thread,
            &serde_json::to_string(&items).unwrap(),
            &json!({ "stages": [
            { "name": "First", "summary": "Existing work" },
            { "name": "Second", "summary": "Pending confirmation" }
        ] })
            .to_string(),
        )
        .await
        .unwrap();
    assert!(
        engine
            .approve_thread_backlog(&thread, draft.version.try_into().unwrap())
            .await
            .is_err()
    );

    let integration = integration_dir(&repo_path);
    git_ok(
        &integration,
        &["commit", "--allow-empty", "-m", "Change after verification"],
    );
    let stale = engine.thread_delivery(&thread).await.unwrap();
    assert_eq!(stale.tasks.len(), 2);
    assert!(!stale.ready);
    assert_ne!(stale.heads, stage.heads);
    assert!(
        engine
            .approve_thread_delivery(approve(stale.heads, true))
            .await
            .is_err()
    );

    engine.verify_thread_delivery(&thread).await.unwrap();
    let previous_heads = stage.heads;
    let stage = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let stage = engine.thread_delivery(&thread).await.unwrap();
            assert!(stage.verification_error.is_none(), "{stage:?}");
            if stage.ready {
                break stage;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        engine
            .approve_thread_delivery(approve(previous_heads, true))
            .await
            .is_err()
    );
    let delivered = engine
        .approve_thread_delivery(approve(stage.heads.clone(), true))
        .await
        .unwrap();
    assert_eq!(delivered.prs.len(), 1);
    let pushed = git_ok(
        &bare,
        &["ls-tree", "-r", "--name-only", &stage.heads[0].sha],
    );
    assert!(pushed.contains("api/one.txt") && pushed.contains("web/two.txt"));

    // A problem found afterwards is a new task; the approval does not cover it.
    let reopened = engine
        .reject_thread_delivery(protocol::ThreadDeliveryRejectParams {
            thread_id: thread.clone(),
            key: "web".to_owned(),
            note: "Falta el total".to_owned(),
        })
        .await
        .unwrap();
    assert!(!reopened.ready);
    assert_eq!(reopened.tasks.len(), 3);
    let draft = engine
        .thread_backlog(&thread)
        .await
        .unwrap()
        .backlog
        .unwrap();
    assert!(draft.approved_at.is_none());
    assert!(
        draft
            .items
            .iter()
            .any(|item| item.key == "next" && item.feature_id.is_none())
    );
    assert!(
        draft
            .items
            .iter()
            .any(|item| item.key == "web-fix-1" && item.feature_id.is_some())
    );
}

/// Fails the first verification of what was integrated, like a task that breaks another.
struct BreaksOnce {
    store: Store,
    broke: AtomicBool,
}

impl KernStepRunner for BreaksOnce {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        if ctx.step_id.starts_with("integration:") && !self.broke.swap(true, Ordering::SeqCst) {
            return Box::pin(async {
                StepResult::Failed {
                    findings: vec!["se rompió el reporte".to_owned()],
                }
            });
        }
        let inner = passing(self.store.clone());
        Box::pin(async move { inner.run(ctx, kind).await })
    }
}

#[tokio::test]
async fn risks_and_files_outside_the_zone_stop_and_a_broken_merge_goes_back() {
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns(vec![simple_turn_jsonl("Done"), simple_turn_jsonl("Fixed")])
            .with_id("dev_p"),
    )
    .with_on_turn(|_, working_dir, count| {
        // A migration is a risk, and `other.txt` is outside the zone.
        for file in ["db/migrations/0001_x.sql", "other.txt"] {
            let path = working_dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("turn {count}\n")).unwrap();
        }
    });
    let session = confirmed(
        dev.clone(),
        |store| {
            Arc::new(BreaksOnce {
                store,
                broke: AtomicBool::new(false),
            })
        },
        vec![item("db", &[], "db")],
    )
    .await;
    let feature = session.features[0].clone();
    let mut asked = Vec::new();
    let started = std::time::Instant::now();
    while session.store.get_feature(&feature).await.unwrap().status != "completed" {
        session.engine.run_backlogs().await.unwrap();
        let pending = session.store.list_inbox(Default::default()).await.unwrap();
        for task in pending {
            if task.step != "workflow" {
                asked.push(task.step.clone());
                session
                    .store
                    .respond_human_task(
                        &task.id,
                        HumanTaskResponse {
                            selected_option: Some("approve".to_owned()),
                            text: None,
                            data: None,
                        },
                        None,
                    )
                    .await
                    .unwrap();
                session.engine.notify_task_resolved(&feature, &task.id);
            }
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{asked:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(asked.contains(&"delivery_approval".to_owned()), "{asked:?}");
    assert!(
        asked.contains(&"manual_verification".to_owned()),
        "{asked:?}"
    );
    // The broken merge sent the Developer back, with the log.
    let prompts = dev.turns_for_role("developer");
    assert!(prompts.len() == 2 && prompts[1].contains("se rompió el reporte"));
}

fn writing_developer() -> ProgrammableProvider {
    ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("Done")).with_id("dev_p"),
    )
    .with_on_turn(|_, working_dir, count| {
        let path = working_dir.join(format!("web/{count}.txt"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "done\n").unwrap();
    })
}

async fn pending_of(session: &Session, feature: &str, step: &str) -> bool {
    session
        .store
        .find_pending_task(feature, step)
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
async fn ac_7_the_workflow_of_the_project_still_stops_on_risk_before_writing() {
    let mut risky = item("db", &[], "db");
    risky.summary = "Add a migration".to_owned();
    stops_on_risk_before_writing(risky).await;
}

#[tokio::test]
async fn ac_7_a_risk_only_in_the_zone_also_stops_before_writing() {
    // Nothing in the summary or the criteria: only the folders it may touch.
    let risky = item("db", &[], "db/migrations");
    stops_on_risk_before_writing(risky).await;
}

async fn stops_on_risk_before_writing(risky: protocol::BacklogItem) {
    let workflow = WORKFLOW.replace("name: Backlog flow", "name: Del proyecto");
    let dev = writing_developer();
    let session = confirmed_in(
        Some(workflow),
        dev.clone(),
        passing,
        vec![
            risky,
            item("report", &["db"], "db"),
            item("web", &[], "web"),
        ],
    )
    .await;
    let (db, report, web) = (
        session.features[0].clone(),
        session.features[1].clone(),
        session.features[2].clone(),
    );
    drive(&session, || async {
        pending_of(&session, &db, "developer").await
            && all_completed(&session.store, std::slice::from_ref(&web)).await
    })
    .await;

    // Only the independent task wrote.
    assert_eq!(dev.turns_for_role("developer").len(), 1);
    let started = session.engine.get_feature(&web).await.unwrap();
    assert_eq!(started.workflow.unwrap().name, "Del proyecto");

    let question = session
        .store
        .find_pending_task(&db, "developer")
        .await
        .unwrap()
        .unwrap();
    session
        .store
        .respond_human_task(
            &question.id,
            HumanTaskResponse {
                selected_option: Some("reject".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    session.engine.notify_task_resolved(&db, &question.id);
    drive(&session, || async {
        session.store.get_feature(&db).await.unwrap().status == "blocked"
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 1);
    let dependent = session.store.get_feature(&report).await.unwrap();
    assert!(dependent.workflow_started_at.is_none());
}

#[tokio::test]
async fn ac_7_missing_evidence_stops_the_task_and_its_dependents() {
    let mut unproven = item("web", &[], "web");
    unproven.criteria = vec!["The report passes `never-run`".to_owned()];
    let session = confirmed_in(
        Some(WORKFLOW.to_owned()),
        writing_developer(),
        passing,
        vec![unproven, item("chart", &["web"], "web")],
    )
    .await;
    let (web, chart) = (session.features[0].clone(), session.features[1].clone());
    drive(&session, || async {
        session.store.get_feature(&web).await.unwrap().status == "blocked"
    })
    .await;
    let dependent = session.store.get_feature(&chart).await.unwrap();
    assert!(dependent.workflow_started_at.is_none());
    let bare = session.dir.path().join("app.git");
    assert_eq!(git_ok(&bare, &["branch", "--list", "kern/*", "feat/*"]), "");
}

#[tokio::test]
async fn an_install_error_after_merging_rolls_back_every_repo() {
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("Done")).with_id("dev_p"),
    )
    .with_on_turn(|_, working_dir, _| {
        std::fs::write(working_dir.join("change.txt"), "new content").unwrap();
    });
    let mut task = item("both", &[], "change.txt");
    task.zones.push(protocol::BacklogZone {
        repo: "service".to_owned(),
        paths: vec!["change.txt".to_owned()],
    });
    let session = confirmed_in_repos(
        dev,
        passing,
        vec![task],
        &[("app", None), ("service", Some("test ! -e change.txt"))],
    )
    .await;
    let feature = &session.features[0];
    drive(&session, || async {
        let row = session.store.get_feature(feature).await.unwrap();
        matches!(row.status.as_str(), "blocked" | "failed")
    })
    .await;

    for repo in ["app", "service"] {
        let repo = session.dir.path().join(repo);
        let integrated = integration_dir(&repo);
        assert_eq!(
            git_ok(&integrated, &["rev-parse", "HEAD"]),
            git_ok(&repo, &["rev-parse", "HEAD"])
        );
        assert!(!integrated.join("change.txt").exists());
    }
    assert_eq!(
        session
            .store
            .integration_state(&session.thread)
            .await
            .unwrap(),
        (None, None)
    );
}

struct CaptureIntegration {
    store: Store,
    browser_runs: Arc<Mutex<Vec<String>>>,
}

impl KernStepRunner for CaptureIntegration {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        if ctx.step_id.starts_with("integration:")
            && kind == KernStepKind::BrowserTests
            && ctx
                .repos
                .iter()
                .map(|repo| repo.repo_name.as_str())
                .eq(["app", "service"])
        {
            self.browser_runs
                .lock()
                .unwrap()
                .push(ctx.feature_id.clone());
        }
        let inner = passing(self.store.clone());
        Box::pin(async move { inner.run(ctx, kind).await })
    }
}

#[tokio::test]
async fn a_merge_rechecks_the_browser_suite_of_an_earlier_repo() {
    let browser_runs = Arc::new(Mutex::new(Vec::new()));
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("Done")).with_id("dev_p"),
    )
    .with_on_turn(|_, working_dir, _| {
        std::fs::write(working_dir.join("change.txt"), "new content").unwrap();
    });
    let app = item("app", &[], "change.txt");
    let mut service = item("service", &["app"], "change.txt");
    service.zones[0].repo = "service".to_owned();
    let session = confirmed_in_repos(
        dev,
        |store| {
            Arc::new(CaptureIntegration {
                store,
                browser_runs: browser_runs.clone(),
            })
        },
        vec![app, service],
        &[("app", None), ("service", None)],
    )
    .await;
    drive(&session, || {
        all_completed(&session.store, &session.features)
    })
    .await;
    assert!(browser_runs.lock().unwrap().contains(&session.features[0]));
}
