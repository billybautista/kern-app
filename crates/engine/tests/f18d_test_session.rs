//! F-18d: one running instance of the services per task, always on the current
//! code, and a full green run before the delivery.
//!
//! The services are real processes that listen on real ports. Agents are fake.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, BoxFuture, FakeProvider,
    ProcessLedger, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use engine::work_queue::WorkLimits;
use engine::{
    EngineConfig, EngineHandle, KernStepContext, KernStepKind, KernStepRepo, KernStepRunner,
    PlaywrightQaRunner, ProductionKernStepRunner, StepResult,
};
use git::GitConfig;
use kern_core::{EnvPolicy, HumanTaskResponse, Redactor};
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams, FeatureStatus};
use serde_json::{Value, json};
use store::{
    InboxFilter, NewRepository, NewWorkspace, RepoCommands, RepoStack, ServicePermissionRecord,
    Store,
};

const LIMIT: Duration = Duration::from_secs(60);

/// Answers with the code it read when it started, so a test can tell which
/// version is running.
const SERVER_PY: &str = r#"import sys
from http.server import BaseHTTPRequestHandler
from socketserver import ThreadingTCPServer

code = open("code.txt", encoding="utf-8").read().strip().encode()

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", str(len(code)))
        self.end_headers()
        self.wfile.write(code)

    def log_message(self, fmt, *args):
        return

# Not an HTTPServer: before listening it looks up the name of the machine, and
# without a quick DNS answer the service misses its deadline.
class Server(ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

Server(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
"#;

fn git_ok(cwd: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path, name: &str) -> PathBuf {
    let bare = dir.join(format!("{name}.git"));
    let repo = dir.join(name);
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Engine Test"]);
    git_ok(&repo, &["config", "user.email", "engine@kern.local"]);
    std::fs::write(repo.join("code.txt"), "base\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    repo
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(200),
    )
    .is_ok()
}

async fn until<F, Fut>(what: &str, mut ready: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + LIMIT;
    while !ready().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Where the commands of the repositories write what they did, outside the code.
#[derive(Clone)]
struct Journal(PathBuf);

impl Journal {
    fn new(root: &Path) -> Self {
        let dir = root.join("journal");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), SERVER_PY).unwrap();
        Self(dir)
    }

    fn lines(&self, file: &str) -> Vec<String> {
        std::fs::read_to_string(self.0.join(file))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn append(&self, file: &str, line: &str) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.0.join(file))
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn log(&self, file: &str, text: &str) -> String {
        format!("echo \"{text}\" >> '{}'", self.0.join(file).display())
    }

    /// Records the code it starts from and serves it.
    fn start(&self, name: &str, port: u16) -> String {
        format!(
            "{}; exec python3 '{}' {port}",
            self.log("starts", &format!("{name} $(cat code.txt)")),
            self.0.join("server.py").display()
        )
    }

    /// Passes when the running app serves the code of the worktree and it is not `bad`.
    fn e2e(&self, name: &str, port: u16) -> String {
        format!(
            "{}; test \"$(curl -fsS http://127.0.0.1:{port}/)\" = \"$(cat code.txt)\" && ! grep -q bad code.txt",
            self.log("runs", &format!("e2e {name}"))
        )
    }

    fn repo(&self, name: &str, port: u16) -> RepoCommands {
        RepoCommands {
            test: Some(self.log("runs", &format!("test {name}"))),
            start: Some(self.start(name, port)),
            e2e: Some(self.e2e(name, port)),
            ..RepoCommands::default()
        }
    }
}

fn done(text: &str, structured: Option<Value>) -> String {
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: text.to_owned(),
        structured_output: structured,
    })
    .unwrap()
}

