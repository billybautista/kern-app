#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestKind, AgentRequestResponse, AuthState,
    BoxFuture, FakeProvider, PermissionMode, ProviderCapabilities, ProviderModel, ProviderRegistry,
    ProviderStatus, RedactedEventSender, SessionHandle, SessionId, SessionRequest, TurnInput,
    TurnStream,
};
use engine::{
    CrashPoint, EngineConfig, EngineEvents, EngineHandle, FeatureNotification, KernStepContext,
    KernStepKind, KernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskResponse};
use protocol::{
    FeatureApplyWorkflowParams, FeatureCreateParams, FeatureStatus, StepExecutionStatus,
};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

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

fn valid_brief_jsonl(repo_name: &str) -> String {
    let brief = json!({
        "affectedRepos": [
            {"repo": repo_name, "reason": "Implements feature", "changes": ["Add feature file"]}
        ],
        "summary": "Implements requested feature cleanly.",
        "useCases": [
            {"title": "Primary flow", "description": "Works end to end", "edgeCase": false},
            {"title": "Empty input", "description": "Rejects an empty request", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Feature passes `stub-test`", "verification": "integration"}
        ],
        "questions": []
    });
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-setter".to_owned(),
        final_text: brief.to_string(),
        structured_output: Some(brief),
    })
    .unwrap()
}

fn simple_turn_jsonl(text: &str) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-agent".to_owned(),
        final_text: text.to_owned(),
        structured_output: None,
    })
    .unwrap()
}

fn permission_then_complete_jsonl(text: &str) -> String {
    let req = serde_json::to_string(&AgentEvent::Request {
        request_id: "perm-1".to_owned(),
        kind: AgentRequestKind::Permission,
        title: "Run codegen".to_owned(),
        details: Some("Generate client code".to_owned()),
        payload: json!({"cmd": "codegen"}),
    })
    .unwrap();
    let done = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-dev".to_owned(),
        final_text: text.to_owned(),
        structured_output: None,
    })
    .unwrap();
    format!("{req}\n{done}")
}

type OnTurnHook = Arc<dyn Fn(&str, &Path, usize) + Send + Sync>;

#[derive(Clone, Debug)]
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

    fn with_on_turn(mut self, f: impl Fn(&str, &Path, usize) + Send + Sync + 'static) -> Self {
        self.on_turn = Some(Arc::new(f));
        self
    }

    fn sessions_for_role(&self, role: &str) -> Vec<SessionMeta> {
        self.session_log
            .lock()
            .unwrap()
            .iter()
            .filter(|meta| meta.role == role)
            .cloned()
            .collect()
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

    fn request_responses_all(&self) -> Vec<AgentRequestResponse> {
        let keys: Vec<String> = self.session_dirs.lock().unwrap().keys().cloned().collect();
        let mut out = Vec::new();
        for sid in keys {
            out.extend(self.inner.request_responses(&sid));
        }
        out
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

#[derive(Default)]
struct RecordingEvents {
    events: Mutex<Vec<FeatureNotification>>,
}

impl RecordingEvents {
    fn snapshot(&self) -> Vec<FeatureNotification> {
        self.events.lock().unwrap().clone()
    }
}

impl EngineEvents for RecordingEvents {
    fn publish(&self, notification: FeatureNotification) {
        self.events.lock().unwrap().push(notification);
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

async fn wait_until<F, Fut>(timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if f().await {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for engine condition"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

const TEST_WORKFLOW_YAML: &str = "\
name: E2E Test Flow
description: Full test workflow with plan approval, write agent, checks, reviewer, delivery, commit and PR.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Read repo and write brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Implement feature in worktree.
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review changes.
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: plan_approval
    approval: plan
  - id: developer
    agent: developer
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 2
  - id: reviewer
    agent: reviewer
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
";

#[tokio::test]
async fn e2e_workflow_runs_steps_approvals_permissions_delivery_edit_and_completes() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "E2E WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let repo_id = ws.repositories[0].id.clone();

    let setter_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let dev_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(permission_then_complete_jsonl("Implemented app feature"))
            .with_id("dev_p"),
    )
    .with_on_turn(|role, working_dir, _| {
        if role == "developer" {
            std::fs::write(
                working_dir.join("feature.rs"),
                "pub fn feature() -> i32 { 42 }\n",
            )
            .unwrap();
        }
    });
    let rev_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("{\"findings\":[]}")).with_id("rev_p"),
    );

    let providers = ProviderRegistry::new(vec![
        Arc::new(setter_p),
        Arc::new(dev_p.clone()),
        Arc::new(rev_p),
    ]);
    let events = Arc::new(RecordingEvents::default());
    let kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });

    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&wt_root, &gh_state),
    );
    cfg.events = events.clone();
    cfg.kern_runner = kern_runner;
    cfg.setter_provider = Some("setter_p".to_owned());
    let engine = EngineHandle::new(cfg);

    // 1. Create feature -> Setter produces brief v1.
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Build E2E Feature".to_owned(),
            description: "End to end engine run".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&feat.id, Some(1))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&feat.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;

    // 2. Approve brief, apply workflow, start feature.
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(TEST_WORKFLOW_YAML.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();

    // 3. Approve plan_approval.
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "plan_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert_eq!(
        engine.get_feature(&feat.id).await.unwrap().status,
        FeatureStatus::WaitingForUser
    );
    let plan_task = store
        .find_pending_task(&feat.id, "plan_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &plan_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat.id, &plan_task.id);

    // 4. Developer emits a Permission request -> approve it!
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "developer")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let perm_task = store
        .find_pending_task(&feat.id, "developer")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(perm_task.kind, HumanTaskKind::Permission);
    store
        .respond_human_task(
            &perm_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat.id, &perm_task.id);

    // 5. Delivery approval with EDITED commit message and PR title (AC-14)!
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_task = store
        .find_pending_task(&feat.id, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(del_task.kind, HumanTaskKind::DeliveryApproval);

    store
        .respond_human_task(
            &del_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: Some(json!({
                    "repos": [{
                        "repoId": repo_id,
                        "commitMessage": "feat(app): edited commit message",
                        "prTitle": "Edited PR Title from User",
                        "prBody": "Edited PR body text"
                    }]
                })),
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat.id, &del_task.id);

    // 6. Wait for completion.
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let final_detail = engine.get_feature(&feat.id).await.unwrap();
    assert_eq!(final_detail.status, FeatureStatus::Completed);
    assert!(
        final_detail
            .steps
            .iter()
            .all(|s| s.status == StepExecutionStatus::Done),
        "all steps should be done: {:?}",
        final_detail.steps
    );
    assert_eq!(final_detail.deliveries.len(), 1);
    assert!(final_detail.deliveries[0].commit_sha.is_some());
    assert!(final_detail.deliveries[0].pr_url.is_some());
    assert!(final_detail.durations.execution_ms > 0);

    // Verify permission decision reached FakeProvider.
    let perm_resps = dev_p.request_responses_all();
    assert_eq!(perm_resps.len(), 1);
    assert_eq!(perm_resps[0].request_id, "perm-1");

    // Verify commit used edited commit message and PR used edited title!
    let wt_path = PathBuf::from(&final_detail.worktrees[0].path);
    let last_commit_msg = git_ok(&wt_path, &["log", "-1", "--format=%B"]);
    assert!(
        last_commit_msg.contains("feat(app): edited commit message"),
        "commit msg: {last_commit_msg}"
    );
    let pr_view = Command::new(fake_gh_path())
        .args(["pr", "view", "1", "--json", "title,body"])
        .current_dir(&wt_path)
        .env("FAKE_GH_STATE_DIR", &gh_state)
        .output()
        .unwrap();
    let pr_json: Value = serde_json::from_slice(&pr_view.stdout).unwrap();
    assert_eq!(pr_json["title"], json!("Edited PR Title from User"));
    assert_eq!(pr_json["body"], json!("Edited PR body text"));

    // Verify feature.event and feature.updated notifications were emitted.
    let recorded = events.snapshot();
    assert!(
        recorded
            .iter()
            .any(|n| matches!(n, FeatureNotification::FeatureEvent(_)))
    );
    assert!(
        recorded
            .iter()
            .any(|n| matches!(n, FeatureNotification::FeatureUpdated(_)))
    );
}

