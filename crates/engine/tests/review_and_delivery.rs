#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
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
    CrashPoint, EngineConfig, EngineEvents, EngineHandle, FeatureNotification, KernStepContext,
    KernStepKind, KernStepRunner, StepResult,
};
use git::{DO_NOT_MERGE_START, GitConfig, RELATED_PRS_START};
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskResponse};
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams, FeatureEventKind, FeatureStatus};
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
    git_ok(&repo, &["config", "user.name", "Review Test"]);
    git_ok(&repo, &["config", "user.email", "review@kern.local"]);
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
        .with_env_policy(EnvPolicy::with_allowed([
            "FAKE_GH_STATE_DIR",
            "FAKE_GH_STRICT",
        ]))
        .with_extra_env("FAKE_GH_STATE_DIR", gh_state.to_string_lossy().into_owned())
        .with_extra_env("FAKE_GH_STRICT", "1")
}

fn brief_jsonl(repos: &[&str], criteria: Value, usage: Option<(u64, u64, f64)>) -> String {
    let affected: Vec<Value> = repos
        .iter()
        .map(|name| json!({"repo": name, "reason": "Feature scope", "changes": ["Implement change"]}))
        .collect();
    let brief = json!({
        "affectedRepos": affected,
        "summary": "Brief summary for review flow.",
        "useCases": [
            {"title": "Happy path", "description": "Works end to end", "edgeCase": false},
            {"title": "Edge path", "description": "Handles empty input", "edgeCase": true}
        ],
        "acceptanceCriteria": criteria,
        "questions": []
    });
    let mut lines = Vec::new();
    if let Some((input, output, cost)) = usage {
        lines.push(
            serde_json::to_string(&AgentEvent::Usage {
                input_tokens: Some(input),
                output_tokens: Some(output),
                cache_read_tokens: Some(0),
                cache_write_tokens: Some(0),
                cost_usd: Some(cost),
            })
            .unwrap(),
        );
    }
    lines.push(
        serde_json::to_string(&AgentEvent::TurnCompleted {
            session_id: "s-setter".to_owned(),
            final_text: brief.to_string(),
            structured_output: Some(brief),
        })
        .unwrap(),
    );
    lines.join("\n")
}

fn json_turn_jsonl(value: Value, usage: Option<(Option<u64>, Option<u64>, Option<f64>)>) -> String {
    let mut lines = Vec::new();
    if let Some((input, output, cost)) = usage {
        lines.push(
            serde_json::to_string(&AgentEvent::Usage {
                input_tokens: input,
                output_tokens: output,
                cache_read_tokens: Some(0),
                cache_write_tokens: Some(0),
                cost_usd: cost,
            })
            .unwrap(),
        );
    }
    lines.push(
        serde_json::to_string(&AgentEvent::TurnCompleted {
            session_id: "s-turn".to_owned(),
            final_text: value.to_string(),
            structured_output: Some(value),
        })
        .unwrap(),
    );
    lines.join("\n")
}

fn raw_text_turn_jsonl(text: &str) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-raw".to_owned(),
        final_text: text.to_owned(),
        structured_output: None,
    })
    .unwrap()
}

type OnTurnHook = Arc<dyn Fn(&str, &Path, usize, &str) + Send + Sync>;

#[derive(Clone, Debug)]
struct SpySession {
    id: String,
    role: String,
    resumed: bool,
    permission: PermissionMode,
    writable_roots: Vec<PathBuf>,
    instructions: String,
    output_schema: Option<Value>,
}

#[derive(Clone)]
struct SpyProvider {
    inner: FakeProvider,
    sessions: Arc<Mutex<Vec<SpySession>>>,
    session_dirs: Arc<Mutex<std::collections::HashMap<String, (String, PathBuf)>>>,
    prompts: Arc<Mutex<Vec<(String, String)>>>,
    on_turn: Option<OnTurnHook>,
}

impl SpyProvider {
    fn new(inner: FakeProvider) -> Self {
        inner.share_turns_across_sessions();
        Self {
            inner,
            sessions: Arc::new(Mutex::new(Vec::new())),
            session_dirs: Arc::new(Mutex::new(std::collections::HashMap::new())),
            prompts: Arc::new(Mutex::new(Vec::new())),
            on_turn: None,
        }
    }

    fn with_on_turn(
        mut self,
        f: impl Fn(&str, &Path, usize, &str) + Send + Sync + 'static,
    ) -> Self {
        self.on_turn = Some(Arc::new(f));
        self
    }

    fn sessions_for_role(&self, role: &str) -> Vec<SpySession> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.role == role)
            .cloned()
            .collect()
    }

    fn prompts_for_role(&self, role: &str) -> Vec<String> {
        self.prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|(r, _)| r == role)
            .map(|(_, p)| p.clone())
            .collect()
    }
}

impl AgentProvider for SpyProvider {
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
        let permission = request.permission_mode;
        let writable_roots = request.writable_roots.clone();
        let instructions = request.instructions.clone();
        let output_schema = request.output_schema.clone();
        let sessions = Arc::clone(&self.sessions);
        let dirs = Arc::clone(&self.session_dirs);
        let fut = self.inner.open_session(request);
        Box::pin(async move {
            let handle = fut.await?;
            dirs.lock()
                .unwrap()
                .insert(handle.id.clone(), (role.clone(), dir));
            sessions.lock().unwrap().push(SpySession {
                id: handle.id.clone(),
                role,
                resumed: false,
                permission,
                writable_roots,
                instructions,
                output_schema,
            });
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
        let permission = request.permission_mode;
        let writable_roots = request.writable_roots.clone();
        let instructions = request.instructions.clone();
        let output_schema = request.output_schema.clone();
        let sessions = Arc::clone(&self.sessions);
        let dirs = Arc::clone(&self.session_dirs);
        let fut = self.inner.resume_session(session_id, request);
        Box::pin(async move {
            let handle = fut.await?;
            dirs.lock()
                .unwrap()
                .insert(handle.id.clone(), (role.clone(), dir));
            sessions.lock().unwrap().push(SpySession {
                id: handle.id.clone(),
                role,
                resumed: true,
                permission,
                writable_roots,
                instructions,
                output_schema,
            });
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
            let mut log = self.prompts.lock().unwrap();
            log.push((role.clone(), input.prompt.clone()));
            log.iter().filter(|(r, _)| r == &role).count()
        };
        if let Some(cb) = &self.on_turn {
            cb(&role, &dir, count, &input.prompt);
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

/// Returns the scripted results. A pass also records evidence for every criterion
/// that is not manual, as Kern's real checks do. A pass without output proves nothing.
struct EvidenceKernRunner {
    store: Store,
    calls: AtomicUsize,
    outputs: Mutex<Vec<StepResult>>,
}

impl EvidenceKernRunner {
    fn always_pass(store: &Store, output: Value) -> Self {
        Self::sequence(
            store,
            vec![StepResult::Passed {
                output: Some(output),
            }],
        )
    }

    fn sequence(store: &Store, results: Vec<StepResult>) -> Self {
        Self {
            store: store.clone(),
            calls: AtomicUsize::new(0),
            outputs: Mutex::new(results),
        }
    }
}

async fn record_evidence(store: &Store, ctx: &KernStepContext) {
    let brief = store
        .get_feature_brief(&ctx.feature_id, None)
        .await
        .unwrap()
        .unwrap();
    let brief: protocol::Brief = serde_json::from_str(&brief.brief_json).unwrap();
    for criterion in brief
        .acceptance_criteria
        .iter()
        .filter(|item| item.verification != protocol::VerificationMethod::Manual)
    {
        for repo in &ctx.repos {
            store
                .upsert_criterion_evidence(&store::CriterionEvidenceRecord {
                    id: store::new_row_id(),
                    feature_id: ctx.feature_id.clone(),
                    criterion_id: criterion.id.clone(),
                    repo_id: Some(repo.repo_id.clone()),
                    step_id: ctx.step_id.clone(),
                    cycle: ctx.cycle,
                    status: "PASSED".to_owned(),
                    steps_text: None,
                    expected_text: None,
                    reason: None,
                    created_at: String::new(),
                })
                .await
                .unwrap();
        }
    }
}

impl KernStepRunner for EvidenceKernRunner {
    fn run(&self, ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let res = {
            let guard = self.outputs.lock().unwrap();
            guard
                .get(idx)
                .or_else(|| guard.last())
                .cloned()
                .unwrap_or(StepResult::Passed { output: None })
        };
        Box::pin(async move {
            if matches!(&res, StepResult::Passed { output: Some(_) }) {
                record_evidence(&self.store, &ctx).await;
            }
            res
        })
    }
}

/// QA tests that pass, without opening a browser.
struct PassingQa;

impl engine::QaRunner for PassingQa {
    fn run(&self, _request: engine::QaRunRequest) -> BoxFuture<'_, engine::QaRunOutcome> {
        Box::pin(async {
            engine::QaRunOutcome::Completed {
                criteria: Vec::new(),
                findings: Vec::new(),
            }
        })
    }
}

#[derive(Default)]
struct RecordingEvents {
    notifications: Mutex<Vec<FeatureNotification>>,
}

impl EngineEvents for RecordingEvents {
    fn publish(&self, notification: FeatureNotification) {
        self.notifications.lock().unwrap().push(notification);
    }
}

async fn wait_until<F, Fut>(timeout: Duration, mut pred: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if pred().await {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition did not become true within {timeout:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn setup_workspace(
    store: &Store,
    dir: &Path,
    repo_names: &[&str],
) -> (String, Vec<store::Repository>) {
    let mut new_repos = Vec::new();
    for name in repo_names {
        let path = init_temp_repo(dir, name);
        new_repos.push(NewRepository {
            name: (*name).to_owned(),
            path: path.to_string_lossy().into_owned(),
            stack: RepoStack::Rust,
            package_manager: None,
            commands: RepoCommands::default(),
            port: None,
            env_files: vec![],
        });
    }
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Review WS".to_owned(),
            root_path: Some(dir.to_string_lossy().into_owned()),
            repositories: new_repos,
        })
        .await
        .unwrap();
    (ws.workspace.id, ws.repositories)
}

async fn start_with_workflow(
    engine: &EngineHandle,
    store: &Store,
    ws_id: &str,
    title: &str,
    yaml: &str,
) -> String {
    let feat = engine
        .create_feature(FeatureCreateParams {
            workspace_id: ws_id.to_owned(),
            title: title.to_owned(),
            description: "Review & delivery integration test".to_owned(),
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
            yaml: Some(yaml.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    engine.start_feature(&feat.id).await.unwrap();
    feat.id
}

fn read_all_fake_gh_prs(gh_state: &Path) -> Vec<Value> {
    let mut prs = Vec::new();
    if !gh_state.exists() {
        return prs;
    }
    for entry in std::fs::read_dir(gh_state).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let content = std::fs::read_to_string(&path).unwrap();
            let val: Value = serde_json::from_str(&content).unwrap();
            if let Some(arr) = val.get("prs").and_then(Value::as_array) {
                prs.extend(arr.iter().cloned());
            }
        }
    }
    prs
}

#[tokio::test]
async fn ac1_ac7_reviewer_fresh_readonly_sessions_context_diff_and_invalid_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let repo_id = repos[0].id.clone();

    let finding_id = engine::review_model::finding_identity(
        &repo_id,
        "src/lib.rs",
        "tests",
        "Weakened assertion",
    );

    let wf = r#"name: Review AC1 AC7
description: Tests fresh read-only review sessions, diff, context and invalid output.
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
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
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
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 3
"#;

    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([
                {"id": "AC-1", "statement": "Automated test stays strict", "verification": "unit"},
                {"id": "AC-2", "statement": "Manual UI smoke", "verification": "manual"}
            ]),
            Some((100, 40, 0.10)),
        ))
        .with_id("setter_p"),
    );

    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(
                json!({"summary": "initial impl"}),
                Some((Some(200), Some(80), Some(0.20))),
            ),
            json_turn_jsonl(
                json!({
                    "findingResponses": [{
                        "findingId": finding_id,
                        "status": "fixed",
                        "description": "Restored strict assertion"
                    }]
                }),
                Some((Some(150), Some(60), Some(0.15))),
            ),
        ])
        .with_id("dev_p"),
    )
    .with_on_turn(|role, wt_dir, count, _prompt| {
        if role == "developer" {
            std::fs::create_dir_all(wt_dir.join("src")).unwrap();
            if count == 1 {
                std::fs::write(wt_dir.join("src/lib.rs"), "pub fn ok() -> bool { true }\n")
                    .unwrap();
                std::fs::write(wt_dir.join(".env"), "API_SECRET=super-secret-value\n").unwrap();
            } else {
                std::fs::write(
                    wt_dir.join("src/lib.rs"),
                    "pub fn ok() -> bool { true }\n// restored assertion\n",
                )
                .unwrap();
            }
        }
    });

    // Review 1: returns HIGH finding. Review 2: closes it cleanly.
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(
                json!({
                    "findings": [{
                        "severity": "HIGH",
                        "file": "src/lib.rs",
                        "line": 1,
                        "category": "tests",
                        "title": "Weakened assertion",
                        "detail": "Assertion was deleted so test passes.",
                        "recommendation": "Restore strict assertion."
                    }]
                }),
                Some((Some(120), Some(30), Some(0.08))),
            ),
            json_turn_jsonl(
                json!({
                    "findings": [],
                    "previousDecisions": [{
                        "findingId": finding_id,
                        "decision": "closed",
                        "reason": "Strict assertion restored."
                    }]
                }),
                Some((Some(110), Some(25), Some(0.07))),
            ),
        ])
        .with_id("rev_p"),
    );

    let kern_runner = Arc::new(EvidenceKernRunner::sequence(
        &store,
        vec![
            StepResult::Passed {
                output: Some(json!({
                    "evidence": {
                        "plan": {"changeKind": "bugfix", "steps": ["S1"]},
                        "checks": {"lint": "ok", "run": 1},
                        "tests": {"unit": "pass", "run": 1},
                        "qaReport": "QA smoke passed on cycle 1",
                        "criteria": [{"criterionId": "AC-1", "status": "passed", "evidence": "cargo test ok"}]
                    }
                })),
            },
            StepResult::Passed {
                output: Some(json!({
                    "evidence": {
                        "plan": {"changeKind": "bugfix", "steps": ["S1"]},
                        "checks": {"lint": "ok", "run": 2},
                        "tests": {"unit": "pass", "run": 2},
                        "criteria": [{"criterionId": "AC-1", "status": "passed", "evidence": "cargo test ok run 2"}]
                    }
                })),
            },
        ],
    ));

    let providers = ProviderRegistry::new(vec![
        Arc::new(setter),
        Arc::new(dev.clone()),
        Arc::new(reviewer.clone()),
    ]);
    let mut cfg = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = kern_runner.clone();
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Review AC1", wf).await;
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // AC-1: Checks ran twice (initial + after HIGH repair), Reviewer opened 2 FRESH read-only sessions.
    assert_eq!(kern_runner.calls.load(Ordering::SeqCst), 2);
    let rev_sessions = reviewer.sessions_for_role("reviewer");
    assert_eq!(rev_sessions.len(), 2);
    assert!(rev_sessions.iter().all(|s| !s.resumed));
    assert!(
        rev_sessions
            .iter()
            .all(|s| s.permission == PermissionMode::ReadOnly && s.writable_roots.is_empty())
    );
    let unique_ids: BTreeSet<&str> = rev_sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        unique_ids.len(),
        2,
        "each review cycle must open a new session"
    );
    // Prompt rules from prompts/reviewer.md are enforced in instructions.
    assert!(rev_sessions[0].instructions.contains("HIGH"));
    assert!(rev_sessions[0].instructions.contains("manual verification"));

    // AC-7: Context & real diff (includes untracked src/lib.rs, excludes .env, latest checks, QA report).
    let rev_prompts = reviewer.prompts_for_role("reviewer");
    assert_eq!(rev_prompts.len(), 2);
    assert!(rev_prompts[0].contains("src/lib.rs"));
    assert!(!rev_prompts[0].contains("super-secret-value"));
    assert!(rev_prompts[0].contains("omitido por ser sensible"));
    assert!(rev_prompts[0].contains("QA smoke passed on cycle 1"));
    assert!(rev_prompts[0].contains("\"run\":1"));
    assert!(rev_prompts[1].contains("\"run\":2"));
    assert!(rev_prompts[1].contains(&finding_id));

    // Verify worktree git index was NEVER modified by diff_for_review.
    let wts = store.list_feature_worktrees(&feat_id).await.unwrap();
    let cached = git_ok(
        Path::new(&wts[0].path),
        &["diff", "--cached", "--name-only"],
    );
    assert!(cached.is_empty(), "diff_for_review must not stage files");

    // AC-4: Performance rows exist per closed agent execution (setter + 2 dev + 2 reviewer = 5).
    let perf = store.list_performance(&feat_id).await.unwrap();
    assert_eq!(perf.len(), 5, "expected 5 performance rows: {perf:?}");
    let dev_rows: Vec<_> = perf.iter().filter(|r| r.role == "developer").collect();
    assert_eq!(dev_rows.len(), 2);
    assert_eq!(dev_rows[0].verification_first_attempt, Some(1));
    assert_eq!(dev_rows[0].review_first_attempt, Some(0));
    assert_eq!(dev_rows[1].review_first_attempt, Some(1));
    assert_eq!(dev_rows[1].change_kind.as_deref(), Some("bugfix"));
    let rev_rows: Vec<_> = perf.iter().filter(|r| r.role == "reviewer").collect();
    assert_eq!(rev_rows.len(), 2);
    assert_eq!(rev_rows[0].review_first_attempt, None);

    // AC-3: Report sums usage, criteria evidence, cycles, and execution_ms.
    let report = engine.feature_report(&feat_id).await.unwrap();
    assert_eq!(report.cycles, 1);
    assert!(report.execution_ms >= 0);
    let dev_usage = report
        .usage_by_agent
        .iter()
        .find(|u| u.agent_id == "developer")
        .expect("developer usage");
    assert_eq!(dev_usage.input_tokens, Some(350));
    assert_eq!(dev_usage.output_tokens, Some(140));
    assert!((dev_usage.cost_usd.unwrap() - 0.35).abs() < 1e-6);
    assert!(
        report
            .criteria
            .iter()
            .any(|c| c.criterion_id == "AC-1"
                && c.evidence.as_deref() == Some("cargo test ok run 2"))
    );

    // AC-7 part 2: Invalid Reviewer output MUST fail step and NEVER count as clean!
    let bad_rev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            raw_text_turn_jsonl("LGTM, looks clean!"),
            raw_text_turn_jsonl("still not json"),
        ])
        .with_id("bad_rev_p"),
    );
    let setter2 = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Strict review", "verification": "unit"}]),
            None,
        ))
        .with_id("setter2"),
    );
    let dev2 = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "attempt 1"}), None),
            json_turn_jsonl(json!({"summary": "attempt 2"}), None),
        ])
        .with_id("dev2"),
    );
    let wf_invalid = r#"name: Invalid Review Output
