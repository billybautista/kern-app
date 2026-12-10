#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, BoxFuture, FakeProvider,
    PermissionMode, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::{CrashPoint, EngineConfig, EngineEvents, EngineHandle, FeatureNotification};
use git::GitConfig;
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
                json!({
                    "summary": "initial impl",
                    "evidence": {
                        "plan": {"changeKind": "bugfix", "steps": ["S1"]},
                        "checks": {"lint": "ok", "run": 1},
                        "tests": {"unit": "pass", "run": 1},
                        "qaReport": "QA smoke passed on cycle 1",
                        "criteria": [{"criterionId": "AC-1", "status": "passed", "evidence": "cargo test ok"}]
                    }
                }),
                Some((Some(200), Some(80), Some(0.20))),
            ),
            json_turn_jsonl(
                json!({
                    "findingResponses": [{
                        "findingId": finding_id,
                        "status": "fixed",
                        "description": "Restored strict assertion"
                    }],
                    "evidence": {
                        "plan": {"changeKind": "bugfix", "steps": ["S1"]},
                        "checks": {"lint": "ok", "run": 2},
                        "tests": {"unit": "pass", "run": 2},
                        "criteria": [{"criterionId": "AC-1", "status": "passed", "evidence": "cargo test ok run 2"}]
                    }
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
    let engine = EngineHandle::new(cfg);

    let feat_id = start_with_workflow(&engine, &store, &ws_id, "Review AC1", wf).await;
    wait_until(Duration::from_secs(10), || async {
        engine.get_feature(&feat_id).await.unwrap().status == FeatureStatus::Completed
    })
    .await;

    // AC-1: the Reviewer opened 2 FRESH read-only sessions.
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

    // AC-7: Context & real diff (includes untracked src/lib.rs, excludes .env, the Developer's evidence).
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
    assert_eq!(dev_rows[0].review_first_attempt, Some(0));
    assert_eq!(dev_rows[1].review_first_attempt, Some(1));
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
    assert!(report.criteria.iter().any(|c| c.criterion_id == "AC-1"));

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
async fn ac9_crash_recovery_reuses_finished_attempt() {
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
    reviewer: SpyProvider,
}

impl RevisionScenario {
    /// Runs the feature until its first delivery is completed.
    async fn start(
        dir: &Path,
        store: Store,
        ws_id: &str,
        dev_turns: Vec<String>,
        rescue_turns: Vec<String>,
        review_turns: Vec<String>,
    ) -> Self {
        let criteria = json!([
            {"id": "AC-1", "statement": "Covered by tests", "verification": "unit"}
        ]);
        let scenario = Self::deliver(
            dir,
            store,
            ws_id,
            criteria,
            dev_turns,
            rescue_turns,
            review_turns,
        )
        .await;
        scenario.wait_status(FeatureStatus::Completed).await;
        scenario
    }

    /// Runs the feature and approves its first delivery.
    async fn deliver(
        dir: &Path,
        store: Store,
        ws_id: &str,
        criteria: Value,
        dev_turns: Vec<String>,
        rescue_turns: Vec<String>,
        review_turns: Vec<String>,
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
                Arc::new(rescue),
                Arc::new(reviewer.clone()),
            ]),
            test_git_config(&dir.join("wt"), &dir.join("gh")),
        );
        cfg.setter_provider = Some("setter_p".to_owned());
        let engine = EngineHandle::new(cfg);
        let feature_id =
            start_with_workflow(&engine, &store, ws_id, "Revision", REVISION_WORKFLOW).await;
        let scenario = Self {
            store,
            engine,
            feature_id,
            dev,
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

    async fn wait_status(&self, status: FeatureStatus) {
        wait_until(Duration::from_secs(10), || async {
            let feature = self.engine.get_feature(&self.feature_id).await.unwrap();
            feature.status == status
        })
        .await;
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
async fn repair_reads_fenced_json_and_corrects_bad_answers() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let (ws_id, repos) = setup_workspace(&store, dir.path(), &["app"]).await;
    let id = engine::review_model::finding_identity(&repos[0].id, "src/a.rs", "bug", "Bad guard");
    let high = json!({"findings": [{
        "severity": "HIGH", "file": "src/a.rs", "line": 2, "category": "bug",
        "title": "Bad guard", "detail": "Wrong branch", "recommendation": "Flip it"
    }]});
    let run = RevisionScenario::start(
        dir.path(),
        store,
        &ws_id,
        vec![
            summary_turn(),
            // First repair: prose only, then a fenced correction.
            raw_text_turn_jsonl("Listo, lo corregí."),
            fenced_turn(&fixed_response(&id, "flipped the branch")),
        ],
        vec![],
        vec![fenced_turn(&high), fenced_turn(&decision(&id, "closed"))],
    )
    .await;

    let prompts = run.dev.prompts_for_role("developer");
    assert_eq!(prompts.len(), 3);
    assert!(prompts[1].contains(&id));
    assert!(prompts[2].contains("could not be read"), "{}", prompts[2]);

    // Only the turns that must return JSON ask the provider for it.
    let dev_schemas: Vec<bool> = run
        .dev
        .sessions_for_role("developer")
        .iter()
        .map(|session| session.output_schema.is_some())
        .collect();
    assert_eq!(dev_schemas, [false, true]);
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
    assert_eq!(descriptions, ["flipped the branch"]);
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

#[tokio::test]
async fn reopening_a_merged_pr_starts_from_current_base() {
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
    )
    .await;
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
    scenario.wait_status(FeatureStatus::Completed).await;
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
    assert_eq!(read_all_fake_gh_prs(&gh).len(), 2);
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