fn brief_turn(repos: &[&str]) -> String {
    let brief = json!({
        "affectedRepos": repos.iter().map(|name| json!({
            "repo": name, "reason": "cambia", "changes": ["Add the feature"]
        })).collect::<Vec<_>>(),
        "summary": "Implements the requested change.",
        "useCases": [
            {"title": "Primary", "description": "Works end to end", "edgeCase": false},
            {"title": "Empty", "description": "Rejects an empty request", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Ok", "verification": "manual"}
        ],
        "questions": []
    });
    done(&brief.to_string(), Some(brief))
}

type OnTurn = Arc<dyn Fn(&str, &Path, &[PathBuf], usize) + Send + Sync>;
type Sessions = std::collections::HashMap<String, (String, PathBuf, Vec<PathBuf>)>;

/// A fake agent whose `on_turn` does its work in the worktree.
#[derive(Clone)]
struct Worker {
    inner: FakeProvider,
    sessions: Arc<Mutex<Sessions>>,
    turns: Arc<AtomicUsize>,
    on_turn: OnTurn,
}

impl Worker {
    fn new(
        id: &str,
        turns: Vec<String>,
        on_turn: impl Fn(&str, &Path, &[PathBuf], usize) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: FakeProvider::from_jsonl_turns(turns).with_id(id),
            sessions: Arc::default(),
            turns: Arc::default(),
            on_turn: Arc::new(on_turn),
        }
    }

    fn remember<'a>(
        &self,
        request: &SessionRequest,
        opened: BoxFuture<'a, Result<SessionHandle, AgentError>>,
    ) -> BoxFuture<'a, Result<SessionHandle, AgentError>> {
        let saved = (
            request.role.clone(),
            request.working_dir.clone(),
            request.writable_roots.clone(),
        );
        let sessions = Arc::clone(&self.sessions);
        Box::pin(async move {
            let handle = opened.await?;
            sessions.lock().unwrap().insert(handle.id.clone(), saved);
            Ok(handle)
        })
    }
}