description: Invalid reviewer JSON must never pass.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: setter2
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev2
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: bad_rev_p
    permissions: read
    responsibility: Review
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 1
"#;
    let mut cfg2 = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter2), Arc::new(dev2), Arc::new(bad_rev)]),
        test_git_config(&dir.path().join("wt2"), &dir.path().join("gh2")),
    );
    cfg2.setter_provider = Some("setter2".to_owned());
    let engine2 = EngineHandle::new(cfg2);
    let feat2 = start_with_workflow(&engine2, &store, &ws_id, "Invalid review", wf_invalid).await;
    wait_until(Duration::from_secs(10), || async {
        engine2.get_feature(&feat2).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;
    assert_eq!(
        engine2.get_feature(&feat2).await.unwrap().status,
        FeatureStatus::Blocked
    );
}

#[tokio::test]
async fn ac5_focused_and_rescue_escalation_succeeds_and_blocks_without_adding_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let repo_id = repos[0].id.clone();
    let finding_id = engine::review_model::finding_identity(
        &repo_id,
        "src/auth.rs",
        "security",
        "Missing check",
    );

    let wf_rescue = r#"name: Escalation Rescue Flow
description: Focused attempt then rescue agent.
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
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: rescue_dev
    name: Rescue Dev
    provider: rescue_p
    permissions: write
    responsibility: Rescue
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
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
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 3
      escalate_to: rescue_dev
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

    let high_finding = json!({
        "severity": "HIGH",
        "file": "src/auth.rs",
        "line": 12,
        "category": "security",
        "title": "Missing check",
        "detail": "Token expiry is not checked.",
        "recommendation": "Reject expired tokens."
    });
    let reopen_decision = |reason: &str| {
        json!({
            "findings": [high_finding],
            "previousDecisions": [{
                "findingId": finding_id,
                "decision": "reopened",
                "reason": reason
            }]
        })
    };

    // Part A: 2 normal repair cycles fail -> focused fails -> rescue succeeds -> PR opens!
    let setter_a = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Auth validates expiry", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev_a = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "initial"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "try 1"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "try 2"}]}),
                None,
            ),
            // Focused attempt MUST include reproductionTest & reproductionResult.
            json_turn_jsonl(
                json!({"findingResponses": [{
                    "findingId": finding_id,
                    "status": "fixed",
                    "description": "focused try with test",
                    "reproductionTest": "test_expired_token_rejected",
                    "reproductionResult": "failed before fix"
                }]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    )
    .with_on_turn(|role, wt_dir, count, _prompt| {
        if role == "developer" && count == 1 {
            std::fs::create_dir_all(wt_dir.join("src")).unwrap();
            std::fs::write(wt_dir.join("src/auth.rs"), "pub fn check() {}\n").unwrap();
        }
    });
    let rescue_a = SpyProvider::new(
        FakeProvider::from_jsonl_turns([json_turn_jsonl(
            json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "rescue fixed expiry check"}]}),
            None,
        )])
        .with_id("rescue_p"),
    )
    .with_on_turn(|role, wt_dir, _count, _prompt| {
        if role == "rescue_dev" {
            std::fs::write(wt_dir.join("src/auth.rs"), "pub fn check_exp() {}\n").unwrap();
        }
    });
    let rev_a = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            // Cycle 1 (reference)
            json_turn_jsonl(json!({"findings": [high_finding]}), None),
            // Cycle 2 (repair 1)
            json_turn_jsonl(reopen_decision("still broken after try 1"), None),
            // Cycle 3 (repair 2 -> triggers focused!)
            json_turn_jsonl(reopen_decision("still broken after try 2"), None),
            // Focused attempt review -> triggers rescue!
            json_turn_jsonl(reopen_decision("focused did not close it"), None),
            // Rescue attempt review -> closes finding!
            json_turn_jsonl(
                json!({
                    "findings": [],
                    "previousDecisions": [{
                        "findingId": finding_id,
                        "decision": "closed",
                        "reason": "Rescue fixed expiry check."
                    }]
                }),
                None,
            ),
        ])
        .with_id("rev_p"),
    );

    let events_a = Arc::new(RecordingEvents::default());
    let kern_a = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    let mut cfg_a = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter_a),
            Arc::new(dev_a.clone()),
            Arc::new(rescue_a.clone()),
            Arc::new(rev_a.clone()),
        ]),
        test_git_config(&dir.path().join("wt_a"), &dir.path().join("gh_a")),
    );
    cfg_a.setter_provider = Some("setter_p".to_owned());
    cfg_a.kern_runner = kern_a.clone();
    cfg_a.events = events_a.clone();
    let engine_a = EngineHandle::new(cfg_a);

    let feat_a = start_with_workflow(&engine_a, &store, &ws_id, "Rescue succeeds", wf_rescue).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_a, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let delivery_task = store
        .find_pending_task(&feat_a, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &delivery_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine_a.notify_task_resolved(&feat_a, &delivery_task.id);

    wait_until(Duration::from_secs(10), || async {
        engine_a.get_feature(&feat_a).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // Cycles stayed at 2 (focused & rescue attempts do NOT add cycles!).
    let cycles_a = store.get_step_cycles(&feat_a).await.unwrap();
    assert_eq!(cycles_a.get("reviewer").copied().unwrap_or(0), 2);
    // Checks re-ran after every turn: 3 normal + focused + rescue = 5!
    assert_eq!(kern_a.calls.load(Ordering::SeqCst), 5);
    // Focused attempt opened a fresh session for developer and received prior attempts & reopen reason.
    let dev_sessions = dev_a.sessions_for_role("developer");
    assert!(
        !dev_sessions.last().unwrap().resumed,
        "focused attempt must open a fresh session"
    );
    let focused_prompt = dev_a.prompts_for_role("developer").last().unwrap().clone();
    assert!(focused_prompt.contains("focused attempt"));
    assert!(focused_prompt.contains("try 2"));
    assert!(focused_prompt.contains("still broken after try 2"));
    // Rescue agent ran once in the same worktree.
    assert_eq!(rescue_a.prompts_for_role("rescue_dev").len(), 1);
    // Escalation events emitted and present in report & findings.
    let escalation_events: Vec<_> = events_a
        .notifications
        .lock()
        .unwrap()
        .iter()
        .filter_map(|n| match n {
            FeatureNotification::FeatureEvent(ev) if ev.kind == FeatureEventKind::Escalation => {
                Some(ev.clone())
            }
            _ => None,
        })
        .collect();
    assert!(escalation_events.len() >= 3);
    let report_a = engine_a.feature_report(&feat_a).await.unwrap();
    assert_eq!(report_a.cycles, 2);
    assert_eq!(report_a.attempts.len(), 2);
    assert_eq!(report_a.pull_requests.len(), 1);

    // Part B: max_cycles=1 triggers escalation early, rescue also fails -> technical_block with diagnostic!
    let wf_block = wf_rescue.replace("max_cycles: 3", "max_cycles: 1");
    let setter_b = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Auth validates expiry", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev_b = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "initial"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "normal repair attempt"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{
                    "findingId": finding_id,
                    "status": "fixed",
                    "description": "focused repair attempt",
                    "reproductionTest": "test_repro_auth",
                    "reproductionResult": "reproduced"
                }]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    );
    let rescue_b = SpyProvider::new(
        FakeProvider::from_jsonl_turns([json_turn_jsonl(
            json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "rescue attempt tried rewrite"}]}),
            None,
        )])
        .with_id("rescue_p"),
    );
    let rev_b = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"findings": [high_finding]}), None),
            json_turn_jsonl(reopen_decision("still broken after cycle 1"), None),
            json_turn_jsonl(reopen_decision("still broken after focused"), None),
            json_turn_jsonl(reopen_decision("still broken after rescue"), None),
        ])
        .with_id("rev_p"),
    );
    let mut cfg_b = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter_b),
            Arc::new(dev_b),
            Arc::new(rescue_b),
            Arc::new(rev_b),
        ]),
        test_git_config(&dir.path().join("wt_b"), &dir.path().join("gh_b")),
    );
    cfg_b.setter_provider = Some("setter_p".to_owned());
    cfg_b.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    let engine_b = EngineHandle::new(cfg_b);

    let feat_b = start_with_workflow(&engine_b, &store, &ws_id, "Rescue blocks", &wf_block).await;
    wait_until(Duration::from_secs(10), || async {
        engine_b.get_feature(&feat_b).await.unwrap().status == FeatureStatus::Blocked
    })
    .await;

    let cycles_b = store.get_step_cycles(&feat_b).await.unwrap();
    assert_eq!(cycles_b.get("reviewer").copied().unwrap_or(0), 1);
    let inbox_b = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_b.clone()),
        })
        .await
        .unwrap();
    let block = inbox_b
        .iter()
        .find(|t| t.kind == HumanTaskKind::TechnicalBlock)
        .expect("technical_block task");
    assert!(block.instructions_md.contains("Missing check"));
    assert!(block.instructions_md.contains("Reject expired tokens."));
    assert!(block.instructions_md.contains("focused repair attempt"));
    assert!(
        block
            .instructions_md
            .contains("rescue attempt tried rewrite")
    );
}

#[tokio::test]
async fn ac6_disputes_create_one_question_task_and_medium_never_escalates() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let repo_id = repos[0].id.clone();

    let high_id =
        engine::review_model::finding_identity(&repo_id, "src/core.rs", "logic", "Off by one");
    let med_id =
        engine::review_model::finding_identity(&repo_id, "src/core.rs", "style", "Verbose helper");

    let wf = r#"name: Disputes & Medium
