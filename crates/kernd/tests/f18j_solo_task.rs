//! F-18j: the chat classifies a request and a solo task is done in the current
//! branch. Driven by a fake provider whose replies carry the intake markers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestResponse, AuthState, BoxFuture, MessageRole,
    ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus, RedactedEventSender,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::SecretRegistry;
use protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use ulid::Ulid;

const TASK_REPLY: &str = "Entendí, lo hago ahora.\n[[kern:task]]";
const QUESTION_REPLY: &str = "Es una app de viajes.";

/// A file to write and its content.
type FileWrite = (PathBuf, String);

/// Answers each turn with the next scripted reply and remembers what it was asked.
#[derive(Clone)]
struct MarkerProvider {
    id: String,
    replies: Arc<Mutex<VecDeque<String>>>,
    prompts: Arc<Mutex<Vec<String>>>,
    /// A file each turn writes, as the agent would.
    writes: Arc<Mutex<VecDeque<Option<FileWrite>>>>,
}

impl MarkerProvider {
    fn new(id: &str, replies: &[&str]) -> Self {
        Self {
            id: id.to_owned(),
            replies: Arc::new(Mutex::new(
                replies.iter().map(|reply| (*reply).to_owned()).collect(),
            )),
            prompts: Arc::new(Mutex::new(Vec::new())),
            writes: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    fn writing(self, writes: Vec<Option<(PathBuf, &str)>>) -> Self {
        *self.writes.lock().unwrap() = writes
            .into_iter()
            .map(|write| write.map(|(path, text)| (path, text.to_owned())))
            .collect();
        self
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}

impl AgentProvider for MarkerProvider {
    fn id(&self) -> &str {
        &self.id
    }
    fn display_name(&self) -> &str {
        "Marker Fake"
    }
    fn models(&self) -> Vec<ProviderModel> {
        vec![ProviderModel {
            id: "fake".to_owned(),
            name: "Fake".to_owned(),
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
        _request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let provider = self.id.clone();
        Box::pin(async move {
            Ok(SessionHandle {
                id: format!("sess-{}", Ulid::generate()),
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
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        self.prompts.lock().unwrap().push(input.prompt);
        if let Some(Some((path, text))) = self.writes.lock().unwrap().pop_front() {
            std::fs::write(path, text).unwrap();
        }
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| "ok".to_owned());
        let sid = session.id.clone();
        Box::pin(async move {
            let (mut sender, stream) = RedactedEventSender::channel(Default::default(), 16);
            tokio::spawn(async move {
                let _ = sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: reply.clone(),
                        structured_output: None,
                    })
                    .await;
                let _ = sender
                    .send(AgentEvent::TurnCompleted {
                        session_id: sid,
                        final_text: reply,
                        structured_output: None,
                    })
                    .await;
                sender.finish().await;
            });
            Ok(stream)
        })
    }
    fn steer_turn(&self, _: &SessionHandle, _: String) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt_turn(&self, _: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn respond_to_request(
        &self,
        _: &SessionHandle,
        _: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
    fn close(&self, _: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
}

fn init_temp_repo(dir: &Path) -> PathBuf {
    let repo = dir.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Solo Test"]);
    run(&["config", "user.email", "solo@kern.local"]);
    std::fs::write(repo.join("README.md"), "# repo\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);
    repo
}

struct Harness {
    dir: tempfile::TempDir,
    repo: PathBuf,
    store: Store,
    repo_id: String,
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_temp_repo(dir.path());
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Solo WS".to_owned(),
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
    let repo_id = ws.repositories[0].id.clone();
    Harness {
        dir,
        repo,
        store,
        repo_id,
    }
}

/// A daemon over the harness database. Calling it again builds a fresh one on a
/// reopened store, which is what a restart of `kernd` looks like.
fn context(harness: &Harness, store: Store, provider: &MarkerProvider) -> RpcContext {
    RpcContext::new(
        ServerInfo {
            data_dir: harness.dir.path().to_path_buf(),
            logs_dir: harness.dir.path().join("logs"),
        },
        store,
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(provider.clone())]),
        git::GitConfig::new(harness.dir.path().join("worktrees")),
    )
}

async fn call(
    conn: &mut Connection,
    ctx: &RpcContext,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    match conn.handle_text(&payload.to_string(), ctx).await {
        Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected Reply, got {other:?}"),
    }
}

async fn connect(ctx: &RpcContext) -> Connection {
    let mut conn = Connection::default();
    let res = call(
        &mut conn,
        ctx,
        0,
        "handshake",
        json!({ "protocolVersion": PROTOCOL_VERSION }),
    )
    .await;
    assert_eq!(res["result"]["protocolVersion"], json!(PROTOCOL_VERSION));
    conn
}

async fn create_writing_chat(conn: &mut Connection, ctx: &RpcContext, repo_id: &str) -> String {
    let created = call(
        conn,
        ctx,
        1,
        "chat.create",
        json!({
            "repoId": repo_id,
            "provider": "fake_marker",
            "permission": "write_checkout",
            "title": "Solo"
        }),
    )
    .await;
    created["result"]["id"].as_str().unwrap().to_owned()
}

async fn send(conn: &mut Connection, ctx: &RpcContext, chat_id: &str, text: &str) {
    let sent = call(
        conn,
        ctx,
        2,
        "chat.send",
        json!({ "chatId": chat_id, "text": text }),
    )
    .await;
    assert!(sent["error"].is_null(), "chat.send failed: {sent}");
}

async fn until<F, Fut>(what: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !condition().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn message_texts(store: &Store, chat_id: &str) -> Vec<String> {
    store
        .list_chat_messages_page(chat_id, None, 50)
        .await
        .unwrap()
        .messages
        .into_iter()
        .map(|message| message.text)
        .collect()
}

fn dirty_the_repo(repo: &Path) {
    std::fs::write(repo.join("scratch.txt"), "work in progress\n").unwrap();
}

fn count_worktrees(harness: &Harness) -> usize {
    let dir = harness.dir.path().join("worktrees");
    std::fs::read_dir(dir).map_or(0, |entries| entries.count())
}

#[tokio::test]
async fn a_question_gets_an_answer_and_nothing_else() {
    let harness = harness().await;
    let provider = MarkerProvider::new("fake_marker", &[QUESTION_REPLY]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;

    send(&mut conn, &ctx, &chat_id, "¿De qué trata este repo?").await;
    until("the answer is saved", || async {
        message_texts(&harness.store, &chat_id)
            .await
            .iter()
            .any(|text| text == QUESTION_REPLY)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    // No proceed message, no waiting, no worktree, no task.
    assert_eq!(provider.prompts().len(), 1);
    assert!(
        !harness
            .store
            .chat_waits_for_confirmation(&chat_id)
            .await
            .unwrap()
    );
    assert_eq!(count_worktrees(&harness), 0);
}

#[tokio::test]
async fn a_task_marker_makes_the_chat_do_it_in_the_current_branch() {
    let harness = harness().await;
    let provider = MarkerProvider::new("fake_marker", &[TASK_REPLY, "Listo."]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;

    send(
        &mut conn,
        &ctx,
        &chat_id,
        "Eliminá la sección de documentos",
    )
    .await;
    until("the chat is told to proceed", || async {
        provider
            .prompts()
            .iter()
            .any(|prompt| prompt.starts_with("[kern:proceed]"))
    })
    .await;

    // The same agent works in the checkout: no worktree, no orchestrator, no plan card.
    assert_eq!(count_worktrees(&harness), 0);
    assert!(
        !harness
            .store
            .chat_waits_for_confirmation(&chat_id)
            .await
            .unwrap()
    );
    let branch = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&harness.repo)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "main");
}

#[tokio::test]
async fn uncommitted_changes_make_the_task_wait_for_confirmation() {
    let harness = harness().await;
    dirty_the_repo(&harness.repo);
    let provider = MarkerProvider::new("fake_marker", &[TASK_REPLY, "Listo."]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;

    send(
        &mut conn,
        &ctx,
        &chat_id,
        "Eliminá la sección de documentos",
    )
    .await;
    until("the chat waits for the user", || async {
        harness
            .store
            .chat_waits_for_confirmation(&chat_id)
            .await
            .unwrap()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The warning is in the conversation and the agent was not told to start.
    let texts = message_texts(&harness.store, &chat_id).await;
    assert!(
        texts
            .iter()
            .any(|text| text.contains("cambios sin commitear"))
    );
    assert_eq!(provider.prompts().len(), 1);

    // The answer reaches the agent with the question attached, and the wait ends.
    send(&mut conn, &ctx, &chat_id, "Sí, seguí").await;
    until("the agent gets the answer", || async {
        provider
            .prompts()
            .iter()
            .any(|prompt| prompt.starts_with("[kern:uncommitted]") && prompt.contains("Sí, seguí"))
    })
    .await;
    assert!(
        !harness
            .store
            .chat_waits_for_confirmation(&chat_id)
            .await
            .unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(harness.repo.join("scratch.txt")).unwrap(),
        "work in progress\n"
    );
}

#[tokio::test]
async fn the_wait_survives_a_restart_of_the_daemon() {
    let harness = harness().await;
    dirty_the_repo(&harness.repo);
    let provider = MarkerProvider::new("fake_marker", &[TASK_REPLY]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;
    send(
        &mut conn,
        &ctx,
        &chat_id,
        "Eliminá la sección de documentos",
    )
    .await;
    until("the chat waits for the user", || async {
        harness
            .store
            .chat_waits_for_confirmation(&chat_id)
            .await
            .unwrap()
    })
    .await;

    // Restart: a new store over the same file and a new daemon with a new provider.
    drop(conn);
    drop(ctx);
    harness.store.close().await;
    let reopened = Store::open(&harness.dir.path().join("kern.db"))
        .await
        .unwrap();
    assert_eq!(
        reopened.list_chat_confirmation_waits().await.unwrap(),
        vec![chat_id.clone()]
    );
    let provider = MarkerProvider::new("fake_marker", &["Listo."]);
    let ctx = context(&harness, reopened.clone(), &provider);
    ctx.chats.recover_on_startup().await.unwrap();
    let mut conn = connect(&ctx).await;

    send(&mut conn, &ctx, &chat_id, "Sí, seguí").await;
    until("the answer reaches the agent after the restart", || async {
        provider
            .prompts()
            .iter()
            .any(|prompt| prompt.starts_with("[kern:uncommitted]"))
    })
    .await;
    assert!(
        reopened
            .list_chat_confirmation_waits()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn deleting_the_chat_clears_its_wait() {
    let harness = harness().await;
    dirty_the_repo(&harness.repo);
    let provider = MarkerProvider::new("fake_marker", &[]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;
    harness
        .store
        .begin_chat_confirmation_wait(&chat_id, "aviso")
        .await
        .unwrap();

    sqlx_delete_chat(&harness, &chat_id).await;
    assert!(
        harness
            .store
            .list_chat_confirmation_waits()
            .await
            .unwrap()
            .is_empty()
    );
}

/// Deleting a chat is a plain `DELETE`; the foreign key must take the wait with it.
async fn sqlx_delete_chat(harness: &Harness, chat_id: &str) {
    sqlx::query("DELETE FROM chats WHERE id = ?")
        .bind(chat_id)
        .execute(harness.store.pool())
        .await
        .unwrap();
}

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn what_a_turn_changes_goes_to_the_branch_of_the_chat_and_the_checkout_stays() {
    let harness = harness().await;
    // The user's own work in progress stays out of it.
    dirty_the_repo(&harness.repo);
    let provider = MarkerProvider::new("fake_marker", &["Listo, agregué la sección."])
        .writing(vec![Some((harness.repo.join("stops.txt"), "paradas\n"))]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;

    send(&mut conn, &ctx, &chat_id, "Agregá la sección de paradas").await;
    until("Kern reports the branch", || async {
        message_texts(&harness.store, &chat_id)
            .await
            .iter()
            .any(|text| text.starts_with("Guardé los cambios de app en la branch"))
    })
    .await;

    let branches = git_out(&harness.repo, &["branch", "--list", "kern/*"]);
    let branch = branches.trim_start_matches(['*', ' ']).to_owned();
    assert!(branch.starts_with("kern/solo-"), "{branches}");
    let files = git_out(&harness.repo, &["ls-tree", "-r", "--name-only", &branch]);
    assert_eq!(files, "README.md\nstops.txt");
    // The checkout did not move, and keeps both changes uncommitted.
    assert_eq!(
        git_out(&harness.repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
    let status = git_out(&harness.repo, &["status", "--porcelain"]);
    assert!(
        status.contains("scratch.txt") && status.contains("stops.txt"),
        "{status}"
    );
}

#[tokio::test]
async fn a_new_model_of_the_coordinator_gets_where_the_session_stands() {
    let harness = harness().await;
    let first = MarkerProvider::new("fake_marker", &["Armo el plan."]);
    let second = MarkerProvider::new("fake_other", &["Sigo yo."]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: harness.dir.path().to_path_buf(),
            logs_dir: harness.dir.path().join("logs"),
        },
        harness.store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(first.clone()), Arc::new(second.clone())]),
        git::GitConfig::new(harness.dir.path().join("worktrees")),
    );
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;
    send(&mut conn, &ctx, &chat_id, "Quiero un reporte de horas").await;
    until("the first model answers", || async {
        message_texts(&harness.store, &chat_id)
            .await
            .iter()
            .any(|text| text == "Armo el plan.")
    })
    .await;
    let thread = harness.store.thread_of_chat(&chat_id).await.unwrap();
    ctx.engine
        .save_thread_backlog(protocol::ThreadBacklogSaveParams {
            thread_id: thread.id.clone(),
            items: vec![protocol::BacklogItem {
                key: "report".to_owned(),
                title: "Reporte de horas".to_owned(),
                summary: String::new(),
                criteria: Vec::new(),
                zones: vec![protocol::BacklogZone {
                    repo: "app".to_owned(),
                    paths: vec!["src".to_owned()],
                }],
                depends_on: Vec::new(),
                size: protocol::TaskSizeInfo::Normal,
                stage: None,
                feature_id: None,
                developer_plan: Vec::new(),
                assignee: None,
            }],
        })
        .await
        .unwrap();

    // The user moves the Coordinator to another model.
    let switched = call(
        &mut conn,
        &ctx,
        3,
        "chat.send",
        json!({ "chatId": chat_id, "text": "¿Cómo va?", "provider": "fake_other" }),
    )
    .await;
    assert!(switched["error"].is_null(), "chat.send failed: {switched}");
    until("the new model is asked", || async {
        !second.prompts().is_empty()
    })
    .await;
    let prompt = second.prompts()[0].clone();
    let state = prompt.find("[kern:session-state]").expect(&prompt);
    let earlier = prompt.find("[kern:earlier]").expect(&prompt);
    assert!(state < earlier, "{prompt}");
    assert!(prompt.contains("- Reporte de horas"), "{prompt}");
    assert!(
        prompt.contains("waiting for the user's approval"),
        "{prompt}"
    );
    assert!(prompt.contains("Quiero un reporte de horas"), "{prompt}");
    let asked = prompt.find("¿Cómo va?").expect(&prompt);
    assert!(earlier < asked, "{prompt}");
}

fn notice(key: &str, notice: protocol::CoordinatorNotice) -> protocol::CoordinatorNoticeItem {
    protocol::CoordinatorNoticeItem {
        key: key.to_owned(),
        notice,
    }
}

#[tokio::test]
async fn the_coordinator_tells_each_fact_once_and_sums_up_at_the_end() {
    let harness = harness().await;
    let provider = MarkerProvider::new("fake_marker", &["Se hicieron las dos tasks."]);
    let ctx = context(&harness, harness.store.clone(), &provider);
    let mut conn = connect(&ctx).await;
    let chat_id = create_writing_chat(&mut conn, &ctx, &harness.repo_id).await;
    let pr = notice(
        "pr:a",
        protocol::CoordinatorNotice::PullRequestOpen {
            task: "Report".to_owned(),
            urls: vec!["https://example.test/pr/1".to_owned()],
        },
    );
    let notices = |texts: Vec<String>| {
        texts
            .into_iter()
            .filter(|text| text.starts_with(protocol::COORDINATOR_NOTICE_PREFIX))
            .collect::<Vec<_>>()
    };

    // Two facts that land together are one message.
    ctx.chats
        .tell_progress(
            &chat_id,
            vec![
                pr.clone(),
                notice(
                    "halfway:4",
                    protocol::CoordinatorNotice::Halfway {
                        finished: 2,
                        total: 4,
                    },
                ),
            ],
            None,
        )
        .await;
    let told = notices(message_texts(&harness.store, &chat_id).await);
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("\"pr:a\"") && told[0].contains("\"halfway:4\""));

    // The board still shows the open pull request: it is not told again.
    ctx.chats
        .tell_progress(&chat_id, vec![pr.clone()], None)
        .await;
    assert_eq!(
        notices(message_texts(&harness.store, &chat_id).await).len(),
        1
    );
    assert!(provider.prompts().is_empty());

    // The last task is done: the Coordinator sums up the session.
    ctx.chats
        .tell_progress(
            &chat_id,
            vec![
                pr,
                notice(
                    "all_done:4",
                    protocol::CoordinatorNotice::AllDone { total: 4 },
                ),
            ],
            Some("[kern:summary] Every task is done.".to_owned()),
        )
        .await;
    until("the Coordinator is asked for the summary", || async {
        provider
            .prompts()
            .iter()
            .any(|prompt| prompt.contains("[kern:summary]"))
    })
    .await;
    until("the summary is saved", || async {
        message_texts(&harness.store, &chat_id)
            .await
            .iter()
            .any(|text| text == "Se hicieron las dos tasks.")
    })
    .await;
    let told = notices(message_texts(&harness.store, &chat_id).await);
    assert_eq!(told.len(), 2);
    assert!(!told[1].contains("\"pr:a\""));
}