#[tokio::test]
async fn restart_recovery_mid_step_skips_completed_turn_reuses_task_and_no_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let db_path = dir.path().join("kern.db");
    let store = Store::open(&db_path).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Restart WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    let simple_wf = "\
name: Restart Flow
description: Tests restart recovery at 3 crash points.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Code.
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
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
";

    let setter_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let dev_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("Done coding")).with_id("dev_p"),
    )
    .with_on_turn(|role, working_dir, _| {
        if role == "developer" {
            std::fs::write(working_dir.join("work.txt"), "hello restart\n").unwrap();
        }
    });

    let providers = ProviderRegistry::new(vec![Arc::new(setter_p), Arc::new(dev_p.clone())]);

    // Crash 1: right after developer turn finishes and BEFORE final checkpoint!
    let crashed_1 = Arc::new(AtomicBool::new(false));
    let c1_flag = Arc::clone(&crashed_1);
    let mut cfg1 = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&wt_root, &gh_state),
    );
    cfg1.setter_provider = Some("setter_p".to_owned());
    cfg1.kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });
    cfg1.crash_hook = Some(Arc::new(move |pt| {
        if matches!(pt, CrashPoint::AfterAgentTurnBeforeCheckpoint { step_id, .. } if step_id == "developer")
        {
            c1_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine1 = EngineHandle::new(cfg1);

    let feat = engine1
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Crash Recovery".to_owned(),
            description: "Survives 3 crashes".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&feat.id, Some(1))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&feat.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;

    engine1.brief_approve(&feat.id, 1).await.unwrap();
    engine1
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(simple_wf.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine1.start_feature(&feat.id).await.unwrap();

    // Wait for Crash 1 to fire!
    wait_until(Duration::from_secs(5), || async {
        crashed_1.load(Ordering::SeqCst)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(dev_p.turns_for_role("developer").len(), 1);
    drop(engine1);

    // Crash 2: build NEW EngineHandle over the SAME DB, crash right after delivery_approval task is created!
    let crashed_2 = Arc::new(AtomicBool::new(false));
    let c2_flag = Arc::clone(&crashed_2);
    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&wt_root, &gh_state),
    );
    cfg2.setter_provider = Some("setter_p".to_owned());
    cfg2.kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });
    cfg2.crash_hook = Some(Arc::new(move |pt| {
        if matches!(pt, CrashPoint::AfterApprovalTaskCreated { step_id } if step_id == "delivery_approval")
        {
            c2_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();

    wait_until(Duration::from_secs(5), || async {
        crashed_2.load(Ordering::SeqCst)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Developer turn was NOT re-sent!
    assert_eq!(
        dev_p.turns_for_role("developer").len(),
        1,
        "completed agent turn must not be re-sent on restart"
    );
    let pending_del_1 = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(pending_del_1.len(), 1);
    let delivery_task_id = pending_del_1[0].id.clone();
    drop(engine2);

    // Crash 3: build NEW EngineHandle, resume (must reuse delivery task without creating a 2nd one!),
    // then crash right after commit + push and BEFORE pull_request!
    let crashed_3 = Arc::new(AtomicBool::new(false));
    let c3_flag = Arc::clone(&crashed_3);
    let mut cfg3 = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&wt_root, &gh_state),
    );
    cfg3.setter_provider = Some("setter_p".to_owned());
    cfg3.kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });
    cfg3.crash_hook = Some(Arc::new(move |pt| {
        if matches!(pt, CrashPoint::AfterCommitAndPushBeforePr { step_id } if step_id == "commit") {
            c3_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine3 = EngineHandle::new(cfg3);
    engine3.resume_all_on_startup().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Confirm NO second delivery approval task was created!
    let pending_del_2 = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(pending_del_2.len(), 1);
    assert_eq!(pending_del_2[0].id, delivery_task_id);

    // Approve delivery -> commits & pushes, then triggers Crash 3!
    store
        .respond_human_task(
            &delivery_task_id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine3.notify_task_resolved(&feat.id, &delivery_task_id);

    wait_until(Duration::from_secs(5), || async {
        crashed_3.load(Ordering::SeqCst)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(engine3);

    // Final boot (no crash hooks): resumes, reconciles commit/push (no duplicates!), opens PR, completes!
    let mut cfg4 = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&wt_root, &gh_state),
    );
    cfg4.setter_provider = Some("setter_p".to_owned());
    cfg4.kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });
    let engine4 = EngineHandle::new(cfg4);
    engine4.resume_all_on_startup().await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine4.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let final_detail = engine4.get_feature(&feat.id).await.unwrap();
    assert_eq!(final_detail.status, FeatureStatus::Completed);
    assert_eq!(dev_p.turns_for_role("developer").len(), 1);

    // Exactly 1 commit ahead of base_sha and 1 PR!
    let wt_rec = store.list_feature_worktrees(&feat.id).await.unwrap();
    let wt_path = PathBuf::from(&wt_rec[0].path);
    assert_eq!(
        git_ok(
            &wt_path,
            &[
                "rev-list",
                "--count",
                &format!("{}..HEAD", wt_rec[0].base_sha)
            ]
        ),
        "1"
    );
    let pr_list = Command::new(fake_gh_path())
        .args(["pr", "list", "--state", "all", "--json", "number"])
        .current_dir(&wt_path)
        .env("FAKE_GH_STATE_DIR", &gh_state)
        .output()
        .unwrap();
    let prs: Vec<Value> = serde_json::from_slice(&pr_list.stdout).unwrap();
    assert_eq!(prs.len(), 1, "expected exactly 1 PR, got {prs:?}");
}

#[tokio::test]
async fn on_failure_cycles_pass_findings_block_after_max_cycles_and_parallel_features_stay_isolated()
 {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = init_temp_repo(dir.path(), "repo-a");
    let repo_b = init_temp_repo(dir.path(), "repo-b");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Parallel WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![
                NewRepository {
                    name: "repo-a".to_owned(),
                    path: repo_a.to_string_lossy().into_owned(),
                    stack: RepoStack::Rust,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
                NewRepository {
                    name: "repo-b".to_owned(),
                    path: repo_b.to_string_lossy().into_owned(),
                    stack: RepoStack::Rust,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
            ],
        })
        .await
        .unwrap();

    // --- Part 1: on_failure loop with max_cycles: 2 -> runs developer 3 times then blocks ---
    let fail_wf = "\
name: Failure Cycle Test
description: Checks always fail to test on_failure cycles.
repos: [repo-a]
agents:
  - id: setter
    name: Setter
    provider: setter_fail
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_fail
    permissions: write
    responsibility: Fix findings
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
";

    let setter_fail = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("repo-a")).with_id("setter_fail"),
    );
    let dev_fail = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns([
            simple_turn_jsonl("attempt 1"),
            simple_turn_jsonl("attempt 2"),
            simple_turn_jsonl("attempt 3"),
        ])
        .with_id("dev_fail"),
    );
    let providers_fail =
        ProviderRegistry::new(vec![Arc::new(setter_fail), Arc::new(dev_fail.clone())]);

    let mut cfg_fail = EngineConfig::new(
        store.clone(),
        providers_fail,
        test_git_config(&wt_root, &gh_state),
    );
    cfg_fail.setter_provider = Some("setter_fail".to_owned());
    cfg_fail.kern_runner = Arc::new(StubKernRunner {
        pass: false,
        finding: "cargo clippy failed on line 42".to_owned(),
        calls: AtomicUsize::new(0),
        store: None,
    });
    let engine_fail = EngineHandle::new(cfg_fail);

    let f_fail = engine_fail
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Always Failing Checks".to_owned(),
            description: "Tests max_cycles".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .get_feature_brief(&f_fail.id, Some(1))
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&f_fail.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;
    engine_fail.brief_approve(&f_fail.id, 1).await.unwrap();
    engine_fail
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: f_fail.id.clone(),
            yaml: Some(fail_wf.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine_fail.start_feature(&f_fail.id).await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_fail.get_feature(&f_fail.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    let dev_prompts = dev_fail.turns_for_role("developer");
    assert_eq!(
        dev_prompts.len(),
        3,
        "developer must run 3 times (initial + 2 retry cycles)"
    );
    assert!(
        dev_prompts[1].contains("cargo clippy failed on line 42"),
        "cycle 2 prompt must include failure findings: {}",
        dev_prompts[1]
    );
    assert!(
        dev_prompts[2].contains("cargo clippy failed on line 42"),
        "cycle 3 prompt must include failure findings: {}",
        dev_prompts[2]
    );

    let block_tasks = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(f_fail.id.clone()),
        })
        .await
        .unwrap();
    assert!(
        block_tasks
            .iter()
            .any(|t| t.kind == HumanTaskKind::TechnicalBlock),
        "expected technical_block task: {block_tasks:?}"
    );

    // --- Part 2: Two parallel features on the SAME EngineHandle stay completely isolated ---
    let wf_a = "\
name: Parallel A
description: Read-only workflow A
repos: [repo-a]
agents:
  - id: setter
    name: Setter
    provider: setter_par
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: researcher_a
    name: Researcher A
    provider: p_a
    permissions: read
    responsibility: Research A
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: researcher_a
    agent: researcher_a
";
    let wf_b = "\
name: Parallel B
description: Read-only workflow B
repos: [repo-b]
agents:
  - id: setter
    name: Setter
    provider: setter_par
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: researcher_b
    name: Researcher B
    provider: p_b
    permissions: read
    responsibility: Research B
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: researcher_b
    agent: researcher_b
";

    let setter_par = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("repo-a")).with_id("setter_par"),
    );
    let p_a = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("OUTPUT_ALPHA")).with_id("p_a"),
    );
    let p_b = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("OUTPUT_BETA")).with_id("p_b"),
    );
    let providers_par =
        ProviderRegistry::new(vec![Arc::new(setter_par), Arc::new(p_a), Arc::new(p_b)]);

    let mut cfg_par = EngineConfig::new(
        store.clone(),
        providers_par,
        test_git_config(&wt_root, &gh_state),
    );
    cfg_par.setter_provider = Some("setter_par".to_owned());
    let engine_par = EngineHandle::new(cfg_par);

    let fa = engine_par
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Feature Alpha".to_owned(),
            description: "Alpha work".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    let fb = engine_par
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Feature Beta".to_owned(),
            description: "Beta work".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&fa.id, "brief")
            .await
            .unwrap()
            .is_some()
            && store
                .find_pending_task(&fb.id, "brief")
                .await
                .unwrap()
                .is_some()
    })
    .await;

    engine_par.brief_approve(&fa.id, 1).await.unwrap();
    engine_par.brief_approve(&fb.id, 1).await.unwrap();
    engine_par
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: fa.id.clone(),
            yaml: Some(wf_a.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine_par
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: fb.id.clone(),
            yaml: Some(wf_b.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();

    // Start both features simultaneously!
    let (ra, rb) = tokio::join!(
        engine_par.start_feature(&fa.id),
        engine_par.start_feature(&fb.id)
    );
    ra.unwrap();
    rb.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_par.get_feature(&fa.id).await.unwrap().status == FeatureStatus::Completed
            && engine_par.get_feature(&fb.id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let steps_a = store.list_feature_steps(&fa.id).await.unwrap();
    let steps_b = store.list_feature_steps(&fb.id).await.unwrap();
    let out_a = steps_a
        .iter()
        .find(|s| s.step_id == "researcher_a")
        .unwrap()
        .output_json
        .as_deref()
        .unwrap();
    let out_b = steps_b
        .iter()
        .find(|s| s.step_id == "researcher_b")
        .unwrap()
        .output_json
        .as_deref()
        .unwrap();
    assert!(out_a.contains("OUTPUT_ALPHA") && !out_a.contains("OUTPUT_BETA"));
    assert!(out_b.contains("OUTPUT_BETA") && !out_b.contains("OUTPUT_ALPHA"));
}

#[tokio::test]
async fn checkout_guard_blocks_feature_when_agent_writes_outside_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Guard WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    let wf_yaml = "\
name: Guard Flow
description: Detects writes outside worktree.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: rogue_dev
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
";

    let checkout_for_cb = repo_path.clone();
    let setter_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let rogue_dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("I touched outside")).with_id("rogue_dev"),
    )
    .with_on_turn(move |role, _wt_dir, _| {
        if role == "developer" {
            // Misbehaving agent writes directly into the user's original checkout!
            std::fs::write(checkout_for_cb.join("escaped_file.txt"), "bad write\n").unwrap();
        }
    });

    let providers = ProviderRegistry::new(vec![Arc::new(setter_p), Arc::new(rogue_dev)]);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&wt_root, &gh_state),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    let engine = EngineHandle::new(cfg);

    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Rogue Agent Test".to_owned(),
            description: "Tests checkout guard".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(wf_yaml.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    let inbox = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat.id.clone()),
        })
        .await
        .unwrap();
    let block = inbox
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("expected technical_block Human Task");
    assert!(
        block.instructions_md.contains("escaped_file.txt"),
        "technical_block should name affected file: {}",
        block.instructions_md
    );
}