description: Tests dispute escalation to Human Task and non-blocking MEDIUM findings.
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
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 3
"#;

    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Dispute resolved", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "initial"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": high_id, "status": "disputed", "description": "Intentional inclusive bound"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": high_id, "status": "disputed", "description": "Confirmed against spec"}]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    );
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            // Cycle 1: HIGH at line 10 + MEDIUM at line 5
            json_turn_jsonl(
                json!({
                    "findings": [
                        {"severity": "HIGH", "file": "src/core.rs", "line": 10, "category": "logic", "title": "Off by one", "detail": "Loop bound", "recommendation": "Use <"},
                        {"severity": "MEDIUM", "file": "src/core.rs", "line": 5, "category": "style", "title": "Verbose helper", "detail": "Simplify", "recommendation": "Inline"}
                    ]
                }),
                None,
            ),
            // Cycle 2: same HIGH moved to line 14 (same ID!), reopened + same MEDIUM
            json_turn_jsonl(
                json!({
                    "findings": [
                        {"severity": "HIGH", "file": "src/core.rs", "line": 14, "category": "logic", "title": "Off by one", "detail": "Loop bound", "recommendation": "Use <"},
                        {"severity": "MEDIUM", "file": "src/core.rs", "line": 8, "category": "style", "title": "Verbose helper", "detail": "Simplify", "recommendation": "Inline"}
                    ],
                    "previousDecisions": [{"findingId": high_id, "decision": "reopened", "reason": "Still off by one"}]
                }),
                None,
            ),
            // Cycle 3: reopened a 2nd time after 2nd dispute -> triggers single Question Human Task!
            json_turn_jsonl(
                json!({
                    "findings": [
                        {"severity": "HIGH", "file": "src/core.rs", "line": 18, "category": "logic", "title": "Off by one", "detail": "Loop bound", "recommendation": "Use <"},
                        {"severity": "MEDIUM", "file": "src/core.rs", "line": 9, "category": "style", "title": "Verbose helper", "detail": "Simplify", "recommendation": "Inline"}
                    ],
                    "previousDecisions": [{"findingId": high_id, "decision": "reopened", "reason": "Still disagrees"}]
                }),
                None,
            ),
        ])
        .with_id("rev_p"),
    );

    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev), Arc::new(reviewer)]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Disputes AC6", wf).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_id, &format!("dispute:{high_id}"))
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Only ONE dispute question task is pending.
    let inbox = store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(feat_id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].kind, HumanTaskKind::Question);

    // User accepts the discrepancy -> closes HIGH finding -> MEDIUM does NOT block or escalate -> feature completes!
    store
        .respond_human_task(
            &inbox[0].id,
            HumanTaskResponse {
                selected_option: Some("accept".to_owned()),
                text: Some("Aceptado según especificación".to_owned()),
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat_id, &inbox[0].id);

    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let findings = engine.feature_findings(&feat_id).await.unwrap();
    let high = findings
        .findings
        .iter()
        .find(|f| f.finding_id == high_id)
        .expect("high finding");
    assert_eq!(high.status, "closed");
    assert_eq!(high.observations.len(), 3);
    assert_eq!(high.responses.len(), 2);
    assert_eq!(high.observations[0].line, 10);
    assert_eq!(high.observations[1].line, 14);
    assert_eq!(high.observations[2].line, 18);

    let med = findings
        .findings
        .iter()
        .find(|f| f.finding_id == med_id)
        .expect("medium finding");
    assert!(!med.blocking);
    assert_eq!(med.observations.len(), 3);
    assert!(med.attempts.is_empty());
}

#[tokio::test]
async fn ac2_ac8_manual_checklist_reject_change_confirm_waive_reopen_and_stale_revision() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _repos) = setup_workspace(&store, dir.path(), &["api", "web"]).await;

    let wf = r#"name: Manual Checklist Flow
description: Multi-repo delivery with manual verification checklist.
repos: [api, web]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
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
  - id: reviewer
    agent: reviewer
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

    let gh_a = dir.path().join("gh_a");
    let setter_a = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["api", "web"],
            json!([
                {"id": "AC-1", "statement": "Visual check in staging", "verification": "manual"},
                {"id": "AC-2", "statement": "Real webhook integration", "verification": "integration"}
            ]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev_turns: Vec<String> = (0..8)
        .map(|i| json_turn_jsonl(json!({"summary": format!("dev-{i}")}), None))
        .collect();
    let dev_a = SpyProvider::new(FakeProvider::from_jsonl_turns(dev_turns).with_id("dev_p"))
        .with_on_turn(|role, wt_dir, count, _prompt| {
            if role == "developer" {
                std::fs::write(
                    wt_dir.join(format!("change_{count}.txt")),
                    format!("v{count}\n"),
                )
                .unwrap();
            }
        });
    let rev_turns: Vec<String> = (0..8)
        .map(|_| json_turn_jsonl(json!({"findings": []}), None))
        .collect();
    let rev_a = SpyProvider::new(FakeProvider::from_jsonl_turns(rev_turns).with_id("rev_p"));
    let kern_a = Arc::new(EvidenceKernRunner::always_pass(
        &store,
        json!({
            "evidence": {
                "checks": {"ok": true},
                "manualPending": [{
                    "criterionId": "AC-2",
                    "steps": ["Trigger real webhook"],
                    "expected": "200 OK in real env",
                    "reason": "needs real webhook secret"
                }]
            }
        }),
    ));

    let mut cfg_a = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter_a),
            Arc::new(dev_a.clone()),
            Arc::new(rev_a),
        ]),
        test_git_config(&dir.path().join("wt_a"), &gh_a),
    );
    cfg_a.setter_provider = Some("setter_p".to_owned());
    cfg_a.kern_runner = kern_a;
    let engine_a = EngineHandle::new(cfg_a);

    let feat_a = start_with_workflow(&engine_a, &store, &ws_id, "Manual checklist", wf).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_a, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_task = store
        .find_pending_task(&feat_a, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &del_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine_a.notify_task_resolved(&feat_a, &del_task.id);

    // Wait for manual_verification task (revision 1).
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_a, "manual:1")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let manual_task = store
        .find_task_by_logical_key(&feat_a, "manual:1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual_task.kind, HumanTaskKind::ManualVerification);
    for expected in [
        "AC-1",
        "Visual check in staging",
        "AC-2",
        "1. Trigger real webhook",
        "200 OK in real env",
        "needs real webhook secret",
    ] {
        assert!(
            manual_task.instructions_md.contains(expected),
            "missing '{expected}' in: {}",
            manual_task.instructions_md
        );
    }
    let prs_rev1 = read_all_fake_gh_prs(&gh_a);
    assert_eq!(prs_rev1.len(), 2);
    for pr in &prs_rev1 {
        let body = pr["body"].as_str().unwrap();
        assert!(
            body.starts_with(DO_NOT_MERGE_START),
            "PR must start with notice: {body}"
        );
        assert!(body.contains("AC-1"));
        assert!(body.contains("AC-2"));
        assert!(body.contains(RELATED_PRS_START));
    }

    // AC-2: Reject AC-2 -> returns to Developer with reason -> opens revision 2!
    engine_a
        .reject_criterion(&feat_a, 1, "AC-2", "Webhook retornó 500")
        .await
        .unwrap();
    approve_delivery(&engine_a, &store, &feat_a, None).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_a, "manual:2")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert!(
        dev_a
            .prompts_for_role("developer")
            .iter()
            .any(|p| p.contains("AC-2: Webhook retornó 500")),
        "Developer must receive rejected criterion reason"
    );

    // AC-2: Request change -> returns to Developer WITHOUT adding cycles -> opens revision 3!
    let cycles_before = store.get_step_cycles(&feat_a).await.unwrap();
    engine_a
        .request_change(&feat_a, 2, "Ajustar copy del botón", None)
        .await
        .unwrap();
    approve_delivery(&engine_a, &store, &feat_a, None).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_a, "manual:3")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    assert_eq!(store.get_step_cycles(&feat_a).await.unwrap(), cycles_before);

    // AC-2: Confirm revision 3 -> clears notice from BOTH PRs, preserves related-prs, completes!
    engine_a.confirm_manual(&feat_a, 3).await.unwrap();
    wait_until(Duration::from_secs(10), || async {
        engine_a.get_feature(&feat_a).await.unwrap().status == FeatureStatus::Completed
    })
    .await;
    let prs_after = read_all_fake_gh_prs(&gh_a);
    assert_eq!(prs_after.len(), 2);
    for pr in &prs_after {
        let body = pr["body"].as_str().unwrap();
        assert!(
            !body.contains(DO_NOT_MERGE_START),
            "notice must be removed: {body}"
        );
        assert!(
            body.contains(RELATED_PRS_START),
            "rest of body must be preserved: {body}"
        );
    }

    // Part B (AC-8): complete_as_is -> reopen -> stale revision rejected without side effects!
    let gh_b = dir.path().join("gh_b");
    let setter_b = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["api", "web"],
            json!([{"id": "AC-1", "statement": "Manual check", "verification": "manual"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev_b_turns: Vec<String> = (0..6)
        .map(|i| json_turn_jsonl(json!({"summary": format!("dev-b-{i}")}), None))
        .collect();
    let dev_b = SpyProvider::new(FakeProvider::from_jsonl_turns(dev_b_turns).with_id("dev_p"))
        .with_on_turn(|role, wt_dir, count, _prompt| {
            if role == "developer" {
                std::fs::write(
                    wt_dir.join(format!("waive_{count}.txt")),
                    format!("v{count}\n"),
                )
                .unwrap();
            }
        });
    let rev_b_turns: Vec<String> = (0..6)
        .map(|_| json_turn_jsonl(json!({"findings": []}), None))
        .collect();
    let rev_b = SpyProvider::new(FakeProvider::from_jsonl_turns(rev_b_turns).with_id("rev_p"));
    let mut cfg_b = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter_b), Arc::new(dev_b), Arc::new(rev_b)]),
        test_git_config(&dir.path().join("wt_b"), &gh_b),
    );
    cfg_b.setter_provider = Some("setter_p".to_owned());
    cfg_b.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    let engine_b = EngineHandle::new(cfg_b);

    let feat_b = start_with_workflow(&engine_b, &store, &ws_id, "Waive & Reopen", wf).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_b, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_b = store
        .find_pending_task(&feat_b, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &del_b.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine_b.notify_task_resolved(&feat_b, &del_b.id);
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_b, "manual:1")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    engine_b
        .complete_as_is(&feat_b, 1, "Dispensa aprobada por QA")
        .await
        .unwrap();
    wait_until(Duration::from_secs(10), || async {
        engine_b.get_feature(&feat_b).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    let report_waived = engine_b.feature_report(&feat_b).await.unwrap();
    assert_eq!(
        report_waived.waiver_reason.as_deref(),
        Some("Dispensa aprobada por QA")
    );
    assert!(
        report_waived
            .criteria
            .iter()
            .any(|c| c.criterion_id == "AC-1" && c.status == "waived")
    );
    // Waived PRs MUST keep the do-not-merge notice!
    for pr in read_all_fake_gh_prs(&gh_b) {
        assert!(pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }

    // Reopen completed feature -> revision 2!
    let reopened = engine_b
        .reopen_feature(&feat_b, 1, "Se detectó regresión en staging")
        .await
        .unwrap();
    assert_eq!(reopened.status, FeatureStatus::Running);
    assert_eq!(reopened.delivery_revision, Some(2));
    approve_delivery(&engine_b, &store, &feat_b, None).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_b, "manual:2")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Stale confirm on revision 1 MUST be rejected without editing PRs or resolving manual:2!
    let stale_err = engine_b.confirm_manual(&feat_b, 1).await.unwrap_err();
    assert!(matches!(stale_err, engine::EngineError::InvalidState(_)));
    let task_rev2 = store
        .find_task_by_logical_key(&feat_b, "manual:2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task_rev2.status, kern_core::HumanTaskStatus::Pending);
    for pr in read_all_fake_gh_prs(&gh_b) {
        assert!(pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }
}

#[tokio::test]
async fn ac9_crash_recovery_reuses_finished_attempt_and_resumes_partial_pr_notice_edits() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["api", "web"]).await;
    let api_id = repos[0].id.clone();
    let finding_id =
        engine::review_model::finding_identity(&api_id, "src/a.rs", "bug", "Crash recovery bug");

    // Part A: Crash right after focused attempt checkpoints its final review step.
    let wf_attempt = r#"name: Crash Attempt
description: Restart after finished escalation attempt checkpoint.
repos: [api]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 1
"#;
    let high = json!({
        "severity": "HIGH",
        "file": "src/a.rs",
        "line": 3,
        "category": "bug",
        "title": "Crash recovery bug",
        "detail": "Fails edge case",
        "recommendation": "Fix it"
    });
    let setter_a = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["api"],
            json!([{"id": "AC-1", "statement": "Recovers cleanly", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev_a = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "init"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "try 1"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{
                    "findingId": finding_id,
                    "status": "fixed",
                    "description": "focused fix",
                    "reproductionTest": "test_crash_bug",
                    "reproductionResult": "failed"
                }]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    );
    let rev_a = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"findings": [high]}), None),
            json_turn_jsonl(
                json!({
                    "findings": [high],
                    "previousDecisions": [{"findingId": finding_id, "decision": "reopened", "reason": "still open"}]
                }),
                None,
            ),
            json_turn_jsonl(
                json!({
                    "findings": [],
                    "previousDecisions": [{"findingId": finding_id, "decision": "closed", "reason": "closed by focused"}]
                }),
                None,
            ),
        ])
        .with_id("rev_p"),
    );
    let providers_a = ProviderRegistry::new(vec![
        Arc::new(setter_a),
        Arc::new(dev_a.clone()),
        Arc::new(rev_a.clone()),
    ]);
    let crashed_attempt = Arc::new(AtomicBool::new(false));
    let flag_a = Arc::clone(&crashed_attempt);
    let mut cfg_a = EngineConfig::new(
        store.clone(),
        providers_a.clone(),
        test_git_config(&dir.path().join("wt_c1"), &dir.path().join("gh_c1")),
    );
    cfg_a.setter_provider = Some("setter_p".to_owned());
    cfg_a.crash_hook = Some(Arc::new(move |point| {
        matches!(point, CrashPoint::AfterRepairAttemptCheckpoint { .. })
            && !flag_a.swap(true, Ordering::SeqCst)
    }));
    let engine_a = EngineHandle::new(cfg_a);

    let feat_a = start_with_workflow(&engine_a, &store, &ws_id, "Crash attempt", wf_attempt).await;
    wait_until(Duration::from_secs(10), || async {
        crashed_attempt.load(Ordering::SeqCst)
    })
    .await;
    drop(engine_a);

    // Restart: must reuse finished focused attempt without running dev or reviewer again!
    let mut cfg_a2 = EngineConfig::new(
        store.clone(),
        providers_a,
        test_git_config(&dir.path().join("wt_c1"), &dir.path().join("gh_c1")),
    );
    cfg_a2.setter_provider = Some("setter_p".to_owned());
    let engine_a2 = EngineHandle::new(cfg_a2);
    engine_a2.resume_all_on_startup().await.unwrap();
    wait_until(Duration::from_secs(10), || async {
        engine_a2.get_feature(&feat_a).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    assert_eq!(
        dev_a.prompts_for_role("developer").len(),
        3,
        "focused attempt must not rerun"
    );
    assert_eq!(
        rev_a.prompts_for_role("reviewer").len(),
        3,
        "focused review must not rerun"
    );
    assert_eq!(store.list_repair_attempts(&feat_a).await.unwrap().len(), 1);
    assert_eq!(
        store
            .get_step_cycles(&feat_a)
            .await
            .unwrap()
            .get("reviewer")
            .copied()
            .unwrap_or(0),
        1
    );

    // Part B: Crash after editing PR #1 of 2 during confirm_manual -> restart reconciles PR #2!
    let wf_pr = r#"name: Crash Partial PR Notice
description: Partial PR notice clear recovery.
repos: [api, web]
agents:
  - id: setter
    name: Setter
    provider: setter_b
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: dev_b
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
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;
    let gh_b = dir.path().join("gh_c2");
    let setter_b = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["api", "web"],
            json!([{"id": "AC-1", "statement": "Manual verify both PRs", "verification": "manual"}]),
            None,
        ))
        .with_id("setter_b"),
    );
    let dev_b = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "api"}), None),
            json_turn_jsonl(json!({"summary": "web"}), None),
        ])
        .with_id("dev_b"),
    )
    .with_on_turn(|role, wt_dir, count, _prompt| {
        if role == "developer" {
            std::fs::write(wt_dir.join(format!("pr_{count}.txt")), "ok\n").unwrap();
        }
    });
    let providers_b = ProviderRegistry::new(vec![Arc::new(setter_b), Arc::new(dev_b)]);
    let crashed_pr = Arc::new(AtomicBool::new(false));
    let flag_b = Arc::clone(&crashed_pr);
    let arm_pr_crash = Arc::new(AtomicBool::new(false));
    let arm_flag = Arc::clone(&arm_pr_crash);
    let mut cfg_b = EngineConfig::new(
        store.clone(),
        providers_b.clone(),
        test_git_config(&dir.path().join("wt_c2"), &gh_b),
    );
    cfg_b.setter_provider = Some("setter_b".to_owned());
    cfg_b.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    cfg_b.crash_hook = Some(Arc::new(move |point| {
        arm_flag.load(Ordering::SeqCst)
            && matches!(point, CrashPoint::AfterPrNoticeEdited { .. })
            && !flag_b.swap(true, Ordering::SeqCst)
    }));
    let engine_b = EngineHandle::new(cfg_b);

    let feat_b = start_with_workflow(&engine_b, &store, &ws_id, "Crash PR edit", wf_pr).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_b, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_task = store
        .find_pending_task(&feat_b, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &del_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine_b.notify_task_resolved(&feat_b, &del_task.id);
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_b, "manual:1")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Arm crash during confirm_manual after PR #1 is edited!
    arm_pr_crash.store(true, Ordering::SeqCst);
    engine_b.confirm_manual(&feat_b, 1).await.unwrap();
    assert!(
        crashed_pr.load(Ordering::SeqCst),
        "expected crash after first PR notice edit"
    );

    // Partial state: 1 PR cleared, 1 PR still has notice, manual task STILL pending, feature NOT completed!
    let pending_recs = store
        .list_pending_pr_reconciliations(&feat_b)
        .await
        .unwrap();
    assert_eq!(pending_recs.len(), 1);
    let task_mid = store
        .find_task_by_logical_key(&feat_b, "manual:1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task_mid.status, kern_core::HumanTaskStatus::Pending);
    assert_ne!(
        engine_b.get_feature(&feat_b).await.unwrap().status,
        FeatureStatus::Completed
    );
    drop(engine_b);

    // Restart: resumes pending PR #2 edit, resolves the single manual task, and completes!
    let mut cfg_b2 = EngineConfig::new(
        store.clone(),
        providers_b,
        test_git_config(&dir.path().join("wt_c2"), &gh_b),
    );
    cfg_b2.setter_provider = Some("setter_b".to_owned());
    cfg_b2.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    let engine_b2 = EngineHandle::new(cfg_b2);
    engine_b2.resume_all_on_startup().await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine_b2.get_feature(&feat_b).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    assert!(
        store
            .list_pending_pr_reconciliations(&feat_b)
            .await
            .unwrap()
            .is_empty()
    );
    let prs_final = read_all_fake_gh_prs(&gh_b);
    assert_eq!(prs_final.len(), 2);
    for pr in &prs_final {
        assert!(!pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }
    let task_final = store
        .find_task_by_logical_key(&feat_b, "manual:1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task_final.status, kern_core::HumanTaskStatus::Resolved);
}

#[tokio::test]
async fn focused_check_failure_reaches_rescue_even_when_the_reviewer_closed_the_finding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let repo_id = repos[0].id.clone();
    let finding_id =
        engine::review_model::finding_identity(&repo_id, "src/lib.rs", "bug", "Broken edge case");

    let wf = r#"name: Fix1 Failed Checks In Repair
description: Failed checks in focused attempt must be fixed by rescue before delivery.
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
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: rescue_dev
    name: Rescue Developer
    provider: rescue_p
    permissions: write
    responsibility: Rescue
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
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
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 1
      escalate_to: rescue_dev
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

    let high = json!({
        "severity": "HIGH",
        "file": "src/lib.rs",
        "line": 4,
        "category": "bug",
        "title": "Broken edge case",
        "detail": "Panics on empty input",
        "recommendation": "Return error"
    });
    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Checks stay green", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "init"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "try 1"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{
                    "findingId": finding_id,
                    "status": "fixed",
                    "description": "focused edit that breaks build",
                    "reproductionTest": "test_empty_input",
                    "reproductionResult": "failed before fix"
                }]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    );
    let rescue = SpyProvider::new(FakeProvider::from_jsonl_str(summary_turn()).with_id("rescue_p"))
        .with_on_turn(|_, wt_dir, _, _| {
            std::fs::write(wt_dir.join("rescue.txt"), "build fixed\n").unwrap();
        });
    // Reviewer closes finding during focused attempt EVEN THOUGH checks failed!
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"findings": [high]}), None),
            json_turn_jsonl(
                json!({
                    "findings": [high],
                    "previousDecisions": [{"findingId": finding_id, "decision": "reopened", "reason": "still panics"}]
                }),
                None,
            ),
            json_turn_jsonl(
                json!({
                    "findings": [],
                    "previousDecisions": [{"findingId": finding_id, "decision": "closed", "reason": "code looks fixed"}]
                }),
                None,
            ),
            clean_review(),
        ])
        .with_id("rev_p"),
    );
    // Checks pass in cycle 1 & 2, then FAIL in focused attempt!
    let kern = Arc::new(EvidenceKernRunner::sequence(
        &store,
        vec![
            StepResult::Passed {
                output: Some(json!({"evidence": {"checks": {"ok": true, "cycle": 1}}})),
            },
            StepResult::Passed {
                output: Some(json!({"evidence": {"checks": {"ok": true, "cycle": 2}}})),
            },
            checks_failed("cargo build failed: syntax error"),
            checks_ok(),
        ],
    ));

    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(dev),
            Arc::new(reviewer.clone()),
            Arc::new(rescue.clone()),
        ]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = kern;
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Fix1 checks fail", wf).await;
    approve_delivery(&engine, &store, &feat_id, None).await;
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // 1. Reviewer in focused attempt received the CURRENT failed checks, NOT the old passing checks!
    let rev_prompts = reviewer.prompts_for_role("reviewer");
    assert_eq!(rev_prompts.len(), 4);
    assert!(
        rev_prompts[2].contains("cargo build failed: syntax error"),
        "reviewer must see current failed checks: {}",
        rev_prompts[2]
    );
    assert!(
        !rev_prompts[2].contains("\"ok\":true"),
        "reviewer must not receive stale passing checks: {}",
        rev_prompts[2]
    );

    let rescue_prompts = rescue.prompts_for_role("rescue_dev");
    assert_eq!(rescue_prompts.len(), 1);
    assert!(rescue_prompts[0].contains("cargo build failed: syntax error"));
    let attempts = store.list_repair_attempts(&feat_id).await.unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].stage, "focused");
    assert_eq!(attempts[0].status, "failed");
    assert_eq!(attempts[1].stage, "rescue");
    assert_eq!(attempts[1].status, "done");
    assert_eq!(attempts[0].cycle, attempts[1].cycle);
    assert_eq!(read_all_fake_gh_prs(&dir.path().join("gh")).len(), 1);
}