impl AgentProvider for Worker {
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
        let opened = self.inner.open_session(request.clone());
        self.remember(&request, opened)
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let opened = self.inner.resume_session(session_id, request.clone());
        self.remember(&request, opened)
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let (role, dir, roots) = self.sessions.lock().unwrap()[&session.id].clone();
        let turn = self.turns.fetch_add(1, Ordering::SeqCst) + 1;
        (self.on_turn)(&role, &dir, &roots, turn);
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

struct Env {
    dir: tempfile::TempDir,
    store: Store,
    journal: Journal,
    workspace_id: String,
    repos: Vec<(String, String)>,
}

impl Env {
    async fn new(build: impl FnOnce(&Journal) -> Vec<(&'static str, RepoCommands, u16)>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::new(dir.path());
        let repositories = build(&journal)
            .into_iter()
            .map(|(name, commands, port)| NewRepository {
                name: name.to_owned(),
                path: init_repo(dir.path(), name).to_string_lossy().into_owned(),
                stack: RepoStack::Node,
                package_manager: None,
                commands,
                port: Some(port),
                env_files: Vec::new(),
            })
            .collect();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let workspace = store
            .create_workspace(NewWorkspace {
                name: "F18d".to_owned(),
                root_path: None,
                repositories,
            })
            .await
            .unwrap();
        Self {
            journal,
            workspace_id: workspace.workspace.id,
            repos: workspace
                .repositories
                .into_iter()
                .map(|repo| (repo.name, repo.id))
                .collect(),
            store,
            dir,
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn names(&self) -> Vec<&str> {
        self.repos.iter().map(|(name, _)| name.as_str()).collect()
    }

    fn engine(
        &self,
        providers: Vec<Arc<dyn AgentProvider>>,
        configure: impl FnOnce(&mut EngineConfig),
    ) -> EngineHandle {
        let gh = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../git/tests/fixtures/fake-gh.sh");
        let git_config = GitConfig::new(self.dir.path().join("worktrees"))
            .with_gh_bin(gh)
            .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
            .with_extra_env(
                "FAKE_GH_STATE_DIR",
                self.dir
                    .path()
                    .join("gh-state")
                    .to_string_lossy()
                    .into_owned(),
            );
        let mut config = EngineConfig::new(
            self.store.clone(),
            ProviderRegistry::new(providers),
            git_config,
        );
        config.kern_runner =
            ProductionKernStepRunner::new(self.store.clone(), self.data_dir(), Redactor::new());
        config.qa_runner = PlaywrightQaRunner::new(self.store.clone(), Redactor::new());
        config.setter_provider = Some("setter_p".to_owned());
        config.data_dir = self.data_dir();
        config.browser_install_command = "true".to_owned();
        config.work_limits = WorkLimits::new(2, 1);
        configure(&mut config);
        EngineHandle::new(config)
    }

    /// Creates a feature and starts its workflow, with the services already allowed.
    async fn start(&self, engine: &EngineHandle, yaml: &str) -> String {
        let id = engine
            .create_feature(FeatureCreateParams {
                workspace_id: self.workspace_id.clone(),
                title: "F18d".to_owned(),
                description: "Feature de prueba.".to_owned(),
                attachments: None,
            })
            .await
            .unwrap()
            .id;
        until("brief", || async {
            self.store
                .find_pending_task(&id, "brief")
                .await
                .unwrap()
                .is_some()
        })
        .await;
        engine.brief_approve(&id, 1).await.unwrap();
        engine
            .apply_workflow(FeatureApplyWorkflowParams {
                feature_id: id.clone(),
                yaml: Some(yaml.to_owned()),
                template_id: None,
                draft_revision: None,
            })
            .await
            .unwrap();
        self.store
            .save_service_permission(&ServicePermissionRecord {
                feature_id: id.clone(),
                status: "approved".to_owned(),
                host: None,
                decided_at: String::new(),
            })
            .await
            .unwrap();
        engine.start_feature(&id).await.unwrap();
        id
    }

    async fn until_status(&self, engine: &EngineHandle, id: &str, wanted: FeatureStatus) {
        let deadline = tokio::time::Instant::now() + LIMIT;
        loop {
            let feature = engine.get_feature(id).await.unwrap();
            if feature.status == wanted {
                return;
            }
            let stuck =
                feature.status == FeatureStatus::Blocked || tokio::time::Instant::now() >= deadline;
            if stuck {
                let inbox = self
                    .store
                    .list_inbox(InboxFilter {
                        workspace_id: None,
                        feature_id: Some(id.to_owned()),
                    })
                    .await
                    .unwrap();
                panic!(
                    "wanted {wanted:?}, found {:?}: {:?} {:?}; runs {:?}",
                    feature.status,
                    feature.steps,
                    inbox
                        .iter()
                        .map(|task| &task.instructions_md)
                        .collect::<Vec<_>>(),
                    self.journal.lines("runs"),
                );
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn approve_delivery(&self, engine: &EngineHandle, id: &str) {
        until("delivery approval", || async {
            self.store
                .find_pending_task(id, "delivery")
                .await
                .unwrap()
                .is_some()
        })
        .await;
        let task = self
            .store
            .find_pending_task(id, "delivery")
            .await
            .unwrap()
            .unwrap();
        self.store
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
        engine.notify_task_resolved(id, &task.id);
    }

    async fn worktree(&self, id: &str, repo: &str) -> PathBuf {
        let repo_id = &self.repos.iter().find(|(name, _)| name == repo).unwrap().1;
        self.store
            .list_feature_worktrees(id)
            .await
            .unwrap()
            .into_iter()
            .find(|worktree| worktree.repo_id == *repo_id)
            .map(|worktree| PathBuf::from(worktree.path))
            .unwrap()
    }
}

const AGENTS: &str = "\
name: Sesion
description: Prueba.
repos: setter
agents:
  - {id: setter, name: Setter, provider: setter_p, permissions: read, responsibility: Brief., deliverable: brief}
  - {id: dev, name: Dev, provider: dev_p, permissions: write, responsibility: Code., deliverable: code}
";
const QA: &str = "  - {id: qa, name: QA, provider: qa_p, permissions: write, responsibility: Tests., deliverable: tests}\n";
const REVIEWER: &str = "  - {id: reviewer, name: Reviewer, provider: rev_p, permissions: read, responsibility: Review., deliverable: review}\n";
const STEPS: &str = "\
steps:
  - {id: setter, agent: setter}
  - {id: brief_approval, approval: brief}
  - {id: dev, agent: dev}
";
const CHECKS: &str =
    "  - id: checks\n    kern: checks\n    on_failure:\n      go_to: dev\n      max_cycles: 3\n";
const FUNCTIONAL: &str = "  - id: functional\n    kern: functional_tests\n    on_failure:\n      go_to: dev\n      max_cycles: 3\n";

fn setter(env: &Env, features: usize) -> Arc<dyn AgentProvider> {
    Arc::new(
        FakeProvider::from_jsonl_turns(vec![brief_turn(&env.names()); features])
            .with_id("setter_p"),
    )
}

/// A Developer that writes `code[turn]` in the repository of each turn.
fn developer(code: &'static [&'static str]) -> Arc<dyn AgentProvider> {
    Arc::new(Worker::new(
        "dev_p",
        vec![done("listo", None); code.len()],
        |_, dir, _, turn| {
            std::fs::write(dir.join("code.txt"), format!("{}\n", code[turn - 1])).unwrap();
        },
    ))
}

/// Seatbelt does not nest: QA cannot run inside an agent's sandbox.
fn seatbelt_available() -> bool {
    Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .status()
        .is_ok_and(|status| status.success())
}

#[tokio::test]
async fn ac_1_two_repos_start_each_service_once_for_functional_qa_and_browser() {
    if !seatbelt_available() {
        eprintln!("Seatbelt is unavailable inside this test runner");
        return;
    }
    let (web, api) = (free_port(), free_port());
    let env = Env::new(|journal| {
        vec![
            ("web", journal.repo("web", web), web),
            ("api", journal.repo("api", api), api),
        ]
    })
    .await;
    // The suite itself asks both apps for their page: they have to be up together.
    let playwright = env.data_dir().join("browsers/node_modules/.bin/playwright");
    std::fs::create_dir_all(playwright.parent().unwrap()).unwrap();
    std::fs::write(
        &playwright,
        format!(
            "#!/bin/sh\ncurl -fsS http://127.0.0.1:{web}/ >/dev/null && curl -fsS http://127.0.0.1:{api}/ >/dev/null || exit 1\n{} 2>/dev/null\nprintf '%s\\n' '{}'\n",
            env.journal.log("browser", "suite"),
            json!({"suites": [{"title": "a.spec.ts", "specs": [{
                "title": "ok @AC-1", "tags": ["AC-1"],
                "tests": [{"results": [{"status": "passed", "duration": 1}]}]
            }]}]})
        ),
    )
    .unwrap();
    std::fs::set_permissions(&playwright, std::fs::Permissions::from_mode(0o755)).unwrap();
    let qa = Worker::new("qa_p", vec![done("qa", None); 2], |_, _, roots, _| {
        let tests = roots
            .iter()
            .find(|root| root.components().any(|part| part.as_os_str() == "qa"))
            .unwrap();
        std::fs::create_dir_all(tests).unwrap();
        std::fs::write(tests.join("a.spec.ts"), "test('@AC-1', () => {})\n").unwrap();
    });
    // One heavy slot: the checks share the one the services hold.
    let engine = env.engine(
        vec![setter(&env, 1), developer(&["v1", "v1"]), Arc::new(qa)],
        |_| {},
    );
    let yaml = format!(
        "{AGENTS}{QA}{STEPS}{FUNCTIONAL}  - {{id: qa, agent: qa}}\n{CHECKS}  - {{id: browser, kern: browser_tests}}\n"
    );
    let id = env.start(&engine, &yaml).await;
    env.until_status(&engine, &id, FeatureStatus::Completed)
        .await;

    let mut starts = env.journal.lines("starts");
    starts.sort();
    assert_eq!(starts, vec!["api v1", "web v1"]);
    let mut runs = env.journal.lines("runs");
    runs.sort();
    assert_eq!(runs, vec!["e2e api", "e2e web", "test api", "test web"]);
    assert_eq!(env.journal.lines("browser").len(), 2, "one suite per repo");
    until("closed ports", || async {
        !listening(web) && !listening(api)
    })
    .await;
}

#[tokio::test]
async fn ac_2_a_code_change_restarts_the_services_before_the_next_suite() {
    let port = free_port();
    let env = Env::new(|journal| vec![("web", journal.repo("web", port), port)]).await;
    let feature = env
        .store
        .create_running_feature_at(&env.workspace_id, "t", "d", "setter", 1)
        .await
        .unwrap()
        .0;
    env.store
        .save_service_permission(&ServicePermissionRecord {
            feature_id: feature.id.clone(),
            status: "approved".to_owned(),
            host: None,
            decided_at: String::new(),
        })
        .await
        .unwrap();
    let repo = env.dir.path().join("web");
    let runner = ProductionKernStepRunner::new(env.store.clone(), env.data_dir(), Redactor::new());
    let ctx = KernStepContext {
        feature_id: feature.id,
        step_id: "functional".to_owned(),
        cycle: 1,
        repos: vec![KernStepRepo {
            repo_id: env.repos[0].1.clone(),
            repo_name: "web".to_owned(),
            worktree_path: repo.clone(),
            branch: "main".to_owned(),
            base_branch: "main".to_owned(),
        }],
        ..KernStepContext::default()
    };
    let run = async || {
        let result = runner.run(ctx.clone(), KernStepKind::FunctionalTests).await;
        assert!(matches!(result, StepResult::Passed { .. }), "{result:?}");
    };

    run().await;
    run().await;
    assert_eq!(env.journal.lines("starts"), vec!["web base"]);

    // The suite compares what the app serves with the file: an old instance fails it.
    std::fs::write(repo.join("code.txt"), "edited\n").unwrap();
    run().await;
    assert_eq!(env.journal.lines("starts"), vec!["web base", "web edited"]);

    // A commit of the same files is the same code.
    git_ok(&repo, &["commit", "-am", "edit"]);
    run().await;
    assert_eq!(env.journal.lines("starts").len(), 2);

    // A file git does not track yet is code too.
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    run().await;
    assert_eq!(env.journal.lines("starts").len(), 3);
}

/// Cuts the log like `shape`. The order of the repositories inside a step is free.
fn in_groups(lines: Vec<String>, shape: &[&[&str]]) -> Vec<Vec<String>> {
    let mut lines = lines.into_iter();
    let mut groups: Vec<Vec<String>> = shape
        .iter()
        .map(|group| {
            let mut group: Vec<String> = lines.by_ref().take(group.len()).collect();
            group.sort();
            group
        })
        .collect();
    let rest: Vec<String> = lines.collect();
    if !rest.is_empty() {
        groups.push(rest);
    }
    groups
}

#[tokio::test]
async fn ac_3_what_failed_runs_first_and_the_delivery_needs_a_full_run_on_the_final_code() {
    let (web, api) = (free_port(), free_port());
    let env = Env::new(|journal| {
        vec![
            ("web", journal.repo("web", web), web),
            ("api", journal.repo("api", api), api),
        ]
    })
    .await;
    // `api` stays broken after the first fix.
    let dev = Worker::new("dev_p", vec![done("listo", None); 8], |_, dir, _, _| {
        let path = dir.join("attempts.txt");
        let attempts = std::fs::read_to_string(&path).unwrap_or_default() + "x";
        std::fs::write(&path, &attempts).unwrap();
        let broken = dir.join("api.txt").exists() && attempts.len() < 3;
        let code = if broken { "bad\n" } else { "good\n" };
        std::fs::write(dir.join("code.txt"), code).unwrap();
    });
    let api_repo = env.dir.path().join("api");
    std::fs::write(api_repo.join("api.txt"), "").unwrap();
    git_ok(&api_repo, &["add", "."]);
    git_ok(&api_repo, &["commit", "-m", "api"]);
    git_ok(&api_repo, &["push"]);
    let engine = env.engine(vec![setter(&env, 1), Arc::new(dev)], |_| {});
    let yaml = format!(
        "{AGENTS}{STEPS}{CHECKS}{FUNCTIONAL}  - {{id: delivery, approval: delivery}}\n  - {{id: commit, kern: commit}}\n"
    );
    let id = env.start(&engine, &yaml).await;
    until("delivery approval", || async {
        env.store
            .find_pending_task(&id, "delivery")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let full: [&[&str]; 2] = [&["test api", "test web"], &["e2e api", "e2e web"]];
    let mut expected = full.to_vec();
    // First fix: only what failed runs, and it fails again. Second fix: it passes, and
    // then everything runs once more.
    expected.extend([&["e2e api"] as &[&str], &["e2e api"]]);
    expected.extend(full);
    assert_eq!(in_groups(env.journal.lines("runs"), &expected), expected);

    // The code changes after the approval was asked: the delivery waits for a new run.
    let worktree = env.worktree(&id, "web").await;
    std::fs::write(worktree.join("code.txt"), "touched by hand\n").unwrap();
    env.approve_delivery(&engine, &id).await;
    env.until_status(&engine, &id, FeatureStatus::Completed)
        .await;
    expected.extend(full);
    assert_eq!(in_groups(env.journal.lines("runs"), &expected), expected);
    assert_eq!(
        git_ok(&worktree, &["show", "HEAD:code.txt"]),
        "touched by hand"
    );
    assert!(!listening(web) && !listening(api));
}

#[tokio::test]
async fn ac_3_a_fix_after_the_approval_asks_for_the_review_and_the_delivery_again() {
    let port = free_port();
    let env = Env::new(|journal| vec![("web", journal.repo("web", port), port)]).await;
    let clean = json!({"findings": [], "previousDecisions": []});
    let reviewer = Worker::new(
        "rev_p",
        vec![done(&clean.to_string(), Some(clean)); 2],
        |_, _, _, _| {},
    );
    let engine = env.engine(
        vec![
            setter(&env, 1),
            developer(&["good", "fixed"]),
            Arc::new(reviewer.clone()),
        ],
        |_| {},
    );
    let id = env
        .start(
            &engine,
            &format!(
                "{AGENTS}{REVIEWER}{STEPS}{CHECKS}{FUNCTIONAL}  - {{id: review, agent: reviewer}}\n  - {{id: delivery, approval: delivery}}\n  - {{id: commit, kern: commit}}\n"
            ),
        )
        .await;
    until("delivery approval", || async {
        env.store
            .find_pending_task(&id, "delivery")
            .await
            .unwrap()
            .is_some()
    })
    .await;
    let worktree = env.worktree(&id, "web").await;
    std::fs::write(worktree.join("code.txt"), "bad\n").unwrap();
    env.approve_delivery(&engine, &id).await;
    // The new run fails, the Developer fixes the code, and the user decides on it.
    env.approve_delivery(&engine, &id).await;
    env.until_status(&engine, &id, FeatureStatus::Completed)
        .await;
    assert_eq!(git_ok(&worktree, &["show", "HEAD:code.txt"]), "fixed");
    assert_eq!(reviewer.turns.load(Ordering::SeqCst), 2);
    let full = ["test web", "e2e web"];
    let expected = [&full[..], &full, &["e2e web"], &full].concat();
    assert_eq!(env.journal.lines("runs"), expected);
}

/// Answers each suite with the next finding, or passes when there is none left.
struct ScriptedQa {
    journal: Journal,
    findings: Mutex<std::collections::VecDeque<&'static str>>,
}

impl engine::QaRunner for ScriptedQa {
    fn run(&self, request: engine::QaRunRequest) -> BoxFuture<'_, engine::QaRunOutcome> {
        self.journal.append("runs", "suite");
        let finding = self.findings.lock().unwrap().pop_front();
        Box::pin(async move {
            engine::QaRunOutcome::Completed {
                criteria: Vec::new(),
                findings: finding
                    .map(|text| format!("{}|qa|{text}", request.repo_id))
                    .into_iter()
                    .collect(),
            }
        })
    }
}

async fn qa_order(findings: &[&'static str]) -> Vec<String> {
    let port = free_port();
    let env = Env::new(|journal| {
        let test = Some(journal.log("runs", "test"));
        let commands = RepoCommands {
            test,
            ..RepoCommands::default()
        };
        vec![("web", commands, port)]
    })
    .await;
    let journal = env.journal.clone();
    let dev = Worker::new(
        "dev_p",
        vec![done("dev", None); 4],
        move |_, dir, _, turn| {
            journal.append("runs", "dev");
            std::fs::write(dir.join("code.txt"), turn.to_string()).unwrap();
        },
    );
    let journal = env.journal.clone();
    let qa = Worker::new("qa_p", vec![done("qa", None); 4], move |_, _, roots, _| {
        journal.append("runs", "qa");
        let tests = roots
            .iter()
            .find(|root| root.components().any(|part| part.as_os_str() == "qa"))
            .unwrap();
        std::fs::create_dir_all(tests).unwrap();
        std::fs::write(tests.join("a.spec.ts"), "test('@AC-1', () => {})\n").unwrap();
    });
    let scripted = ScriptedQa {
        journal: env.journal.clone(),
        findings: Mutex::new(findings.iter().copied().collect()),
    };
    let engine = env.engine(
        vec![setter(&env, 1), Arc::new(dev), Arc::new(qa)],
        |config| config.qa_runner = Arc::new(scripted),
    );
    let yaml = format!(
        "{AGENTS}{QA}{STEPS}{CHECKS}  - id: qa\n    agent: qa\n    on_failure:\n      go_to: dev\n      max_cycles: 3\n"
    );
    let id = env.start(&engine, &yaml).await;
    env.until_status(&engine, &id, FeatureStatus::Completed)
        .await;
    env.journal.lines("runs")
}

#[tokio::test]
async fn ac_3_a_failed_qa_suite_runs_before_the_checks_and_qa_can_still_fix_its_test() {
    // Still broken in another way: back to the Developer before anything else runs.
    assert_eq!(
        qa_order(&["no guarda", "se cierra"]).await,
        [
            "dev", "test", "qa", "suite", "dev", "suite", "dev", "suite", "test", "qa", "suite"
        ]
    );
    // The same failure after a fix may be a wrong test: QA gets its turn.
    assert_eq!(
        qa_order(&["no guarda", "no guarda"]).await,
        [
            "dev", "test", "qa", "suite", "dev", "suite", "test", "qa", "suite"
        ]
    );
}

#[tokio::test]
async fn ac_4_two_tasks_with_the_same_port_take_turns_with_two_heavy_slots() {
    let port = free_port();
    let env = Env::new(|journal| {
        let mut commands = journal.repo("web", port);
        commands.e2e = Some(format!(
            "{}; {}; sleep 1; {}",
            journal.log("turns", "begin"),
            journal.e2e("web", port),
            journal.log("turns", "end")
        ));
        vec![("web", commands, port)]
    })
    .await;
    let engine = env.engine(
        vec![setter(&env, 2), developer(&["one", "two"])],
        |config| config.work_limits = WorkLimits::new(2, 2),
    );
    let yaml = format!("{AGENTS}{STEPS}{FUNCTIONAL}");
    let first = env.start(&engine, &yaml).await;
    let second = env.start(&engine, &yaml).await;
    for id in [&first, &second] {
        env.until_status(&engine, id, FeatureStatus::Completed)
            .await;
    }
    assert_eq!(
        env.journal.lines("turns"),
        vec!["begin", "end", "begin", "end"]
    );
    let mut starts = env.journal.lines("starts");
    starts.sort();
    assert_eq!(starts, vec!["web one", "web two"]);
}

/// One repository whose suite hangs while `journal/hang` exists.
async fn hanging_env(port: u16) -> Env {
    let env = Env::new(|journal| {
        let mut commands = journal.repo("web", port);
        commands.e2e = Some(format!(
            "{}; while test -e '{}'; do sleep 0.1; done; {}",
            journal.log("turns", "begin"),
            journal.0.join("hang").display(),
            journal.e2e("web", port)
        ));
        vec![("web", commands, port)]
    })
    .await;
    std::fs::write(env.journal.0.join("hang"), "").unwrap();
    env
}

async fn until_suite(env: &Env, count: usize) {
    until("suite running", || async {
        env.journal.lines("turns").len() == count
    })
    .await;
}

#[tokio::test]
async fn ac_5_pause_and_cancel_leave_no_service_and_no_slot() {
    let port = free_port();
    let env = hanging_env(port).await;
    let engine = env.engine(vec![setter(&env, 2), developer(&["one", "two"])], |_| {});
    let yaml = format!("{AGENTS}{STEPS}{FUNCTIONAL}");
    let first = env.start(&engine, &yaml).await;
    until_suite(&env, 1).await;
    assert!(listening(port));
    engine.pause_feature(&first).await.unwrap();
    assert!(!listening(port), "a paused task keeps no service");

    // The only heavy slot and the port are free for another task.
    let second = env.start(&engine, &yaml).await;
    until_suite(&env, 2).await;
    assert!(listening(port));
    engine.cancel_feature(&second, None).await.unwrap();
    assert!(!listening(port), "a cancelled task keeps no service");

    std::fs::remove_file(env.journal.0.join("hang")).unwrap();
    engine.resume_feature(&first).await.unwrap();
    env.until_status(&engine, &first, FeatureStatus::Completed)
        .await;
    until("closed port", || async { !listening(port) }).await;
}

#[tokio::test]
async fn ac_5_closing_kernd_stops_the_services_and_the_next_one_goes_on() {
    let port = free_port();
    let env = hanging_env(port).await;
    let engine = env.engine(vec![setter(&env, 1), developer(&["one"])], |_| {});
    let id = env
        .start(&engine, &format!("{AGENTS}{STEPS}{FUNCTIONAL}"))
        .await;
    until_suite(&env, 1).await;
    engine.shutdown().await;
    assert!(!listening(port));

    std::fs::remove_file(env.journal.0.join("hang")).unwrap();
    let next = env.engine(vec![setter(&env, 1), developer(&["one"])], |_| {});
    next.resume_all_on_startup().await.unwrap();
    env.until_status(&next, &id, FeatureStatus::Completed).await;
}

#[tokio::test]
async fn ac_5_a_killed_kernd_leaves_its_services_in_the_ledger_for_the_next_one() {
    let port = free_port();
    let env = hanging_env(port).await;
    let ledger = ProcessLedger::open(env.dir.path().join("ledger")).unwrap();
    let engine = env.engine(vec![setter(&env, 1), developer(&["one"])], |config| {
        config.process_ledger = Some(ledger.clone());
    });
    let id = env
        .start(&engine, &format!("{AGENTS}{STEPS}{FUNCTIONAL}"))
        .await;
    until_suite(&env, 1).await;
    assert!(listening(port));

    // What the next `kernd` does before it resumes anything.
    let report = tokio::task::spawn_blocking({
        let ledger = ledger.clone();
        move || ledger.reap_orphans()
    })
    .await
    .unwrap();
    // This engine is still alive: if the suite is reaped first, it may stop the
    // app itself before its turn. The closed port below proves the app stopped.
    assert_eq!(report.entries.len(), 2, "the app and its suite: {report:?}");
    assert!(!report.stopped().is_empty(), "{report:?}");
    until("closed port", || async { !listening(port) }).await;
    engine.cancel_feature(&id, None).await.unwrap();
    assert_eq!(
        std::fs::read_dir(env.dir.path().join("ledger"))
            .unwrap()
            .count(),
        0
    );
}