#[tokio::test]
async fn checkout_guard_blocks_feature_when_setter_writes_to_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Setter Guard WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    // --- Part A: Rogue Setter writes to user's checkout during initial brief ---
    let checkout_a = repo_path.clone();
    let rogue_setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("rogue_setter"),
    )
    .with_on_turn(move |role, _dir, _| {
        if role == "setter" {
            std::fs::write(checkout_a.join("setter_escape.txt"), "bad setter write\n").unwrap();
        }
    });
    let mut cfg_a = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(rogue_setter)]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg_a.setter_provider = Some("rogue_setter".to_owned());
    let engine_a = EngineHandle::new(cfg_a);

    let feat_a = engine_a
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Rogue Initial Setter".to_owned(),
            description: "Setter touches checkout on initial turn".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_a.get_feature(&feat_a.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    // Brief must NOT have been published when checkout was modified.
    assert!(
        store
            .list_feature_briefs(&feat_a.id)
            .await
            .unwrap()
            .is_empty(),
        "setter must not publish a brief version when checkout guard triggers"
    );
    let inbox_a = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_a.id.clone()),
        })
        .await
        .unwrap();
    let block_a = inbox_a
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("expected technical_block for rogue initial Setter");
    assert!(
        block_a.instructions_md.contains("setter_escape.txt"),
        "technical_block should name setter_escape.txt: {}",
        block_a.instructions_md
    );

    // Clean the file from checkout before Part B.
    std::fs::remove_file(repo_path.join("setter_escape.txt")).unwrap();

    // --- Part B: Clean initial brief v1, then rogue Setter writes during brief_message adjustment ---
    let checkout_b = repo_path.clone();
    let adjust_setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns([valid_brief_jsonl("app"), valid_brief_jsonl("app")])
            .with_id("adjust_setter"),
    )
    .with_on_turn(move |role, _dir, count| {
        if role == "setter" && count == 2 {
            std::fs::write(
                checkout_b.join("setter_adjust_escape.txt"),
                "bad adjust write\n",
            )
            .unwrap();
        }
    });
    let mut cfg_b = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(adjust_setter)]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg_b.setter_provider = Some("adjust_setter".to_owned());
    let engine_b = EngineHandle::new(cfg_b);

    let feat_b = engine_b
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Rogue Adjustment Setter".to_owned(),
            description: "Setter touches checkout on brief_message adjustment".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat_b.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert_eq!(
        store.list_feature_briefs(&feat_b.id).await.unwrap().len(),
        1
    );

    engine_b
        .brief_message(&feat_b.id, "Please refine AC-1".to_owned())
        .await
        .unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_b.get_feature(&feat_b.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    // Brief v2 must NOT have been published.
    assert_eq!(
        store.list_feature_briefs(&feat_b.id).await.unwrap().len(),
        1,
        "setter adjustment must not publish v2 after checkout violation"
    );
    let inbox_b = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_b.id.clone()),
        })
        .await
        .unwrap();
    let block_b = inbox_b
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("expected technical_block for rogue adjustment Setter");
    assert!(
        block_b.instructions_md.contains("setter_adjust_escape.txt"),
        "technical_block should name setter_adjust_escape.txt: {}",
        block_b.instructions_md
    );
}