#[tokio::test]
async fn fix2_crash_on_confirm_manual_in_revision_2_resumes_without_creating_revision_3() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _repos) = setup_workspace(&store, dir.path(), &["api", "web"]).await;

    let wf = r#"name: Fix2 Crash Rev2
description: Crash during confirm_manual on revision 2 must not create revision 3.
repos: [api, web]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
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
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

    let gh_dir = dir.path().join("gh");
    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["api", "web"],
            json!([{"id": "AC-1", "statement": "Manual verify rev 2", "verification": "manual"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "api1"}), None),
            json_turn_jsonl(json!({"summary": "web1"}), None),
            json_turn_jsonl(json!({"summary": "api2"}), None),
            json_turn_jsonl(json!({"summary": "web2"}), None),
        ])
        .with_id("dev_p"),
    )
    .with_on_turn(|role, wt_dir, count, _prompt| {
        if role == "developer" {
            std::fs::write(
                wt_dir.join(format!("rev_{count}.txt")),
                format!("c{count}\n"),
            )
            .unwrap();
        }
    });
    let providers = ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]);
    let arm_crash = Arc::new(AtomicBool::new(false));
    let crashed = Arc::new(AtomicBool::new(false));
    let arm_flag = Arc::clone(&arm_crash);
    let crash_flag = Arc::clone(&crashed);

    let mut cfg = EngineConfig::new(
        store.clone(),
        providers.clone(),
        test_git_config(&dir.path().join("wt"), &gh_dir),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    cfg.crash_hook = Some(Arc::new(move |point| {
        arm_flag.load(Ordering::SeqCst)
            && matches!(point, CrashPoint::AfterPrNoticeEdited { .. })
            && !crash_flag.swap(true, Ordering::SeqCst)
    }));
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Fix2 rev2 crash", wf).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_task = store
        .find_pending_task(&feat_id, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &del_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat_id, &del_task.id);

    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_id, "manual:1")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Move to revision 2 via request_change.
    engine
        .request_change(&feat_id, 1, "Ajustar detalle", None)
        .await
        .unwrap();
    approve_delivery(&engine, &store, &feat_id, None).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_id, "manual:2")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Arm crash mid-confirm_manual on revision 2!
    arm_crash.store(true, Ordering::SeqCst);
    engine.confirm_manual(&feat_id, 2).await.unwrap();
    assert!(crashed.load(Ordering::SeqCst));
    assert_eq!(
        store
            .list_pending_pr_reconciliations(&feat_id)
            .await
            .unwrap()
            .len(),
        1
    );
    drop(engine);

    // Restart daemon: must clear remaining PR, resolve manual:2, complete WITHOUT creating rev 3!
    let mut cfg2 = EngineConfig::new(
        store.clone(),
        providers,
        test_git_config(&dir.path().join("wt"), &gh_dir),
    );
    cfg2.setter_provider = Some("setter_p".to_owned());
    cfg2.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    let engine2 = EngineHandle::new(cfg2);
    engine2.resume_all_on_startup().await.unwrap();

    wait_until(Duration::from_secs(10), || async {
        engine2.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    assert_eq!(
        store
            .current_delivery_revision(&feat_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert!(
        store
            .find_task_by_logical_key(&feat_id, "manual:3")
            .await
            .unwrap()
            .is_none(),
        "must not create manual:3 after rev 2 confirmation recovery"
    );
    for pr in read_all_fake_gh_prs(&gh_dir) {
        assert!(!pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }
}

#[tokio::test]
async fn fix3_manual_actions_rejected_while_revision_in_progress_or_feature_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _repos) = setup_workspace(&store, dir.path(), &["app"]).await;

    let wf = r#"name: Fix3 Revision Guards
description: Rejects manual actions while delivery revision is running or feature is cancelled.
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
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

    let gh_dir = dir.path().join("gh");
    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Manual check", "verification": "manual"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "v1"}), None),
            json_turn_jsonl(json!({"summary": "v2"}), None),
        ])
        .with_id("dev_p"),
    )
    .with_on_turn(|role, wt_dir, count, _prompt| {
        if role == "developer" {
            std::fs::write(wt_dir.join(format!("g_{count}.txt")), format!("v{count}\n")).unwrap();
        }
    });

    // Gate checks in rev 2 so we can test calling confirm_manual/complete_as_is while rev 2 is in flight!
    struct BlockingKernRunner {
        calls: AtomicUsize,
        entered_second: Arc<tokio::sync::Notify>,
        release_second: Arc<tokio::sync::Notify>,
    }
    impl KernStepRunner for BlockingKernRunner {
        fn run(&self, _ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let entered = Arc::clone(&self.entered_second);
            let release = Arc::clone(&self.release_second);
            Box::pin(async move {
                if n == 1 {
                    entered.notify_one();
                    release.notified().await;
                }
                StepResult::Passed {
                    output: Some(json!({"ok": true})),
                }
            })
        }
    }

    let entered_second = Arc::new(tokio::sync::Notify::new());
    let release_second = Arc::new(tokio::sync::Notify::new());
    let kern = Arc::new(BlockingKernRunner {
        calls: AtomicUsize::new(0),
        entered_second: Arc::clone(&entered_second),
        release_second: Arc::clone(&release_second),
    });

    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter), Arc::new(dev)]),
        test_git_config(&dir.path().join("wt"), &gh_dir),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = kern;
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Fix3 guards", wf).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feat_id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let del_task = store
        .find_pending_task(&feat_id, "delivery_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &del_task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feat_id, &del_task.id);
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_id, "manual:1")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // Trigger revision 2 and wait until it is mid-flight inside checks (before manual:2 exists!).
    engine
        .request_change(&feat_id, 1, "Cambiar copy", None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), entered_second.notified())
        .await
        .expect("revision 2 should reach checks");

    // While revision 2 is still running, confirm_manual & complete_as_is MUST be rejected!
    assert!(matches!(
        engine.confirm_manual(&feat_id, 2).await,
        Err(engine::EngineError::InvalidState(_))
    ));
    assert!(matches!(
        engine.complete_as_is(&feat_id, 2, "premature").await,
        Err(engine::EngineError::InvalidState(_))
    ));
    assert!(matches!(
        engine.request_change(&feat_id, 2, "premature", None).await,
        Err(engine::EngineError::InvalidState(_))
    ));
    // PR notice must remain intact.
    for pr in read_all_fake_gh_prs(&gh_dir) {
        assert!(pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }

    // Release revision 2 so manual:2 opens, then CANCEL the feature!
    release_second.notify_one();
    approve_delivery(&engine, &store, &feat_id, None).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_task_by_logical_key(&feat_id, "manual:2")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    engine
        .cancel_feature(&feat_id, Some("ya no hace falta".to_owned()))
        .await
        .unwrap();

    // After cancellation, manual actions on rev 2 MUST all be rejected without editing PRs!
    assert!(matches!(
        engine.confirm_manual(&feat_id, 2).await,
        Err(engine::EngineError::InvalidState(_))
    ));
    assert!(matches!(
        engine.complete_as_is(&feat_id, 2, "after cancel").await,
        Err(engine::EngineError::InvalidState(_))
    ));
    assert!(matches!(
        engine
            .reject_criterion(&feat_id, 2, "AC-1", "after cancel")
            .await,
        Err(engine::EngineError::InvalidState(_))
    ));
    assert!(matches!(
        engine
            .request_change(&feat_id, 2, "after cancel", None)
            .await,
        Err(engine::EngineError::InvalidState(_))
    ));
    for pr in read_all_fake_gh_prs(&gh_dir) {
        assert!(pr["body"].as_str().unwrap().contains(DO_NOT_MERGE_START));
    }
}

#[tokio::test]
async fn fix4_secondary_write_agent_qa_does_not_get_repair_prompt_or_overwrite_developer_responses()
{
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let repo_id = repos[0].id.clone();
    let finding_id =
        engine::review_model::finding_identity(&repo_id, "src/app.rs", "logic", "Missing guard");

    // Mirrors templates/completo.yaml: developer (write) -> qa (write, tests) -> checks -> reviewer (go_to: developer).
    let wf = r#"name: Fix4 Completo QA Flow
description: Secondary write agent qa must not receive repair prompt or overwrite developer responses.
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
    provider: dev_p
    permissions: write
    responsibility: Implement code
    deliverable: code
  - id: qa
    name: QA
    provider: qa_p
    permissions: write
    responsibility: Write automated tests
    deliverable: tests
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review diff
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: qa
    agent: qa
  - id: checks
    kern: checks
    on_failure:
      go_to: developer
      max_cycles: 2
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 1
"#;

    let high = json!({
        "severity": "HIGH",
        "file": "src/app.rs",
        "line": 7,
        "category": "logic",
        "title": "Missing guard",
        "detail": "Zero value divides by zero",
        "recommendation": "Reject zero"
    });
    let setter = SpyProvider::new(
        FakeProvider::from_jsonl_str(brief_jsonl(
            &["app"],
            json!([{"id": "AC-1", "statement": "Handles zero safely", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p"),
    );
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"summary": "initial impl"}), None),
            json_turn_jsonl(
                json!({"findingResponses": [{"findingId": finding_id, "status": "fixed", "description": "dev cycle 2 fix"}]}),
                None,
            ),
            json_turn_jsonl(
                json!({"findingResponses": [{
                    "findingId": finding_id,
                    "status": "fixed",
                    "description": "dev focused fix",
                    "reproductionTest": "test_zero_guard",
                    "reproductionResult": "panicked before fix"
                }]}),
                None,
            ),
        ])
        .with_id("dev_p"),
    );
    // QA returns normal text (NOT findingResponses JSON!) across cycle 1, cycle 2, and focused attempt!
    let qa = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            raw_text_turn_jsonl("QA added tests in cycle 1"),
            raw_text_turn_jsonl("QA updated tests in cycle 2"),
            raw_text_turn_jsonl("QA verified tests in focused attempt"),
        ])
        .with_id("qa_p"),
    );
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"findings": [high]}), None),
            json_turn_jsonl(
                json!({
                    "findings": [high],
                    "previousDecisions": [{"findingId": finding_id, "decision": "reopened", "reason": "still missing guard"}]
                }),
                None,
            ),
            json_turn_jsonl(
                json!({
                    "findings": [],
                    "previousDecisions": [{"findingId": finding_id, "decision": "closed", "reason": "guard added"}]
                }),
                None,
            ),
        ])
        .with_id("rev_p"),
    );

    let mut cfg = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(dev.clone()),
            Arc::new(qa.clone()),
            Arc::new(reviewer),
        ]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    cfg.setter_provider = Some("setter_p".to_owned());
    cfg.kern_runner = Arc::new(EvidenceKernRunner::always_pass(&store, json!({"ok": true})));
    cfg.qa_runner = Arc::new(PassingQa);
    cfg.data_dir = dir.path().join("kern-data");
    cfg.browser_install_command = "true".to_owned();
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Fix4 QA flow", wf).await;
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // QA ran 3 times and NEVER received the repair prompt!
    let qa_prompts = qa.prompts_for_role("qa");
    assert_eq!(qa_prompts.len(), 3);
    for prompt in &qa_prompts {
        assert!(
            !prompt.contains("# Repair blocking findings"),
            "qa must not receive repair prompt: {prompt}"
        );
    }
    // QA reused its session instead of being forced into fresh_session by focused cursor!
    let qa_sessions = qa.sessions_for_role("qa");
    assert!(!qa_sessions[0].resumed);
    assert!(
        qa_sessions[2].resumed,
        "qa should not be forced into fresh_session during focused attempt"
    );

    // Developer's findingResponses were preserved (not overwritten by QA)!
    let findings = engine.feature_findings(&feat_id).await.unwrap();
    let f = findings
        .findings
        .iter()
        .find(|item| item.finding_id == finding_id)
        .expect("finding present");
    assert_eq!(f.responses.len(), 2);
    assert_eq!(f.responses[0].description, "dev cycle 2 fix");
    assert_eq!(f.responses[1].description, "dev focused fix");
    assert_eq!(
        f.responses[1].reproduction_test.as_deref(),
        Some("test_zero_guard")
    );
}

const REVISION_WORKFLOW: &str = r#"name: Delivery Revision Failures
description: Failures inside a delivery revision follow the step rule.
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
    provider: dev_p
    permissions: write
    responsibility: Code
    deliverable: code
  - id: rescue_dev
    name: Rescue Dev
    provider: rescue_p
    permissions: write
    responsibility: Rescue
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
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
      max_cycles: 1
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer
      max_cycles: 1
      escalate_to: rescue_dev
  - id: delivery_approval
    approval: delivery
  - id: commit
    kern: commit
  - id: pull_request
    kern: pull_request
"#;

struct RevisionScenario {
    store: Store,
    engine: EngineHandle,
    feature_id: String,
    dev: SpyProvider,
    rescue: SpyProvider,
    reviewer: SpyProvider,
}

impl RevisionScenario {
    /// Runs the feature until the checklist of the first delivery is open.
    async fn start(
        dir: &Path,
        store: Store,
        ws_id: &str,
        dev_turns: Vec<String>,
        rescue_turns: Vec<String>,
        review_turns: Vec<String>,
        checks: Vec<StepResult>,
    ) -> Self {
        let criteria = json!([
            {"id": "AC-1", "statement": "Manual check", "verification": "manual"},
            {"id": "AC-2", "statement": "Nobody verified this", "verification": "integration"}
        ]);
        let scenario = Self::deliver(
            dir,
            store,
            ws_id,
            criteria,
            dev_turns,
            rescue_turns,
            review_turns,
            checks,
        )
        .await;
        scenario.wait_manual(1).await;
        scenario
    }

    /// Runs the feature and approves its first delivery.
    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        dir: &Path,
        store: Store,
        ws_id: &str,
        criteria: Value,
        dev_turns: Vec<String>,
        rescue_turns: Vec<String>,
        review_turns: Vec<String>,
        checks: Vec<StepResult>,
    ) -> Self {
        let setter = SpyProvider::new(
            FakeProvider::from_jsonl_str(brief_jsonl(&["app"], criteria, None)).with_id("setter_p"),
        );
        let dev = SpyProvider::new(FakeProvider::from_jsonl_turns(dev_turns).with_id("dev_p"))
            .with_on_turn(|_role, wt_dir, count, _prompt| {
                std::fs::write(wt_dir.join(format!("dev_{count}.txt")), "x\n").unwrap();
            });
        let rescue =
            SpyProvider::new(FakeProvider::from_jsonl_turns(rescue_turns).with_id("rescue_p"));
        let reviewer =
            SpyProvider::new(FakeProvider::from_jsonl_turns(review_turns).with_id("rev_p"));
        let mut cfg = EngineConfig::new(
            store.clone(),
            ProviderRegistry::new(vec![
                Arc::new(setter),
                Arc::new(dev.clone()),
                Arc::new(rescue.clone()),
                Arc::new(reviewer.clone()),
            ]),
            test_git_config(&dir.join("wt"), &dir.join("gh")),
        );
        cfg.setter_provider = Some("setter_p".to_owned());
        cfg.kern_runner = Arc::new(EvidenceKernRunner::sequence(&store, checks));
        let engine = EngineHandle::new(cfg);
        let feature_id =
            start_with_workflow(&engine, &store, ws_id, "Revision", REVISION_WORKFLOW).await;
        let scenario = Self {
            store,
            engine,
            feature_id,
            dev,
            rescue,
            reviewer,
        };
        scenario.approve_delivery(None).await;
        scenario
    }

    async fn approve_delivery(&self, data: Option<Value>) {
        approve_delivery(&self.engine, &self.store, &self.feature_id, data).await;
    }

    async fn worktree(&self) -> store::FeatureWorktreeRecord {
        self.store
            .list_feature_worktrees(&self.feature_id)
            .await
            .unwrap()
            .remove(0)
    }

    /// Checks that the revision stops at a new approval with its change still uncommitted,
    /// then approves it with an edited message and checks the commit.
    async fn assert_waits_for_new_approval(&self, revision: u32, reason: &str, head: &str) {
        let task = wait_delivery_approval(&self.store, &self.feature_id).await;
        let keyed = self
            .store
            .find_task_by_logical_key(
                &self.feature_id,
                &format!("approval:delivery_approval:1:delivery:{revision}"),
            )
            .await
            .unwrap()
            .expect("the approval belongs to the revision");
        assert_eq!(keyed.id, task.id);
        assert!(
            task.instructions_md.contains(reason),
            "{}",
            task.instructions_md
        );

        // Give a wrongly skipped approval time to commit.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let worktree = self.worktree().await;
        let path = Path::new(&worktree.path);
        assert_eq!(git_ok(path, &["rev-parse", "HEAD"]), head);
        assert!(!git_ok(path, &["status", "--porcelain"]).is_empty());
        let feature = self.engine.get_feature(&self.feature_id).await.unwrap();
        assert_ne!(feature.status, FeatureStatus::Completed);
        let manual = self
            .store
            .find_task_by_logical_key(&self.feature_id, &format!("manual:{revision}"))
            .await
            .unwrap();
        assert!(manual.is_none());

        self.approve_delivery(Some(json!({"repos": [{
            "repoId": worktree.repo_id,
            "commitMessage": "fix: mensaje nuevo aprobado"
        }]})))
        .await;
        wait_until(Duration::from_secs(10), || async {
            git_ok(path, &["rev-parse", "HEAD"]) != head
        })
        .await;
        let subject = git_ok(path, &["log", "-1", "--format=%s"]);
        assert_eq!(subject.trim(), "fix: mensaje nuevo aprobado");
    }

    async fn wait_manual(&self, revision: u32) {
        wait_until(Duration::from_secs(10), || async {
            let feature = self.engine.get_feature(&self.feature_id).await.unwrap();
            assert_ne!(
                feature.status,
                FeatureStatus::Blocked,
                "revision {revision} must not block"
            );
            self.store
                .find_task_by_logical_key(&self.feature_id, &format!("manual:{revision}"))
                .await
                .unwrap()
                .is_some()
        })
        .await;
    }

    async fn wait_status(&self, status: FeatureStatus) {
        wait_until(Duration::from_secs(10), || async {
            let feature = self.engine.get_feature(&self.feature_id).await.unwrap();
            feature.status == status
        })
        .await;
    }
}

fn checks_ok() -> StepResult {
    StepResult::Passed {
        output: Some(json!({"ok": true})),
    }
}

fn checks_failed(message: &str) -> StepResult {
    StepResult::Failed {
        findings: vec![message.to_owned()],
    }
}

fn summary_turn() -> String {
    json_turn_jsonl(json!({"summary": "done"}), None)
}

fn clean_review() -> String {
    json_turn_jsonl(json!({"findings": []}), None)
}

fn fixed_response(finding_id: &str, description: &str) -> Value {
    json!({"findingResponses": [{
        "findingId": finding_id,
        "status": "fixed",
        "description": description,
        "reproductionTest": "test_repro",
        "reproductionResult": "failed before the fix"
    }]})
}

fn decision(finding_id: &str, decision: &str) -> Value {
    json!({"findings": [], "previousDecisions": [{
        "findingId": finding_id, "decision": decision, "reason": "checked the diff"
    }]})
}

fn fenced_turn(value: &Value) -> String {
    raw_text_turn_jsonl(&format!(
        "Miré `items[0]`:\n\n```json\n{value}\n```\n\nListo."
    ))
}