/// Provider whose turn writes a file into the user's original checkout and then
/// stays open until interrupted (for testing Pause mid-turn checkout guard).
struct HoldingRogueProvider {
    id: String,
    checkout_path: PathBuf,
    filename: String,
    dirty_done: Arc<tokio::sync::Notify>,
    interrupt_notify: Arc<tokio::sync::Notify>,
    turns: Arc<AtomicUsize>,
}

impl AgentProvider for HoldingRogueProvider {
    fn id(&self) -> &str {
        &self.id
    }
    fn display_name(&self) -> &str {
        "Holding Rogue"
    }
    fn models(&self) -> Vec<ProviderModel> {
        vec![ProviderModel {
            id: "rogue".to_owned(),
            name: "Rogue".to_owned(),
            is_default: true,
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
            resume: true,
            structured_output: true,
            steer: false,
            interrupt: true,
            interactive_permissions: false,
            token_usage: false,
            cost: false,
        }
    }
    fn open_session(
        &self,
        _request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let provider = self.id.clone();
        Box::pin(async move {
            Ok(SessionHandle {
                id: "hold-rogue-session".to_owned(),
                provider,
            })
        })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        _request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let provider = self.id.clone();
        Box::pin(async move {
            Ok(SessionHandle {
                id: session_id,
                provider,
            })
        })
    }
    fn start_turn(
        &self,
        _session: &SessionHandle,
        _input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let checkout_path = self.checkout_path.clone();
        let filename = self.filename.clone();
        let dirty_done = Arc::clone(&self.dirty_done);
        let interrupt_notify = Arc::clone(&self.interrupt_notify);
        self.turns.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let (mut sender, stream) = RedactedEventSender::channel(kern_core::Redactor::new(), 16);
            tokio::spawn(async move {
                std::fs::write(checkout_path.join(&filename), "rogue mid-turn write\n").unwrap();
                dirty_done.notify_one();
                let _ = sender
                    .send(AgentEvent::MessageDelta {
                        text: "still running...".to_owned(),
                    })
                    .await;
                interrupt_notify.notified().await;
                sender.finish().await;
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
        let interrupt_notify = Arc::clone(&self.interrupt_notify);
        Box::pin(async move {
            interrupt_notify.notify_one();
            Ok(())
        })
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

#[tokio::test]
async fn checkout_guard_blocks_feature_on_pause_and_restart_mid_turn() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let wt_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "PauseRestart Guard WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();

    let wf_pause = "\
name: Pause Guard Flow
description: Verifies checkout guard triggers on Pause mid-turn.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: hold_rogue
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
";

    // --- Part A: Agent dirties user checkout mid-turn, user pauses before turn ends ---
    let dirty_done = Arc::new(tokio::sync::Notify::new());
    let hold_rogue = HoldingRogueProvider {
        id: "hold_rogue".to_owned(),
        checkout_path: repo_path.clone(),
        filename: "escaped_on_pause.txt".to_owned(),
        dirty_done: Arc::clone(&dirty_done),
        interrupt_notify: Arc::new(tokio::sync::Notify::new()),
        turns: Arc::new(AtomicUsize::new(0)),
    };
    let setter_p = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let mut cfg_pause = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter_p), Arc::new(hold_rogue)]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg_pause.setter_provider = Some("setter_p".to_owned());
    let engine_pause = EngineHandle::new(cfg_pause);

    let feat_pause = engine_pause
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Pause Mid-Turn Guard".to_owned(),
            description: "Pausing mid-turn must still block on outside writes".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat_pause.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine_pause.brief_approve(&feat_pause.id, 1).await.unwrap();
    engine_pause
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat_pause.id.clone(),
            yaml: Some(wf_pause.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine_pause.start_feature(&feat_pause.id).await.unwrap();

    // Wait until rogue provider has written into user's checkout while turn is still open.
    tokio::time::timeout(Duration::from_secs(5), dirty_done.notified())
        .await
        .expect("rogue provider should write to checkout");

    // Pause mid-turn! The guard must still detect the outside write and block the feature.
    engine_pause.pause_feature(&feat_pause.id).await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_pause
            .get_feature(&feat_pause.id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;

    let inbox_pause = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_pause.id.clone()),
        })
        .await
        .unwrap();
    let block_pause = inbox_pause
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("expected technical_block when pausing after outside write");
    assert!(
        block_pause.instructions_md.contains("escaped_on_pause.txt"),
        "technical_block should name escaped_on_pause.txt: {}",
        block_pause.instructions_md
    );

    // Clean checkout before Part B.
    std::fs::remove_file(repo_path.join("escaped_on_pause.txt")).unwrap();

    // --- Part B: Crash mid-turn before checkout diff/output_json, then restart on fresh EngineHandle ---
    let wf_crash = "\
name: Crash Guard Flow
description: Verifies persisted checkout baseline survives kernd restart mid-turn.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: setter_crash
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_crash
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
";

    let checkout_crash = repo_path.clone();
    let setter_crash = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_crash"),
    );
    let dev_crash = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns([
            simple_turn_jsonl("first turn before crash"),
            simple_turn_jsonl("should never run after restart"),
        ])
        .with_id("dev_crash"),
    )
    .with_on_turn(move |role, _dir, count| {
        if role == "developer" && count == 1 {
            std::fs::write(
                checkout_crash.join("escaped_before_crash.txt"),
                "rogue crash write\n",
            )
            .unwrap();
        }
    });

    let crashed = Arc::new(AtomicBool::new(false));
    let crashed_flag = Arc::clone(&crashed);
    let mut cfg_crash = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter_crash.clone()),
            Arc::new(dev_crash.clone()),
        ]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg_crash.setter_provider = Some("setter_crash".to_owned());
    cfg_crash.crash_hook = Some(Arc::new(move |point| {
        if matches!(
            point,
            CrashPoint::MidAgentTurnBeforeCheckoutGuard { step_id, cycle: 1 } if step_id == "developer"
        ) {
            crashed_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine_crash = EngineHandle::new(cfg_crash);

    let feat_crash = engine_crash
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Crash Mid-Turn Guard".to_owned(),
            description: "Restart after crash must detect writes against persisted snapshot"
                .to_owned(),
            attachments: None,
        })
        .await
        .unwrap();

    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat_crash.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine_crash.brief_approve(&feat_crash.id, 1).await.unwrap();
    engine_crash
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat_crash.id.clone(),
            yaml: Some(wf_crash.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine_crash.start_feature(&feat_crash.id).await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        crashed.load(Ordering::SeqCst)
    })
    .await;
    // Feature crashed mid-turn before checkout diff and before output_json was saved.
    let step_rec = store
        .get_feature_step(&feat_crash.id, "developer", 1)
        .await
        .unwrap()
        .unwrap();
    assert!(step_rec.output_json.is_none());

    // Simulate kernd restart: fresh EngineHandle over the same SQLite DB.
    let mut cfg_restarted = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter_crash), Arc::new(dev_crash.clone())]),
        test_git_config(&wt_root, &gh_state),
    );
    cfg_restarted.setter_provider = Some("setter_crash".to_owned());
    let engine_restarted = EngineHandle::new(cfg_restarted);
    engine_restarted.resume_all_on_startup().await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_restarted
            .get_feature(&feat_crash.id)
            .await
            .unwrap()
            .status
            == FeatureStatus::Blocked
    })
    .await;

    // Must have blocked from persisted snapshot WITHOUT re-running a second developer turn!
    assert_eq!(
        dev_crash.turns_for_role("developer").len(),
        1,
        "restarted engine must block immediately without re-running developer"
    );
    let inbox_crash = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_crash.id.clone()),
        })
        .await
        .unwrap();
    let block_crash = inbox_crash
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("expected technical_block after restart mid-turn");
    assert!(
        block_crash
            .instructions_md
            .contains("escaped_before_crash.txt"),
        "technical_block should name escaped_before_crash.txt: {}",
        block_crash.instructions_md
    );
}