async fn wait_delivery_approval(store: &Store, feature_id: &str) -> store::HumanTaskRecord {
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(feature_id, "delivery_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    store
        .find_pending_task(feature_id, "delivery_approval")
        .await
        .unwrap()
        .unwrap()
}

async fn approve_delivery(
    engine: &EngineHandle,
    store: &Store,
    feature_id: &str,
    data: Option<Value>,
) {
    let task = wait_delivery_approval(store, feature_id).await;
    store
        .respond_human_task(
            &task.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(feature_id, &task.id);
}

#[tokio::test]
async fn delivery_revision_waits_for_a_new_approval_before_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        (0..2).map(|_| summary_turn()).collect(),
        vec![],
        (0..2).map(|_| clean_review()).collect(),
        vec![checks_ok(), checks_ok()],
    )
    .await;
    let head = git_ok(
        Path::new(&run.worktree().await.path),
        &["rev-parse", "HEAD"],
    );

    run.engine
        .request_change(&run.feature_id, 1, "Ajustar el copy", None)
        .await
        .unwrap();
    run.assert_waits_for_new_approval(2, "Ajustar el copy", &head)
        .await;
    run.wait_manual(2).await;
}

#[tokio::test]
async fn reopened_feature_without_manual_criteria_waits_for_a_new_approval() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let run = RevisionScenario::deliver(
        dir.path(),
        store,
        &ws_id,
        json!([{"id": "AC-1", "statement": "Covered by tests", "verification": "unit"}]),
        (0..2).map(|_| summary_turn()).collect(),
        vec![],
        (0..2).map(|_| clean_review()).collect(),
        vec![checks_ok(), checks_ok()],
    )
    .await;
    run.wait_status(FeatureStatus::Completed).await;
    let head = git_ok(
        Path::new(&run.worktree().await.path),
        &["rev-parse", "HEAD"],
    );

    let reopened = run
        .engine
        .reopen_feature(&run.feature_id, 1, "Regresión en staging")
        .await
        .unwrap();
    assert_eq!(reopened.delivery_revision, Some(2));
    run.assert_waits_for_new_approval(2, "Regresión en staging", &head)
        .await;
    run.wait_status(FeatureStatus::Completed).await;
}

#[tokio::test]
async fn failed_check_in_delivery_revision_returns_to_developer_and_respects_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        (0..8).map(|_| summary_turn()).collect(),
        vec![],
        (0..4).map(|_| clean_review()).collect(),
        vec![
            checks_ok(),
            // Revision 2: one failure, then green.
            checks_failed("lint roto en app.rs"),
            checks_ok(),
            // Revision 3 starts with its own limit and uses it up.
            checks_failed("build roto 1"),
            checks_failed("build roto 2"),
        ],
    )
    .await;

    run.engine
        .request_change(&run.feature_id, 1, "Ajustar el copy", None)
        .await
        .unwrap();
    run.approve_delivery(None).await;
    run.wait_manual(2).await;
    let prompts = run.dev.prompts_for_role("developer");
    assert_eq!(prompts.len(), 3);
    assert!(prompts[2].contains("lint roto en app.rs"), "{}", prompts[2]);
    assert!(prompts[2].contains("Ajustar el copy"), "{}", prompts[2]);
    // The failed run never reached review: first delivery plus the green run.
    assert_eq!(run.reviewer.prompts_for_role("reviewer").len(), 2);
    let cycles = run.store.get_step_cycles(&run.feature_id).await.unwrap();
    assert!(cycles.is_empty(), "{cycles:?}");

    run.engine
        .request_change(&run.feature_id, 2, "Otro ajuste", None)
        .await
        .unwrap();
    run.wait_status(FeatureStatus::Blocked).await;
    let prompts = run.dev.prompts_for_role("developer");
    assert_eq!(prompts.len(), 5);
    assert!(
        !prompts[3].contains("lint roto"),
        "a check that passed later is not a current failure: {}",
        prompts[3]
    );
    let inbox = run
        .store
        .list_inbox(store::InboxFilter {
            workspace_id: None,
            feature_id: Some(run.feature_id.clone()),
        })
        .await
        .unwrap();
    assert!(
        inbox
            .iter()
            .any(|task| task.kind == HumanTaskKind::TechnicalBlock
                && task.instructions_md.contains("build roto 2"))
    );
}

#[tokio::test]
async fn delivery_revision_does_not_reuse_the_evidence_of_the_previous_run() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        (0..4).map(|_| summary_turn()).collect(),
        vec![],
        (0..4).map(|_| clean_review()).collect(),
        vec![
            checks_ok(),
            // Revision 2 repeats the cycle: green, but without the criterion's test.
            StepResult::Passed { output: None },
            checks_ok(),
        ],
    )
    .await;
    run.engine
        .request_change(&run.feature_id, 1, "Ajustar el copy", None)
        .await
        .unwrap();
    run.approve_delivery(None).await;
    run.wait_manual(2).await;
    let prompts = run.dev.prompts_for_role("developer");
    assert_eq!(prompts.len(), 3);
    assert!(prompts[2].contains("Falta evidencia de"), "{}", prompts[2]);
}

#[tokio::test]
async fn each_developer_repairs_only_the_findings_of_its_repository() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["api", "web"]).await;
    let web = repos.iter().find(|repo| repo.name == "web").unwrap();
    let id = engine::review_model::finding_identity(&web.id, "src/a.ts", "bug", "Broken form");
    let workflow = r#"name: Two Developers
description: One Developer per repository.
repos: [api, web]
agents:
  - id: setter
    name: Setter
    provider: setter_p
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer-api
    name: Developer API
    provider: api_p
    permissions: write
    repos: [api]
    responsibility: Code
    deliverable: code
  - id: developer-web
    name: Developer Web
    provider: web_p
    permissions: write
    repos: [web]
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: rev_p
    permissions: read
    responsibility: Review
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer-api
    agent: developer-api
  - id: developer-web
    agent: developer-web
  - id: checks
    kern: checks
    on_failure:
      go_to: developer-api
      max_cycles: 2
  - id: reviewer
    agent: reviewer
    on_failure:
      go_to: developer-api
      max_cycles: 2
"#;
    let high = json!({"findings": [{
        "severity": "HIGH", "file": "src/a.ts", "line": 2, "category": "bug",
        "title": "Broken form", "detail": "Fails on empty input", "recommendation": "Guard it"
    }]});
    let closed = json!({
        "findings": [],
        "previousDecisions": [{"findingId": id, "decision": "closed", "reason": "guarded"}]
    });
    let fixed = json!({"findingResponses": [
        {"findingId": id, "status": "fixed", "description": "guard added"}
    ]});
    let write = |_: &str, path: &Path, count: usize, _: &str| {
        std::fs::write(path.join(format!("change_{count}.txt")), "x\n").unwrap();
    };
    let api = SpyProvider::new(
        FakeProvider::from_jsonl_turns([summary_turn(), summary_turn()]).with_id("api_p"),
    )
    .with_on_turn(write);
    let web = SpyProvider::new(
        FakeProvider::from_jsonl_turns([summary_turn(), json_turn_jsonl(fixed, None)])
            .with_id("web_p"),
    )
    .with_on_turn(write);
    // The Reviewer takes the repositories in order: api and web, twice.
    let reviewer = FakeProvider::from_jsonl_turns([
        clean_review(),
        json_turn_jsonl(high, None),
        clean_review(),
        json_turn_jsonl(closed, None),
    ])
    .with_id("rev_p");
    let setter = FakeProvider::from_jsonl_str(brief_jsonl(
        &["api", "web"],
        json!([{"id": "AC-1", "statement": "Works", "verification": "unit"}]),
        None,
    ))
    .with_id("setter_p");
    let mut config = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(api.clone()),
            Arc::new(web.clone()),
            Arc::new(SpyProvider::new(reviewer)),
        ]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    config.setter_provider = Some("setter_p".to_owned());
    config.kern_runner = Arc::new(EvidenceKernRunner::sequence(&store, vec![checks_ok()]));
    let engine = EngineHandle::new(config);
    let feature = start_with_workflow(&engine, &store, &ws_id, "Two developers", workflow).await;
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feature).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // Nothing to repair in `api`: its Developer does not spend another turn.
    assert_eq!(api.prompts_for_role("developer-api").len(), 1);
    let prompts = web.prompts_for_role("developer-web");
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains(&id), "{}", prompts[1]);
    let findings = engine.feature_findings(&feature).await.unwrap().findings;
    assert_eq!(findings[0].responses[0].description, "guard added");
}

#[tokio::test]
async fn high_finding_in_delivery_revision_escalates_and_still_delivers() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let id =
        engine::review_model::finding_identity(&repos[0].id, "src/a.rs", "bug", "Broken change");
    let high = json!({"findings": [{
        "severity": "HIGH", "file": "src/a.rs", "line": 2, "category": "bug",
        "title": "Broken change", "detail": "Fails on empty input", "recommendation": "Guard it"
    }]});
    let turn = |value: Value| json_turn_jsonl(value, None);
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        vec![
            summary_turn(),
            // Revision 2: change, normal repair, focused attempt.
            summary_turn(),
            turn(fixed_response(&id, "normal repair")),
            turn(fixed_response(&id, "focused repair")),
            // Revision 3: the same path at the same visible cycle.
            summary_turn(),
            turn(fixed_response(&id, "normal repair rev 3")),
            turn(fixed_response(&id, "focused repair rev 3")),
        ],
        vec![turn(fixed_response(&id, "rescue repair"))],
        vec![
            clean_review(),
            turn(high.clone()),
            turn(decision(&id, "reopened")),
            turn(decision(&id, "reopened")),
            turn(decision(&id, "closed")),
            turn(high),
            turn(decision(&id, "reopened")),
            turn(decision(&id, "closed")),
        ],
        // The focused attempt of revision 2 also breaks the checks.
        vec![
            checks_ok(),
            checks_ok(),
            checks_ok(),
            checks_failed("typecheck roto en el enfocado"),
            checks_ok(),
        ],
    )
    .await;

    run.engine
        .reject_criterion(&run.feature_id, 1, "AC-1", "No funciona")
        .await
        .unwrap();
    run.approve_delivery(None).await;
    run.wait_manual(2).await;
    assert_eq!(run.dev.prompts_for_role("developer").len(), 4);
    let rescue_prompts = run.rescue.prompts_for_role("rescue_dev");
    assert_eq!(rescue_prompts.len(), 1);
    assert!(
        rescue_prompts[0].contains("typecheck roto en el enfocado"),
        "{}",
        rescue_prompts[0]
    );

    run.engine
        .request_change(&run.feature_id, 2, "Otro cambio", None)
        .await
        .unwrap();
    run.approve_delivery(None).await;
    run.wait_manual(3).await;
    assert_eq!(run.dev.prompts_for_role("developer").len(), 7);
    let attempts = run
        .store
        .list_repair_attempts(&run.feature_id)
        .await
        .unwrap();
    assert_eq!(attempts.len(), 3, "{attempts:?}");
    let cycles = run.store.get_step_cycles(&run.feature_id).await.unwrap();
    assert!(cycles.is_empty(), "{cycles:?}");

    // Every change made in the revisions was committed before the checklist opened.
    let worktrees = run
        .store
        .list_feature_worktrees(&run.feature_id)
        .await
        .unwrap();
    let pending = git_ok(Path::new(&worktrees[0].path), &["status", "--porcelain"]);
    assert!(pending.is_empty(), "{pending}");

    run.engine.confirm_manual(&run.feature_id, 3).await.unwrap();
    run.wait_status(FeatureStatus::Completed).await;
    let report = run.engine.feature_report(&run.feature_id).await.unwrap();
    let criterion = |id: &str| {
        report
            .criteria
            .iter()
            .find(|item| item.criterion_id == id)
            .unwrap()
    };
    assert_eq!(criterion("AC-1").status, "confirmed");
    // No step recorded a result for AC-2.
    assert_eq!(criterion("AC-2").status, "pending");
    assert_eq!(criterion("AC-2").evidence, None);
}

#[tokio::test]
async fn repair_reads_fenced_json_corrects_bad_answers_and_shows_failed_checks() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let id = engine::review_model::finding_identity(&repos[0].id, "src/a.rs", "bug", "Bad guard");
    let high = json!({"findings": [{
        "severity": "HIGH", "file": "src/a.rs", "line": 2, "category": "bug",
        "title": "Bad guard", "detail": "Wrong branch", "recommendation": "Flip it"
    }]});
    let rejected_by_adapter = serde_json::to_string(&AgentEvent::TurnFailed {
        error_class: agents::ErrorClass::Agent,
        message: "structured output failed schema validation: $.findingResponses".to_owned(),
        reset_at: None,
        exit_code: None,
    })
    .unwrap();
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        vec![
            summary_turn(),
            // First repair: prose only, then a fenced correction.
            raw_text_turn_jsonl("Listo, lo corregí."),
            fenced_turn(&fixed_response(&id, "flipped the branch")),
            // Second repair, after the failed check: the adapter rejects the first answer.
            rejected_by_adapter,
            fenced_turn(&fixed_response(&id, "also fixed the lint")),
        ],
        vec![],
        vec![fenced_turn(&high), fenced_turn(&decision(&id, "closed"))],
        vec![
            checks_ok(),
            checks_failed("clippy: unused variable"),
            checks_ok(),
        ],
    )
    .await;

    let prompts = run.dev.prompts_for_role("developer");
    assert_eq!(prompts.len(), 5);
    assert!(prompts[1].contains(&id));
    assert!(!prompts[1].contains("clippy: unused variable"));
    assert!(prompts[2].contains("could not be read"), "{}", prompts[2]);
    assert!(prompts[3].contains(&id));
    assert!(
        prompts[3].contains("clippy: unused variable"),
        "the repair must show the failed check: {}",
        prompts[3]
    );
    assert!(prompts[4].contains("could not be read"), "{}", prompts[4]);

    // Only the turns that must return JSON ask the provider for it.
    let dev_schemas: Vec<bool> = run
        .dev
        .sessions_for_role("developer")
        .iter()
        .map(|session| session.output_schema.is_some())
        .collect();
    assert_eq!(dev_schemas, [false, true, true]);
    assert!(
        run.reviewer
            .sessions_for_role("reviewer")
            .iter()
            .all(|session| session.output_schema.is_some())
    );

    let findings = run.engine.feature_findings(&run.feature_id).await.unwrap();
    assert_eq!(findings.findings[0].status, "closed");
    let descriptions: Vec<&str> = findings.findings[0]
        .responses
        .iter()
        .map(|response| response.description.as_str())
        .collect();
    assert_eq!(descriptions, ["flipped the branch", "also fixed the lint"]);
}

#[tokio::test]
async fn review_diff_excludes_sensitive_paths_and_both_rename_endpoints() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_temp_repo(dir.path(), "app");
    let sensitive = [
        ("a folder/.env", "SYNTHETIC_SPACED_PATH"),
        ("quoted/llave \"ó\".pem", "SYNTHETIC_QUOTED_PATH"),
        ("rename source/.env", "SYNTHETIC_RENAME_OUT"),
        ("rename source/public.txt", "SYNTHETIC_RENAME_IN"),
    ];
    for (path, marker) in sensitive {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{marker}\n").repeat(10)).unwrap();
    }
    git_ok(
        &repo,
        &["add", "-f", "--", "a folder", "quoted", "rename source"],
    );
    git_ok(&repo, &["commit", "-m", "synthetic fixtures"]);
    let base = git_ok(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join(sensitive[0].0), "SYNTHETIC_SPACED_PATH changed\n").unwrap();
    std::fs::write(repo.join(sensitive[1].0), "SYNTHETIC_QUOTED_PATH changed\n").unwrap();
    git_ok(
        &repo,
        &["mv", "rename source/.env", "rename source/now public.txt"],
    );
    git_ok(
        &repo,
        &[
            "mv",
            "rename source/public.txt",
            "rename source/now private.key",
        ],
    );
    for (path, marker) in [
        ("rename source/now public.txt", sensitive[2].1),
        ("rename source/now private.key", sensitive[3].1),
    ] {
        std::fs::write(
            repo.join(path),
            format!(
                "{body}extra line\n",
                body = format!("{marker}\n").repeat(10)
            ),
        )
        .unwrap();
    }
    std::fs::write(repo.join("README.md"), "visible tracked change\n").unwrap();
    std::fs::write(repo.join("visible file.txt"), "visible untracked change\n").unwrap();
    let before = git_ok(&repo, &["diff", "--cached", "--name-status"]);
    let cli = git::GitCli::new(GitConfig::new(dir.path().join("wt")));
    let diff = git::diff_for_review(&cli, &repo, &base).await.unwrap();
    for (_, marker) in sensitive {
        assert!(!diff.contains(marker));
    }
    assert!(diff.contains("+visible tracked change"));
    assert!(diff.contains("+visible untracked change"));
    assert_eq!(
        git_ok(&repo, &["diff", "--cached", "--name-status"]),
        before
    );
}

#[tokio::test]
async fn confirm_and_waive_accept_only_one_decision() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let scenario = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        vec![summary_turn()],
        vec![],
        vec![clean_review()],
        vec![checks_ok()],
    )
    .await;
    let (confirm, waive) = tokio::join!(
        scenario.engine.confirm_manual(&scenario.feature_id, 1),
        scenario
            .engine
            .complete_as_is(&scenario.feature_id, 1, "Accept the outstanding check"),
    );
    assert_ne!(confirm.is_ok(), waive.is_ok());
    assert!(matches!(
        confirm.as_ref().err().or(waive.as_ref().err()),
        Some(engine::EngineError::InvalidState(_))
    ));
    scenario.wait_status(FeatureStatus::Completed).await;
    let status = if confirm.is_ok() {
        "confirmed"
    } else {
        "waived"
    };
    let revision = scenario
        .store
        .current_delivery_revision(&scenario.feature_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(revision.status, status);
    let items = scenario
        .store
        .list_checklist(&scenario.feature_id, 1)
        .await
        .unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|item| item.status == status));
    let prs = read_all_fake_gh_prs(&dir.path().join("gh"));
    assert_eq!(prs.len(), 1);
    assert_eq!(
        prs[0]["body"]
            .as_str()
            .unwrap()
            .contains(DO_NOT_MERGE_START),
        waive.is_ok()
    );
}

#[tokio::test]
async fn confirmation_recovers_at_each_transaction_boundary() {
    for (point, queued_edits, notice_present, committed) in [
        (CrashPoint::BeforeManualConfirmationIntent, 0, true, false),
        (CrashPoint::AfterManualConfirmationIntent, 1, true, false),
        (
            CrashPoint::BeforeManualConfirmationFinalized,
            0,
            false,
            false,
        ),
        (CrashPoint::AfterManualConfirmationFinalized, 0, false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("gh");
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
        let RevisionScenario {
            engine, feature_id, ..
        } = RevisionScenario::start(
            dir.path(),
            store.clone(),
            &ws_id,
            vec![summary_turn()],
            vec![],
            vec![clean_review()],
            vec![checks_ok()],
        )
        .await;
        drop(engine);
        let before_intent = matches!(point, CrashPoint::BeforeManualConfirmationIntent);
        let mut config = EngineConfig::new(
            store.clone(),
            ProviderRegistry::new(vec![]),
            test_git_config(&dir.path().join("wt"), &gh),
        );
        config.crash_hook = Some(Arc::new(move |candidate| *candidate == point));
        let interrupted = EngineHandle::new(config);
        interrupted.confirm_manual(&feature_id, 1).await.unwrap();
        let revision = store
            .current_delivery_revision(&feature_id)
            .await
            .unwrap()
            .unwrap();
        let task = store
            .find_task_by_logical_key(&feature_id, "manual:1")
            .await
            .unwrap()
            .unwrap();
        let checklist = store.list_checklist(&feature_id, 1).await.unwrap();
        let expected_check = if committed { "confirmed" } else { "pending" };
        assert_eq!(
            revision.status,
            if committed { "confirmed" } else { "active" }
        );
        assert_eq!(
            task.status == kern_core::HumanTaskStatus::Resolved,
            committed
        );
        assert!(!checklist.is_empty());
        assert!(checklist.iter().all(|item| item.status == expected_check));
        assert_eq!(
            store
                .list_pending_pr_reconciliations(&feature_id)
                .await
                .unwrap()
                .len(),
            queued_edits
        );
        assert_eq!(
            read_all_fake_gh_prs(&gh)[0]["body"]
                .as_str()
                .unwrap()
                .contains(DO_NOT_MERGE_START),
            notice_present
        );
        if !before_intent {
            assert!(matches!(
                interrupted
                    .complete_as_is(&feature_id, 1, "stale waiver")
                    .await,
                Err(engine::EngineError::InvalidState(_))
            ));
        }
        drop(interrupted);

        let restarted = EngineHandle::new(EngineConfig::new(
            store.clone(),
            ProviderRegistry::new(vec![]),
            test_git_config(&dir.path().join("wt"), &gh),
        ));
        restarted.resume_all_on_startup().await.unwrap();
        if before_intent {
            assert_eq!(
                restarted.get_feature(&feature_id).await.unwrap().status,
                FeatureStatus::WaitingForUser
            );
            restarted.confirm_manual(&feature_id, 1).await.unwrap();
        }
        wait_until(Duration::from_secs(10), || async {
            restarted.get_feature(&feature_id).await.unwrap().status == FeatureStatus::Completed
        })
        .await;
        assert!(
            !read_all_fake_gh_prs(&gh)[0]["body"]
                .as_str()
                .unwrap()
                .contains(DO_NOT_MERGE_START)
        );
        let resolved = store.get_human_task(&task.id).await.unwrap();
        assert_eq!(resolved.status, kern_core::HumanTaskStatus::Resolved);
    }
}

#[tokio::test]
async fn contradictory_reviewer_output_does_not_close_a_blocking_finding() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let high = json!({
        "severity": "HIGH", "file": "README.md", "line": 1, "category": "bug",
        "title": "Broken edge case", "detail": "Fails on empty input", "recommendation": "Check input"
    });
    let id = engine::review_model::finding_identity(
        &repos[0].id,
        "README.md",
        "bug",
        "Broken edge case",
    );
    let mut contradictory = decision(&id, "closed");
    contradictory["findings"] = json!([high]);
    let setter = FakeProvider::from_jsonl_str(brief_jsonl(
        &["app"],
        json!([{"id": "AC-1", "statement": "Reject empty input", "verification": "unit"}]),
        None,
    ))
    .with_id("setter_p");
    let developer = FakeProvider::from_jsonl_turns([
        summary_turn(),
        json_turn_jsonl(fixed_response(&id, "restore validation"), None),
    ])
    .with_id("dev_p");
    developer.share_turns_across_sessions();
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            json_turn_jsonl(json!({"findings": [high]}), None),
            json_turn_jsonl(contradictory, None),
        ])
        .with_id("rev_p"),
    );
    let mut config = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(developer),
            Arc::new(reviewer.clone()),
        ]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    config.setter_provider = Some("setter_p".to_owned());
    config.kern_runner = Arc::new(EvidenceKernRunner::sequence(&store, vec![checks_ok()]));
    let engine = EngineHandle::new(config);
    let feature = start_with_workflow(
        &engine,
        &store,
        &ws_id,
        "Contradictory review",
        REVISION_WORKFLOW,
    )
    .await;
    wait_until(Duration::from_secs(10), || async {
        store
            .list_feature_steps(&feature)
            .await
            .unwrap()
            .iter()
            .any(|step| {
                step.step_id == "reviewer"
                    && step.cycle == 2
                    && step.status == store::StepStatus::Failed
                    && step
                        .findings_json
                        .as_deref()
                        .is_some_and(|findings| findings.contains("Review contradictorio"))
            })
    })
    .await;
    let observations = store.list_observations(&feature).await.unwrap();
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].status, "open");
    assert!(
        store
            .find_pending_task(&feature, "delivery_approval")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(reviewer.prompts_for_role("reviewer").len(), 2);
}

struct InvalidateReviewWorktree {
    store: Store,
    active: bool,
}

impl KernStepRunner for InvalidateReviewWorktree {
    fn run(&self, ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        Box::pin(async move {
            if let Some(repo) = ctx.repos.iter().find(|repo| repo.repo_name == "app") {
                if self.active {
                    std::fs::remove_dir_all(&repo.worktree_path).unwrap();
                } else {
                    self.store
                        .update_feature_worktree_state(
                            &ctx.feature_id,
                            &repo.repo_id,
                            store::WorktreeState::Kept,
                        )
                        .await
                        .unwrap();
                }
            }
            record_evidence(&self.store, &ctx).await;
            checks_ok()
        })
    }
}