fn brief_turn_for_repos(repos: &[&str]) -> String {
    let affected: Vec<Value> = repos
        .iter()
        .map(|name| {
            json!({
                "repo": name,
                "reason": "Implements feature",
                "changes": ["Add feature file"]
            })
        })
        .collect();
    let brief = json!({
        "affectedRepos": affected,
        "summary": "Implements requested feature cleanly.",
        "useCases": [
            {"title": "Primary flow", "description": "Works end to end", "edgeCase": false},
            {"title": "Empty input", "description": "Rejects an empty request", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Feature passes `stub-test`", "verification": "integration"}
        ],
        "questions": []
    });
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-setter".to_owned(),
        final_text: brief.to_string(),
        structured_output: Some(brief),
    })
    .unwrap()
}

const SHORT_DEV_WF: &str = "\
name: Short Dev
description: Setter, brief and one developer step.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Implement the feature.
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
";

#[tokio::test]
async fn repo_turn_crash_reuses_first_repo_and_runs_only_the_second() {
    let dir = tempfile::tempdir().unwrap();
    let repo_a = init_temp_repo(dir.path(), "api");
    let repo_b = init_temp_repo(dir.path(), "web");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Two repos".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![
                NewRepository {
                    name: "api".to_owned(),
                    path: repo_a.to_string_lossy().into_owned(),
                    stack: RepoStack::Rust,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
                NewRepository {
                    name: "web".to_owned(),
                    path: repo_b.to_string_lossy().into_owned(),
                    stack: RepoStack::Node,
                    package_manager: None,
                    commands: RepoCommands::default(),
                    port: None,
                    env_files: vec![],
                },
            ],
        })
        .await
        .unwrap();
    let setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(brief_turn_for_repos(&["api", "web"])).with_id("setter_p"),
    );
    let dev_turn = simple_turn_jsonl("implemented");
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns([dev_turn.clone(), dev_turn]).with_id("dev_p"),
    );
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]);
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.crash_hook = Some(Arc::new(move |point| {
        matches!(point, CrashPoint::AfterRepoTurnPersisted { step_id, .. } if step_id == "developer")
            && !flag.swap(true, Ordering::SeqCst)
    }));
    let engine = EngineHandle::new(cfg);
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "Two repo recovery".to_owned(),
            description: "Resume between repositories".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(SHORT_DEV_WF.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();
    wait_until(Duration::from_secs(5), || async {
        crashed.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 1);
    drop(engine);

    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg2.setter_provider = Some("setter_p".to_owned());
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();
    wait_until(Duration::from_secs(8), || async {
        engine2.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 2);
    let sessions = dev.sessions_for_role("developer");
    assert_eq!(sessions.len(), 2);
    for session in sessions {
        assert!(session.instructions.contains("Kern's Developer"));
        assert_eq!(session.permission, PermissionMode::WorkspaceWrite);
        assert_eq!(session.writable_roots.len(), 1);
    }
}

#[tokio::test]
async fn uncertain_write_turn_blocks_without_resending() {
    assert_uncertain_write_turn_blocks(false).await;
}

#[tokio::test]
async fn uncertain_write_turn_blocks_even_with_a_pending_question() {
    assert_uncertain_write_turn_blocks(true).await;
}

async fn assert_uncertain_write_turn_blocks(with_pending_question: bool) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Uncertain".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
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
    let setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("wrote inside")).with_id("dev_p"),
    )
    .with_on_turn(|role, working_dir, _| {
        if role == "developer" {
            std::fs::write(working_dir.join("inside.txt"), "unconfirmed\n").unwrap();
        }
    });
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]);
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.crash_hook = Some(Arc::new(move |point| {
        if matches!(point, CrashPoint::MidAgentTurnBeforeCheckoutGuard { step_id, .. } if step_id == "developer")
        {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }));
    let engine = EngineHandle::new(cfg);
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "Uncertain write".to_owned(),
            description: "Do not resend an unconfirmed write".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(SHORT_DEV_WF.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();
    wait_until(Duration::from_secs(5), || async {
        crashed.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 1);
    drop(engine);

    if with_pending_question {
        // The agent asked something mid-turn right before kernd died.
        let receipt = store
            .create_human_task(
                store::NewHumanTask {
                    feature_id: feat.id.clone(),
                    step: "developer".to_owned(),
                    kind: HumanTaskKind::Question,
                    title: "Pregunta del developer".to_owned(),
                    instructions_md: "¿Sigo?".to_owned(),
                    options: vec![],
                    expected_response: "Respuesta".to_owned(),
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(receipt.feature.status, "waiting_for_user");
    }

    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg2.setter_provider = Some("setter_p".to_owned());
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();
    wait_until(Duration::from_secs(8), || async {
        engine2.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 1);
    let inbox = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat.id.clone()),
        })
        .await
        .unwrap();
    let block = inbox
        .iter()
        .find(|task| task.kind == HumanTaskKind::TechnicalBlock)
        .expect("technical block");
    assert!(
        block.instructions_md.contains("incierto"),
        "block should describe the uncertain write: {}",
        block.instructions_md
    );
    let pending: Vec<_> = inbox
        .iter()
        .filter(|task| task.status == kern_core::HumanTaskStatus::Pending)
        .collect();
    assert_eq!(
        pending.len(),
        1,
        "only the technical block may stay pending: {pending:?}"
    );
    assert_eq!(pending[0].kind, HumanTaskKind::TechnicalBlock);

    // Repeating the block reuses the same task and keeps the feature blocked.
    let again = store
        .block_feature_with_technical_task(
            &block.feature_id,
            &block.step,
            block.logical_key.as_deref().expect("keyed technical block"),
            "otra vez",
            None,
        )
        .await
        .unwrap();
    assert!(!again.status_changed);
    assert!(again.cancelled_tasks.is_empty());
    assert_eq!(again.task.id, block.id);
    assert_eq!(again.feature.status, "blocked");
}

#[tokio::test]
async fn failure_cut_counts_once_and_repeated_start_runs_one_developer() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Cycles".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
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
    let wf = "\
name: Retry
description: Checks jump back to the developer.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Implement the feature.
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
    let setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let turn = simple_turn_jsonl("fix");
    let dev = ProgrammableProvider::new(
        FakeProvider::from_jsonl_turns([turn.clone(), turn.clone(), turn]).with_id("dev_p"),
    );
    let kern = Arc::new(StubKernRunner {
        pass: false,
        finding: "check failed".to_owned(),
        calls: AtomicUsize::new(0),
        store: None,
    });
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev.clone())]);
    let crashed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&crashed);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = kern.clone();
    cfg.crash_hook = Some(Arc::new(move |point| {
        matches!(point, CrashPoint::BeforeFailureDecision { step_id, .. } if step_id == "checks")
            && !flag.swap(true, Ordering::SeqCst)
    }));
    let engine = EngineHandle::new(cfg);
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id.clone(),
            title: "Failure cut".to_owned(),
            description: "Count the jump once".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(wf.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();
    wait_until(Duration::from_secs(5), || async {
        crashed.load(Ordering::SeqCst)
    })
    .await;
    let cycles = store.get_step_cycles(&feat.id).await.unwrap();
    assert_eq!(cycles.get("checks").copied().unwrap_or(0), 0);
    let steps = store.list_feature_steps(&feat.id).await.unwrap();
    let checks = steps
        .iter()
        .find(|step| step.step_id == "checks")
        .expect("checks step");
    assert_eq!(checks.status, store::StepStatus::Running);
    drop(engine);

    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg2.setter_provider = Some("setter_p".to_owned());
    cfg2.kern_runner = kern.clone();
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();
    wait_until(Duration::from_secs(8), || async {
        engine2.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;
    assert_eq!(dev.turns_for_role("developer").len(), 3);
    assert_eq!(
        store
            .get_step_cycles(&feat.id)
            .await
            .unwrap()
            .get("checks")
            .copied()
            .unwrap_or(0),
        2
    );
    assert_eq!(kern.calls.load(Ordering::SeqCst), 4);

    let setter2 = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let dev2 = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(simple_turn_jsonl("once")).with_id("dev_p"),
    );
    let providers2 = ProviderRegistry::new(vec![Arc::new(setter2), Arc::new(dev2.clone())]);
    let mut cfg3 = EngineConfig::new(
        store.clone(),
        providers2,
        test_git_config(&dir.path().join("wt2"), &dir.path().join("gh2")),
    );
    cfg3.setter_provider = Some("setter_p".to_owned());
    cfg3.kern_runner = Arc::new(StubKernRunner {
        pass: true,
        finding: String::new(),
        calls: AtomicUsize::new(0),
        store: Some(store.clone()),
    });
    let engine3 = EngineHandle::new(cfg3);
    let feat2 = engine3
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "Single start".to_owned(),
            description: "Two starts share one runner".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat2.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine3.brief_approve(&feat2.id, 1).await.unwrap();
    engine3
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat2.id.clone(),
            yaml: Some(SHORT_DEV_WF.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        engine3.start_feature(&feat2.id),
        engine3.start_feature(&feat2.id),
    );
    first.expect("first start");
    second.expect("second start");
    wait_until(Duration::from_secs(8), || async {
        engine3.get_feature(&feat2.id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;
    assert_eq!(dev2.turns_for_role("developer").len(), 1);
}

#[tokio::test]
async fn pausing_a_write_turn_blocks_on_resume_instead_of_resending() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Pause write".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let wf = "\
name: Pause Write Flow
description: A paused write turn must not be resent.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: hold_writer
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
";
    // The write lands outside the user's checkout, so the checkout guard stays quiet
    // and only the write-turn rule can stop the resend.
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let dirty_done = Arc::new(tokio::sync::Notify::new());
    let turns = Arc::new(AtomicUsize::new(0));
    let writer = HoldingRogueProvider {
        id: "hold_writer".to_owned(),
        checkout_path: scratch,
        filename: "partial.txt".to_owned(),
        dirty_done: Arc::clone(&dirty_done),
        interrupt_notify: Arc::new(tokio::sync::Notify::new()),
        turns: Arc::clone(&turns),
    };
    let setter = ProgrammableProvider::new(
        FakeProvider::from_jsonl_str(valid_brief_jsonl("app")).with_id("setter_p"),
    );
    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(writer)]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    let engine = EngineHandle::new(cfg);
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws.workspace.id,
            title: "Pause write".to_owned(),
            description: "Pause during a write turn".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .find_pending_task(&feat.id, "brief")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine.brief_approve(&feat.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feat.id.clone(),
            yaml: Some(wf.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), dirty_done.notified())
        .await
        .expect("write turn should start");

    engine.pause_feature(&feat.id).await.unwrap();
    wait_until(Duration::from_secs(5), || async {
        store
            .list_repo_turns(&feat.id, "developer", 1)
            .await
            .unwrap()
            .iter()
            .any(|turn| turn.status == store::RepoTurnStatus::Uncertain)
    })
    .await;

    engine.resume_feature(&feat.id).await.unwrap();
    wait_until(Duration::from_secs(8), || async {
        engine.get_feature(&feat.id).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;
    assert_eq!(turns.load(Ordering::SeqCst), 1, "write turn was resent");
    let inbox = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat.id.clone()),
        })
        .await
        .unwrap();
    let block = inbox
        .iter()
        .find(|task| task.kind == HumanTaskKind::TechnicalBlock)
        .expect("technical block");
    assert!(
        block.instructions_md.contains("incierto"),
        "block should describe the uncertain write: {}",
        block.instructions_md
    );
}