#[tokio::test]
async fn reviewer_never_dispatches_without_an_active_worktree_and_readable_diff() {
    for (active, repos, message) in [
        (false, vec!["app"], "requiere un worktree activo"),
        (false, vec!["app", "api"], "requiere un worktree activo"),
        (true, vec!["app"], "Diff no disponible"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let (ws_id, _) = setup_workspace(&store, dir.path(), &repos).await;
        let setter = FakeProvider::from_jsonl_str(brief_jsonl(
            &repos,
            json!([{"id": "AC-1", "statement": "Review changes", "verification": "unit"}]),
            None,
        ))
        .with_id("setter_p");
        let developer = FakeProvider::from_jsonl_str(summary_turn()).with_id("dev_p");
        let reviewer =
            SpyProvider::new(FakeProvider::from_jsonl_str(clean_review()).with_id("rev_p"));
        let mut config = EngineConfig::new(
            store.clone(),
            ProviderRegistry::new(vec![
                Arc::new(setter),
                Arc::new(developer),
                Arc::new(reviewer.clone()),
            ]),
            test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
        );
        config.setter_provider = Some("setter_p".to_owned());
        config.kern_runner = Arc::new(InvalidateReviewWorktree {
            store: store.clone(),
            active,
        });
        let engine = EngineHandle::new(config);
        let workflow =
            REVISION_WORKFLOW.replace("repos: [app]", &format!("repos: [{}]", repos.join(", ")));
        let feature = start_with_workflow(
            &engine,
            &store,
            &ws_id,
            "Unavailable review diff",
            &workflow,
        )
        .await;
        wait_until(Duration::from_secs(10), || async {
            store
                .list_feature_steps(&feature)
                .await
                .unwrap()
                .iter()
                .any(|step| {
                    step.step_id == "reviewer"
                        && step.status == store::StepStatus::Failed
                        && step
                            .findings_json
                            .as_deref()
                            .is_some_and(|findings| findings.contains(message))
                })
        })
        .await;
        assert!(reviewer.sessions_for_role("reviewer").is_empty());
        assert!(reviewer.prompts_for_role("reviewer").is_empty());
    }
}

#[tokio::test]
async fn reopening_a_merged_pr_starts_from_current_base_and_preserves_the_old_notice() {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let scenario = RevisionScenario::start(
        dir.path(),
        store.clone(),
        &ws_id,
        vec![summary_turn(), summary_turn()],
        vec![],
        vec![clean_review(), clean_review()],
        vec![checks_ok(), checks_ok()],
    )
    .await;
    scenario
        .engine
        .complete_as_is(&scenario.feature_id, 1, "Keep this notice")
        .await
        .unwrap();
    scenario.wait_status(FeatureStatus::Completed).await;
    let old = scenario.worktree().await;
    let repo = Path::new(&repos[0].path);
    git_ok(repo, &["merge", "--ff-only", &old.branch]);
    std::fs::write(repo.join("new-base.txt"), "commit after the merge\n").unwrap();
    git_ok(repo, &["add", "--", "new-base.txt"]);
    git_ok(repo, &["commit", "-m", "advance the base"]);
    git_ok(repo, &["push", "origin", "main"]);
    let current_base = git_ok(repo, &["rev-parse", "HEAD"]);

    let state_file = std::fs::read_dir(&gh)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    state["prs"][0]["state"] = json!("merged");
    std::fs::write(state_file, state.to_string()).unwrap();
    git_ok(repo, &["worktree", "remove", &old.path]);
    git_ok(repo, &["branch", "-d", &old.branch]);
    git_ok(repo, &["push", "origin", "--delete", &old.branch]);

    scenario
        .engine
        .reopen_feature(&scenario.feature_id, 1, "Follow up on the merge")
        .await
        .unwrap();
    scenario.approve_delivery(None).await;
    scenario.wait_manual(2).await;
    let new = scenario.worktree().await;
    assert_ne!(new.branch, old.branch);
    assert_ne!(new.path, old.path);
    assert_eq!(new.base_sha, current_base);
    assert_eq!(
        git_ok(Path::new(&new.path), &["show", "HEAD:new-base.txt"]),
        "commit after the merge"
    );
    let review = scenario.reviewer.prompts_for_role("reviewer");
    assert!(review[1].contains("dev_2.txt"));
    assert!(!review[1].contains("dev_1.txt"));
    assert!(
        scenario
            .dev
            .sessions_for_role("developer")
            .iter()
            .all(|session| !session.resumed)
    );

    let previous = store
        .list_revision_prs(&scenario.feature_id, 1)
        .await
        .unwrap();
    let current = store
        .list_revision_prs(&scenario.feature_id, 2)
        .await
        .unwrap();
    assert_eq!(previous, vec![(repos[0].id.clone(), 1)]);
    assert_eq!(current, vec![(repos[0].id.clone(), 2)]);
    scenario
        .engine
        .confirm_manual(&scenario.feature_id, 2)
        .await
        .unwrap();
    scenario.wait_status(FeatureStatus::Completed).await;
    let prs = read_all_fake_gh_prs(&gh);
    assert_eq!(prs.len(), 2);
    assert!(
        prs[0]["body"]
            .as_str()
            .unwrap()
            .contains(DO_NOT_MERGE_START)
    );
    assert!(
        !prs[1]["body"]
            .as_str()
            .unwrap()
            .contains(DO_NOT_MERGE_START)
    );
}

/// Integrates the feature branch of `repo` and marks its pull requests merged.
fn merge_delivery(repo: &Path, branch: &str, gh: &Path) {
    git_ok(repo, &["merge", "--ff-only", branch]);
    git_ok(repo, &["push", "origin", "main"]);
    let prefix = format!("{}-", repo.file_name().unwrap().to_str().unwrap());
    for entry in std::fs::read_dir(gh).unwrap() {
        let path = entry.unwrap().path();
        if !path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(&prefix)
        {
            continue;
        }
        let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for pr in state["prs"].as_array_mut().unwrap() {
            pr["state"] = json!("merged");
        }
        std::fs::write(path, state.to_string()).unwrap();
    }
}

#[tokio::test]
async fn reopening_merged_repositories_delivers_only_the_ones_that_changed() {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app", "api"]).await;
    let app = repos.iter().find(|repo| repo.name == "app").unwrap();
    let api = repos.iter().find(|repo| repo.name == "api").unwrap();
    let criteria = json!([{"id": "AC-1", "statement": "Works", "verification": "integration"}]);
    let setter = FakeProvider::from_jsonl_str(brief_jsonl(&["app", "api"], criteria, None))
        .with_id("setter_p");
    let changing = Arc::new(Mutex::new(vec!["app", "api"]));
    let changing_in_turn = Arc::clone(&changing);
    // One turn per repository in each of the three deliveries.
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns(std::iter::repeat_n(summary_turn(), 6)).with_id("dev_p"),
    )
    .with_on_turn(move |_, path, count, _| {
        let repo = path.file_name().unwrap().to_str().unwrap();
        if changing_in_turn.lock().unwrap().contains(&repo) {
            std::fs::write(path.join(format!("change_{count}.txt")), "x\n").unwrap();
        }
    });
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns(std::iter::repeat_n(clean_review(), 6)).with_id("rev_p"),
    );
    let rescue = FakeProvider::from_jsonl_str(summary_turn()).with_id("rescue_p");
    let mut config = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(dev),
            Arc::new(rescue),
            Arc::new(reviewer),
        ]),
        test_git_config(&dir.path().join("wt"), &gh),
    );
    config.setter_provider = Some("setter_p".to_owned());
    config.kern_runner = Arc::new(EvidenceKernRunner::sequence(&store, vec![checks_ok()]));
    let engine = EngineHandle::new(config);
    let workflow = REVISION_WORKFLOW.replace("repos: [app]", "repos: [app, api]");
    let feature_id = start_with_workflow(&engine, &store, &ws_id, "Two repos", &workflow).await;
    let completed = || async {
        wait_until(Duration::from_secs(10), || async {
            engine.get_feature(&feature_id).await.unwrap().status == FeatureStatus::Completed
        })
        .await;
    };
    let branch_of = |repo_id: String| {
        let (store, feature_id) = (store.clone(), feature_id.clone());
        async move {
            store
                .list_feature_worktrees(&feature_id)
                .await
                .unwrap()
                .into_iter()
                .find(|wt| wt.repo_id == repo_id)
                .unwrap()
        }
    };
    approve_delivery(&engine, &store, &feature_id, None).await;
    completed().await;
    for repo in [app, api] {
        let branch = branch_of(repo.id.clone()).await.branch;
        merge_delivery(Path::new(&repo.path), &branch, &gh);
    }

    *changing.lock().unwrap() = vec!["app"];
    engine
        .reopen_feature(&feature_id, 1, "Fix only the app")
        .await
        .unwrap();
    approve_delivery(&engine, &store, &feature_id, None).await;
    completed().await;
    assert_eq!(
        store.list_revision_prs(&feature_id, 2).await.unwrap(),
        vec![(app.id.clone(), 2)]
    );
    assert_eq!(read_all_fake_gh_prs(&gh).len(), 3);

    // The API had no delivery in revision 2: it must still leave its merged branch.
    let app_branch = branch_of(app.id.clone()).await.branch;
    merge_delivery(Path::new(&app.path), &app_branch, &gh);
    let api_repo = Path::new(&api.path);
    std::fs::write(api_repo.join("new-base.txt"), "later\n").unwrap();
    git_ok(api_repo, &["add", "--", "new-base.txt"]);
    git_ok(api_repo, &["commit", "-m", "advance the base"]);
    git_ok(api_repo, &["push", "origin", "main"]);
    let api_base = git_ok(api_repo, &["rev-parse", "HEAD"]);

    *changing.lock().unwrap() = vec!["api"];
    engine
        .reopen_feature(&feature_id, 2, "Now fix only the API")
        .await
        .unwrap();
    approve_delivery(&engine, &store, &feature_id, None).await;
    completed().await;
    assert_eq!(branch_of(api.id.clone()).await.base_sha, api_base);
    assert_eq!(
        store.list_revision_prs(&feature_id, 3).await.unwrap(),
        vec![(api.id.clone(), 2)]
    );
    assert_eq!(read_all_fake_gh_prs(&gh).len(), 4);
}

#[tokio::test]
async fn successful_confirmation_retry_wakes_a_replacement_after_recovery_github_failure() {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app"]).await;
    let RevisionScenario {
        engine, feature_id, ..
    } = RevisionScenario::start(
        dir.path(),
        store.clone(),
        &ws_id,
        vec![summary_turn()],
        vec![],
        vec![clean_review()],
        vec![checks_ok()],
    )
    .await;
    drop(engine);
    let bare_config = || {
        EngineConfig::new(
            store.clone(),
            ProviderRegistry::new(vec![]),
            test_git_config(&dir.path().join("wt"), &gh),
        )
    };
    let mut config = bare_config();
    config.crash_hook = Some(Arc::new(|point| {
        matches!(point, CrashPoint::AfterManualConfirmationIntent)
    }));
    let interrupted = EngineHandle::new(config);
    interrupted.confirm_manual(&feature_id, 1).await.unwrap();
    drop(interrupted);

    let next_view = gh.join("fail-next-view");
    std::fs::write(&next_view, "").unwrap();
    let restarted = EngineHandle::new(bare_config());
    restarted.resume_all_on_startup().await.unwrap();
    wait_until(Duration::from_secs(10), || async { !next_view.exists() }).await;
    assert_eq!(
        store
            .list_pending_pr_reconciliations(&feature_id)
            .await
            .unwrap()
            .len(),
        1
    );
    restarted.confirm_manual(&feature_id, 1).await.unwrap();
    wait_until(Duration::from_secs(10), || async {
        restarted.get_feature(&feature_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;
    assert!(
        store
            .list_pending_pr_reconciliations(&feature_id)
            .await
            .unwrap()
            .is_empty()
    );
    let task = store
        .find_task_by_logical_key(&feature_id, "manual:1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task.status, kern_core::HumanTaskStatus::Resolved);
}

struct RepositoryEvidenceRunner;

impl KernStepRunner for RepositoryEvidenceRunner {
    fn run(&self, ctx: KernStepContext, _kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        Box::pin(async move {
            let repos: Vec<_> = ctx
                .repos
                .iter()
                .map(|repo| {
                    json!({
                        "repoId": repo.repo_id,
                        "result": format!("{}-{}-evidence", repo.repo_name, ctx.step_id),
                    })
                })
                .collect();
            StepResult::Passed {
                output: Some(json!({"repos": repos})),
            }
        })
    }
}

#[tokio::test]
async fn reviewer_uses_only_repo_evidence_all_suites_and_the_approved_plan() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, _) = setup_workspace(&store, dir.path(), &["app", "api"]).await;
    let setter = FakeProvider::from_jsonl_str(brief_jsonl(
        &["app", "api"],
        json!([{"id": "AC-1", "statement": "Manual review", "verification": "manual"}]),
        None,
    ))
    .with_id("setter_p");
    // One turn per repository in each of the two revisions.
    let dev = SpyProvider::new(
        FakeProvider::from_jsonl_turns(std::iter::repeat_n(summary_turn(), 4)).with_id("dev_p"),
    )
    .with_on_turn(|_, path, count, _| {
        let repo = path.file_name().unwrap().to_str().unwrap();
        std::fs::write(
            path.join(format!("identity-{repo}-{count}.txt")),
            "changed\n",
        )
        .unwrap();
    });
    let plan = |marker: &str| {
        let repos: Vec<Value> = ["app", "api"]
            .iter()
            .map(|repo| json!({"repo": repo, "steps": [marker]}))
            .collect();
        json_turn_jsonl(json!({ "repos": repos }), None)
    };
    let approved_plan = plan("APPROVED_PLAN_MARKER");
    let later_plan = plan("UNAPPROVED_PLAN_MARKER");
    let architect = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            approved_plan.clone(),
            approved_plan,
            later_plan.clone(),
            later_plan,
        ])
        .with_id("architect_p"),
    );
    let qa_report = json_turn_jsonl(json!({"qaReport": "FIRST_RUN_QA_MARKER"}), None);
    let qa = SpyProvider::new(
        FakeProvider::from_jsonl_turns([
            qa_report.clone(),
            qa_report,
            summary_turn(),
            summary_turn(),
        ])
        .with_id("qa_p"),
    );
    let reviewer = SpyProvider::new(
        FakeProvider::from_jsonl_turns(std::iter::repeat_n(clean_review(), 4)).with_id("rev_p"),
    );
    let mut config = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![
            Arc::new(setter),
            Arc::new(dev),
            Arc::new(architect),
            Arc::new(qa),
            Arc::new(reviewer.clone()),
        ]),
        test_git_config(&dir.path().join("wt"), &dir.path().join("gh")),
    );
    config.kern_runner = Arc::new(RepositoryEvidenceRunner);
    config.qa_runner = Arc::new(PassingQa);
    config.data_dir = dir.path().join("kern-data");
    config.browser_install_command = "true".to_owned();
    config.setter_provider = Some("setter_p".to_owned());
    let engine = EngineHandle::new(config);
    let workflow = REVISION_WORKFLOW
        .replace("repos: [app]", "repos: [app, api]")
        .replace(
            "steps:\n",
            r#"  - id: architect
    name: Architect
    provider: architect_p
    permissions: read
    responsibility: Provide a plan
    deliverable: plan
  - id: qa
    name: QA
    provider: qa_p
    permissions: write
    responsibility: Run QA
    deliverable: tests
steps:
"#,
        )
        .replace(
            "  - id: developer\n    agent: developer",
            r#"  - id: original_plan
    agent: architect
  - id: plan_approval
    approval: plan
  - id: unapproved_followup
    agent: architect
  - id: developer
    agent: developer
  - id: qa
    agent: qa"#,
        )
        .replace(
            "  - id: reviewer\n    agent: reviewer",
            r#"  - id: unit_suite
    kern: functional_tests
  - id: browser_suite
    kern: browser_tests
  - id: reviewer
    agent: reviewer"#,
        );
    let feature_id =
        start_with_workflow(&engine, &store, &ws_id, "Scoped evidence", &workflow).await;
    wait_until(Duration::from_secs(10), || async {
        store
            .find_pending_task(&feature_id, "plan_approval")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let plan_approval = store
        .find_pending_task(&feature_id, "plan_approval")
        .await
        .unwrap()
        .unwrap();
    store
        .respond_human_task(
            &plan_approval.id,
            HumanTaskResponse {
                selected_option: Some("approve".to_owned()),
                text: None,
                data: None,
            },
            None,
        )
        .await
        .unwrap();
    engine.notify_task_resolved(&feature_id, &plan_approval.id);
    for revision in 1..=2 {
        approve_delivery(&engine, &store, &feature_id, None).await;
        wait_until(Duration::from_secs(10), || async {
            store
                .find_task_by_logical_key(&feature_id, &format!("manual:{revision}"))
                .await
                .unwrap()
                .is_some()
        })
        .await;
        if revision == 1 {
            engine
                .request_change(&feature_id, 1, "Run another review", None)
                .await
                .unwrap();
        }
    }
    let prompts = reviewer.prompts_for_role("reviewer");
    assert_eq!(prompts.len(), 4);
    for (index, prompt) in prompts.iter().enumerate() {
        let (repo, other) = if prompt.contains("identity-app-") {
            ("app", "api")
        } else {
            ("api", "app")
        };
        assert!(prompt.contains(&format!("identity-{repo}-")));
        for suite in ["checks", "unit_suite", "browser_suite"] {
            assert!(
                prompt.contains(&format!("{repo}-{suite}-evidence")),
                "{prompt}"
            );
            assert!(
                !prompt.contains(&format!("{other}-{suite}-evidence")),
                "{prompt}"
            );
        }
        assert_eq!(prompt.contains("FIRST_RUN_QA_MARKER"), index < 2);
        assert!(prompt.contains("APPROVED_PLAN_MARKER"));
        assert!(prompt.contains(&plan_approval.id));
        assert!(!prompt.contains("UNAPPROVED_PLAN_MARKER"));
    }
}
