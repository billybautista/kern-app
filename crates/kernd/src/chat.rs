//! Live-session Chat mode service: one isolated tokio task per active chat,
//! handling streaming turns, steering (or queued fallback), interruption,
//! interactive permission responses, secret redaction and persistence.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestKind,
    AgentRequestResponse, ErrorClass, FileChangeKind, IdlePolicy, MessageRole, PermissionMode,
    PlanStatus, ProviderRegistry, SessionHandle, SessionRequest, SupervisedTurn, Supervision,
    TurnClock, TurnInput, TurnMonitor,
};
use git::{GitConfig, WorktreeManager};
use kern_core::EnvPolicy;
use protocol::{
    AgentEventInfo, AgentFileChangeKindInfo, AgentRequestKindInfo, ChatAckResult,
    ChatArchiveParams, ChatChangesParams, ChatChangesResult, ChatCreateParams, ChatEventParams,
    ChatFileChange, ChatGetParams, ChatGetResult, ChatInterruptParams, ChatListParams,
    ChatListResult, ChatMessage, ChatMessageRole, ChatMessageState, ChatPermission,
    ChatRespondDecision, ChatRespondParams, ChatSendParams, ChatSendResult, ChatStatus,
    ChatSteerDelivery, ChatSteerParams, ChatSteerResult, ChatSummary, ChatUpdatedParams,
    PlanEntryInfo, PlanStatusInfo, RpcError, ServerNotification, Topic,
};
use store::{
    ChatMessageRecord, ChatMessageRole as StoreMessageRole, ChatMessageState as StoreMessageState,
    ChatPermission as StoreChatPermission, ChatRecord, ChatStatus as StoreChatStatus, NewChat,
    Project, Repository, Store, StoreError,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use ulid::Ulid;

mod title;

use crate::chat_intake::{INTAKE_INSTRUCTIONS, IntakeDecision, board_skill, intake_decision};
use crate::events::EventBus;
use crate::project_knowledge::{MEMORY_INSTRUCTIONS, knowledge_prompt, memory_proposals};
use crate::secrets::SecretRegistry;

const DEFAULT_PAGE_LIMIT: u32 = 50;
const MAX_PAGE_LIMIT: u32 = 200;
/// Durable events written together at most.
const EVENT_BATCH_LIMIT: usize = 64;

struct ChatTaskEntry {
    cmd_tx: mpsc::Sender<ChatCommand>,
    handle: JoinHandle<()>,
}

/// The agent a `chat.send` asks the chat to use from this turn on.
struct AgentSwitch {
    provider: String,
    model: Option<String>,
    effort: Option<String>,
}

enum ChatCommand {
    Send {
        text: String,
        agent: Option<AgentSwitch>,
        reply: oneshot::Sender<Result<ChatSendResult, RpcError>>,
    },
    Steer {
        text: String,
        reply: oneshot::Sender<Result<ChatSteerResult, RpcError>>,
    },
    Interrupt {
        reply: oneshot::Sender<Result<ChatAckResult, RpcError>>,
    },
    Respond {
        request_id: String,
        decision: ChatRespondDecision,
        text: Option<String>,
        reply: oneshot::Sender<Result<ChatAckResult, RpcError>>,
    },
    Archive {
        reply: oneshot::Sender<Result<ChatSummary, RpcError>>,
    },
    /// Starts the queued messages of an idle chat, such as a task Kern handed it.
    StartQueued,
}

#[derive(Clone)]
struct ChatShared {
    store: Store,
    events: EventBus,
    secrets: SecretRegistry,
    providers: ProviderRegistry,
    git_config: GitConfig,
    data_dir: PathBuf,
    engine: Option<engine::EngineHandle>,
    /// Ask the model for a short title after the first message of a session.
    model_titles: bool,
    /// What each running turn waits for the user to answer. Only lives while the turn does.
    waiting: Arc<Mutex<HashMap<String, AgentRequestKindInfo>>>,
    /// A task the plan handed to a chat while it asks about uncommitted changes:
    /// it goes with the user's answer.
    handed: Arc<Mutex<HashMap<String, String>>>,
}

impl ChatShared {
    fn waiting_for(&self, chat_id: &str) -> Option<AgentRequestKindInfo> {
        let map = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
        map.get(chat_id).copied()
    }

    /// Records the change and tells the clients, so lists of chats can redraw.
    async fn set_waiting(&self, chat_id: &str, kind: Option<AgentRequestKindInfo>) {
        let changed = {
            let mut map = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
            let before = map.get(chat_id).copied();
            match kind {
                Some(kind) => map.insert(chat_id.to_owned(), kind),
                None => map.remove(chat_id),
            };
            before != kind
        };
        if changed && let Ok(chat) = self.store.get_chat(chat_id).await {
            publish_chat_updated(&self.events, chat_summary_from_store(chat, &self.secrets));
        }
    }
}

/// Manages active live chat sessions, isolating each chat in its own tokio task.
#[derive(Clone)]
pub struct ChatService {
    shared: ChatShared,
    tasks: Arc<Mutex<HashMap<String, ChatTaskEntry>>>,
}

impl fmt::Debug for ChatService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = match self.tasks.lock() {
            Ok(g) => g.len(),
            Err(p) => p.into_inner().len(),
        };
        f.debug_struct("ChatService")
            .field("active_tasks", &count)
            .finish()
    }
}

impl ChatService {
    pub fn new(
        store: Store,
        events: EventBus,
        secrets: SecretRegistry,
        providers: ProviderRegistry,
        git_config: GitConfig,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            shared: ChatShared {
                store,
                events,
                secrets,
                providers,
                git_config,
                data_dir,
                engine: None,
                model_titles: false,
                waiting: Arc::new(Mutex::new(HashMap::new())),
                handed: Arc::new(Mutex::new(HashMap::new())),
            },
            tasks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The plan of the chat's session came out as one task: the chat does it
    /// itself, in the checkout, like a task it had classified on its own.
    pub async fn hand_solo_task(&self, chat_id: &str, task: String) {
        let task = self.shared.secrets.redact(&task);
        if !start_solo_task(&self.shared, chat_id, Some(&task)).await {
            tracing::warn!("the chat of the session cannot write: the task stays undone");
            return;
        }
        let _ = self
            .ensure_task(chat_id)
            .send(ChatCommand::StartQueued)
            .await;
    }

    /// Tells the chat what is new on its session's board, once per fact. When
    /// the last task is done the Coordinator sums up the session in a turn.
    pub async fn tell_progress(
        &self,
        chat_id: &str,
        items: Vec<protocol::CoordinatorNoticeItem>,
        summary: Option<String>,
    ) {
        let store = &self.shared.store;
        let Ok(chat) = store.get_chat(chat_id).await else {
            return;
        };
        if chat.status == StoreChatStatus::Archived {
            return;
        }
        let Ok(page) = store.list_chat_messages_page(chat_id, None, 200).await else {
            return;
        };
        let told = crate::coordinator_notices::told_keys(
            page.messages
                .iter()
                .filter(|message| message.role == StoreMessageRole::System)
                .map(|message| message.text.as_str()),
        );
        let fresh: Vec<_> = items
            .into_iter()
            .filter(|item| !told.contains(&item.key))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let all_done = fresh.iter().any(crate::coordinator_notices::is_all_done);
        let payload = serde_json::to_value(&fresh).unwrap_or(serde_json::Value::Null);
        let text =
            crate::coordinator_notices::notice_message(&self.shared.secrets.redact_json(&payload));
        if let Err(err) = store
            .append_chat_message(
                chat_id,
                StoreMessageRole::System,
                &text,
                StoreMessageState::Final,
                None,
            )
            .await
        {
            tracing::warn!(
                error = %self.shared.secrets.redact(&err.to_string()),
                "could not tell the chat how its session goes"
            );
            return;
        }
        if let Ok(chat) = store.get_chat(chat_id).await {
            publish_chat_updated(
                &self.shared.events,
                chat_summary_from_store(chat, &self.shared.secrets),
            );
        }
        if all_done && let Some(summary) = summary {
            let asked = store
                .append_chat_message(
                    chat_id,
                    StoreMessageRole::User,
                    &self.shared.secrets.redact(&summary),
                    StoreMessageState::Queued,
                    None,
                )
                .await;
            if asked.is_ok() {
                let _ = self
                    .ensure_task(chat_id)
                    .send(ChatCommand::StartQueued)
                    .await;
            }
        }
    }

    /// New sessions are named by the model after their first message.
    pub fn with_model_titles(mut self) -> Self {
        self.shared.model_titles = true;
        self
    }

    /// Lets a session that was asked for work get its tasks proposed.
    pub fn with_engine(mut self, engine: engine::EngineHandle) -> Self {
        self.shared.engine = Some(engine);
        self
    }

    /// Marks any chats left in `running` status after an abrupt daemon restart
    /// back to `idle` and records an interruption `turn_failed` event.
    pub async fn recover_on_startup(&self) -> Result<Vec<String>, StoreError> {
        self.shared.store.recover_running_chats().await
    }

    pub async fn create(&self, params: ChatCreateParams) -> Result<ChatSummary, RpcError> {
        self.create_in_project(params, None).await
    }

    /// Creates a chat whose thread goes to `project_id`, or to General without one.
    pub async fn create_in_project(
        &self,
        params: ChatCreateParams,
        project_id: Option<&str>,
    ) -> Result<ChatSummary, RpcError> {
        if self.shared.providers.get(&params.provider).is_none() {
            return Err(RpcError::not_found(format!(
                "provider '{}' not found",
                params.provider
            )));
        }

        // It ends up as an argument of the CLI, so only a plain word gets through.
        if let Some(effort) = &params.effort
            && (effort.is_empty()
                || effort.len() > 16
                || !effort.bytes().all(|byte| byte.is_ascii_lowercase()))
        {
            return Err(RpcError::invalid_params("invalid effort"));
        }

        let chat_id = Ulid::generate().to_string();

        let (workspace_id, repo_id, working_dir, worktree_branch) = match params.repo_id {
            None => {
                if params.permission != ChatPermission::ReadOnly {
                    return Err(RpcError::invalid_params(
                        "write permissions require a repository; chats without a repo must use read_only",
                    ));
                }
                let dir = self.shared.data_dir.join("chats").join(&chat_id);
                tokio::fs::create_dir_all(&dir).await.map_err(|err| {
                    RpcError::internal_error(format!(
                        "failed to create chat working dir {}: {err}",
                        dir.display()
                    ))
                })?;
                (params.workspace_id, None, dir, None)
            }
            Some(rid) => {
                let repo = self
                    .shared
                    .store
                    .get_repository_by_id(&rid)
                    .await
                    .map_err(|e| map_store_err(e, &self.shared.secrets))?;
                if let Some(ref ws_id) = params.workspace_id
                    && ws_id != &repo.workspace_id
                {
                    return Err(RpcError::invalid_params(
                        "repository does not belong to the specified workspace",
                    ));
                }
                let ws_id = repo.workspace_id.clone();
                match params.permission {
                    ChatPermission::ReadOnly | ChatPermission::WriteCheckout => {
                        (Some(ws_id), Some(repo.id), PathBuf::from(&repo.path), None)
                    }
                    ChatPermission::WriteWorktree => {
                        let ws = self
                            .shared
                            .store
                            .get_workspace(&ws_id)
                            .await
                            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
                        let mut git_cfg = self.shared.git_config.clone();
                        git_cfg.redactor = self.shared.secrets.redactor();
                        let mgr = WorktreeManager::new(git_cfg);
                        let wt = mgr
                            .ensure_chat_worktree(
                                &ws.workspace.name,
                                &chat_id,
                                &repo.name,
                                Path::new(&repo.path),
                                repo.commands.install.as_deref(),
                            )
                            .await
                            .map_err(|err| {
                                RpcError::internal_error(
                                    self.shared.secrets.redact(&err.to_string()),
                                )
                            })?;
                        (Some(ws_id), Some(repo.id), wt.path, Some(wt.branch))
                    }
                }
            }
        };

        let raw_title = params
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Nuevo chat".to_owned());
        let safe_title = self.shared.secrets.redact(&raw_title);

        let record = self
            .shared
            .store
            .create_chat_in_project(
                NewChat {
                    id: Some(chat_id),
                    workspace_id,
                    repo_id,
                    provider: params.provider,
                    model: params.model,
                    effort: params.effort,
                    permission: permission_to_store(params.permission),
                    title: safe_title,
                    working_dir: working_dir.to_string_lossy().into_owned(),
                    worktree_branch,
                },
                project_id,
            )
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;

        let summary = chat_summary_from_store(record, &self.shared.secrets);
        publish_chat_updated(&self.shared.events, summary.clone());
        Ok(summary)
    }

    /// What the chat waits for the user to answer, if anything.
    pub fn waiting(&self, chat_id: &str) -> Option<AgentRequestKindInfo> {
        self.shared.waiting_for(chat_id)
    }

    pub async fn send(&self, params: ChatSendParams) -> Result<ChatSendResult, RpcError> {
        let chat = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        if chat.status == StoreChatStatus::Archived {
            return Err(RpcError::invalid_state("chat is archived"));
        }

        let tx = self.ensure_task(&chat.id);
        let (reply_tx, reply_rx) = oneshot::channel();
        let agent = params.provider.map(|provider| AgentSwitch {
            provider,
            model: params.model,
            effort: params.effort,
        });
        tx.send(ChatCommand::Send {
            text: params.text,
            agent,
            reply: reply_tx,
        })
        .await
        .map_err(|_| RpcError::internal_error("chat task closed unexpectedly"))?;
        reply_rx
            .await
            .map_err(|_| RpcError::internal_error("chat task dropped reply"))?
    }

    pub async fn steer(&self, params: ChatSteerParams) -> Result<ChatSteerResult, RpcError> {
        let chat = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        if chat.status == StoreChatStatus::Archived {
            return Err(RpcError::invalid_state("chat is archived"));
        }

        let tx = self.ensure_task(&chat.id);
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ChatCommand::Steer {
            text: params.text,
            reply: reply_tx,
        })
        .await
        .map_err(|_| RpcError::internal_error("chat task closed unexpectedly"))?;
        reply_rx
            .await
            .map_err(|_| RpcError::internal_error("chat task dropped reply"))?
    }

    pub async fn interrupt(&self, params: ChatInterruptParams) -> Result<ChatAckResult, RpcError> {
        let chat = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        if chat.status == StoreChatStatus::Archived {
            return Err(RpcError::invalid_state("chat is archived"));
        }

        let tx = self.ensure_task(&chat.id);
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ChatCommand::Interrupt { reply: reply_tx })
            .await
            .map_err(|_| RpcError::internal_error("chat task closed unexpectedly"))?;
        reply_rx
            .await
            .map_err(|_| RpcError::internal_error("chat task dropped reply"))?
    }

    pub async fn respond(&self, params: ChatRespondParams) -> Result<ChatAckResult, RpcError> {
        let chat = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        if chat.status == StoreChatStatus::Archived {
            return Err(RpcError::invalid_state("chat is archived"));
        }

        let tx = self.ensure_task(&chat.id);
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ChatCommand::Respond {
            request_id: params.request_id,
            decision: params.decision,
            text: params.text,
            reply: reply_tx,
        })
        .await
        .map_err(|_| RpcError::internal_error("chat task closed unexpectedly"))?;
        reply_rx
            .await
            .map_err(|_| RpcError::internal_error("chat task dropped reply"))?
    }

    pub async fn list(&self, params: ChatListParams) -> Result<ChatListResult, RpcError> {
        let records = self
            .shared
            .store
            .list_chats(
                params.workspace_id.as_deref(),
                params.include_archived.unwrap_or(false),
            )
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        let chats = records
            .into_iter()
            .map(|r| chat_summary_from_store(r, &self.shared.secrets))
            .collect();
        Ok(ChatListResult { chats })
    }

    pub async fn get(&self, params: ChatGetParams) -> Result<ChatGetResult, RpcError> {
        let record = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        let limit = params
            .limit
            .unwrap_or(DEFAULT_PAGE_LIMIT)
            .clamp(1, MAX_PAGE_LIMIT);
        let page = self
            .shared
            .store
            .list_chat_messages_page(&params.chat_id, params.before_seq, limit)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;
        Ok(ChatGetResult {
            chat: chat_summary_from_store(record, &self.shared.secrets),
            messages: page
                .messages
                .into_iter()
                .map(|m| chat_message_from_store(m, &self.shared.secrets))
                .collect(),
            next_before_seq: page.next_before_seq,
        })
    }

    /// What differs from `HEAD` in the checkout of the chat, from git itself.
    pub async fn changes(&self, params: ChatChangesParams) -> Result<ChatChangesResult, RpcError> {
        let chat = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|err| map_store_err(err, &self.shared.secrets))?;
        if chat.repo_id.is_none() {
            return Ok(ChatChangesResult {
                branch: None,
                additions: 0,
                deletions: 0,
                files: Vec::new(),
            });
        }
        let project = chat_project(&chat, &self.shared)
            .await
            .map_err(|err| map_store_err(err, &self.shared.secrets))?;
        let roots: Vec<PathBuf> = match project_roots_of(&chat, project.as_ref()) {
            roots if roots.is_empty() => vec![PathBuf::from(&chat.working_dir)],
            roots => roots,
        };
        let cli = git::GitCli::new(self.shared.git_config.clone());
        let internal = |err: git::GitError| {
            RpcError::internal_error(self.shared.secrets.redact(&err.to_string()))
        };
        let mut files: Vec<ChatFileChange> = Vec::new();
        for root in &roots {
            let set = git::collect_checkout_changes(&cli, root)
                .await
                .map_err(internal)?;
            // With several repositories the folder says which one a path is in.
            let prefix = match (roots.len() > 1, root.file_name()) {
                (true, Some(name)) => format!("{}/", name.to_string_lossy()),
                _ => String::new(),
            };
            files.extend(set.files.into_iter().map(|file| ChatFileChange {
                path: format!("{prefix}{}", file.path),
                additions: u32::try_from(file.additions).unwrap_or(u32::MAX),
                deletions: u32::try_from(file.deletions).unwrap_or(u32::MAX),
            }));
        }
        let head = cli
            .run_raw(
                Path::new(&chat.working_dir),
                ["symbolic-ref", "--quiet", "--short", "HEAD"],
            )
            .await
            .map_err(internal)?;
        let branch = head
            .success
            .then(|| head.stdout_lossy().trim().to_owned())
            .filter(|name| !name.is_empty());
        Ok(ChatChangesResult {
            branch,
            additions: files.iter().map(|file| file.additions).sum(),
            deletions: files.iter().map(|file| file.deletions).sum(),
            files,
        })
    }

    pub async fn archive(&self, params: ChatArchiveParams) -> Result<ChatSummary, RpcError> {
        // Verify the chat exists first.
        let _ = self
            .shared
            .store
            .get_chat(&params.chat_id)
            .await
            .map_err(|e| map_store_err(e, &self.shared.secrets))?;

        let existing_tx = {
            let guard = match self.tasks.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            guard
                .get(&params.chat_id)
                .filter(|e| !e.handle.is_finished())
                .map(|e| e.cmd_tx.clone())
        };

        let summary = if let Some(tx) = existing_tx {
            let (reply_tx, reply_rx) = oneshot::channel();
            if tx
                .send(ChatCommand::Archive { reply: reply_tx })
                .await
                .is_ok()
            {
                reply_rx
                    .await
                    .map_err(|_| RpcError::internal_error("chat task dropped archive reply"))??
            } else {
                archive_in_store(&self.shared, &params.chat_id).await?
            }
        } else {
            archive_in_store(&self.shared, &params.chat_id).await?
        };

        if let Ok(mut guard) = self.tasks.lock() {
            guard.remove(&params.chat_id);
        }

        Ok(summary)
    }

    fn ensure_task(&self, chat_id: &str) -> mpsc::Sender<ChatCommand> {
        let mut guard = match self.tasks.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(entry) = guard.get(chat_id)
            && !entry.handle.is_finished()
        {
            return entry.cmd_tx.clone();
        }
        let (cmd_tx, cmd_rx) = mpsc::channel(32);
        let shared = self.shared.clone();
        let cid = chat_id.to_owned();
        let handle = tokio::spawn(run_chat_task(shared, cid, cmd_rx));
        guard.insert(
            chat_id.to_owned(),
            ChatTaskEntry {
                cmd_tx: cmd_tx.clone(),
                handle,
            },
        );
        cmd_tx
    }
}

async fn archive_in_store(shared: &ChatShared, chat_id: &str) -> Result<ChatSummary, RpcError> {
    let updated = shared
        .store
        .update_chat_status(chat_id, StoreChatStatus::Archived)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    let summary = chat_summary_from_store(updated, &shared.secrets);
    publish_chat_updated(&shared.events, summary.clone());
    Ok(summary)
}

struct ActiveTurnState {
    turn: SupervisedTurn,
    turn_id: String,
    saw_assistant_message: bool,
    /// Durable events of a burst, not stored yet.
    pending: Vec<AgentEventInfo>,
    /// The repositories the chat writes in, as they were when the turn started.
    before: Vec<crate::chat_delivery::RepoBefore>,
}

struct ChatTurnMonitor {
    events: EventBus,
    owner: engine::TurnOwner,
    topic: Topic,
}

impl TurnMonitor for ChatTurnMonitor {
    fn activity(&self, clock: &TurnClock) {
        self.events.publish(
            vec![self.topic.clone()],
            ServerNotification::TurnActivity(engine::turn_activity_params(clock, &self.owner)),
        );
    }

    fn idle(&self, clock: &TurnClock) {
        self.events.publish(
            vec![self.topic.clone()],
            ServerNotification::TurnIdle(engine::turn_idle_params(clock, &self.owner)),
        );
    }
}

/// Starts a turn of `chat` under the silence limit of its workspace.
async fn start_chat_turn(
    shared: &ChatShared,
    chat: &ChatRecord,
    provider: Arc<dyn AgentProvider>,
    session: &SessionHandle,
    turn_id: String,
    prompt: String,
) -> Result<ActiveTurnState, AgentError> {
    let mut policy = IdlePolicy::default();
    if let Some(workspace_id) = &chat.workspace_id
        && let Ok(found) = shared.store.get_workspace(workspace_id).await
    {
        policy = IdlePolicy::with_timeout(Duration::from_secs(u64::from(
            found.workspace.agent_idle_timeout_seconds,
        )));
    }
    let mut supervision = Supervision::new(turn_id.clone(), policy);
    supervision.monitor = Some(Arc::new(ChatTurnMonitor {
        events: shared.events.clone(),
        owner: engine::TurnOwner {
            chat_id: Some(chat.id.clone()),
            ..engine::TurnOwner::default()
        },
        topic: Topic::Chat(chat.id.clone()),
    }));
    let before = writable_repos_before(shared, chat).await;
    // The checkout changes between turns, so its state goes with every one,
    // after the message: what Kern tells the agent first stays first.
    let prompt = match crate::chat_repo_state::repo_state_block(
        &shared.git_config,
        &chat_repo_paths(shared, chat).await,
    )
    .await
    {
        Some(state) => format!("{prompt}\n\n{}", shared.secrets.redact(&state)),
        None => prompt,
    };
    let turn =
        SupervisedTurn::start(provider, session, TurnInput::new(prompt), supervision).await?;
    Ok(ActiveTurnState {
        turn,
        turn_id,
        saw_assistant_message: false,
        pending: Vec::new(),
        before,
    })
}

/// Every repository the agent of `chat` works with, where it sees it: the one
/// the session starts in at its working directory, the rest at their checkout.
async fn chat_repo_paths(shared: &ChatShared, chat: &ChatRecord) -> Vec<(String, PathBuf)> {
    match chat_project(chat, shared).await {
        Ok(Some((_, repos))) if !repos.is_empty() => repos
            .into_iter()
            .map(|repo| {
                let path = if chat.repo_id.as_deref() == Some(repo.id.as_str()) {
                    PathBuf::from(&chat.working_dir)
                } else {
                    PathBuf::from(&repo.path)
                };
                (repo.name, path)
            })
            .collect(),
        Ok(_) => match &chat.repo_id {
            Some(id) => match shared.store.get_repository_by_id(id).await {
                Ok(repo) => vec![(repo.name, PathBuf::from(&chat.working_dir))],
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

/// A chat that writes in the checkout of its project delivers what it changed.
async fn writable_repos_before(
    shared: &ChatShared,
    chat: &ChatRecord,
) -> Vec<crate::chat_delivery::RepoBefore> {
    if chat.repo_id.is_none() || chat.permission != StoreChatPermission::WriteCheckout {
        return Vec::new();
    }
    let repos: Vec<(String, PathBuf)> = match chat_project(chat, shared).await {
        Ok(Some((_, repos))) if !repos.is_empty() => repos
            .into_iter()
            .map(|repo| (repo.name, PathBuf::from(repo.path)))
            .collect(),
        Ok(_) => {
            let name = match &chat.repo_id {
                Some(id) => match shared.store.get_repository_by_id(id).await {
                    Ok(repo) => repo.name,
                    Err(_) => return Vec::new(),
                },
                None => return Vec::new(),
            };
            vec![(name, PathBuf::from(&chat.working_dir))]
        }
        Err(_) => return Vec::new(),
    };
    crate::chat_delivery::capture(&shared.git_config, &repos).await
}

/// Commits what the turn changed on the branch of the chat and opens its PR,
/// in the background: pushing can take a while.
fn deliver_turn(
    shared: &ChatShared,
    chat_id: &str,
    before: Vec<crate::chat_delivery::RepoBefore>,
    summary: String,
) {
    if before.is_empty() {
        return;
    }
    let shared = shared.clone();
    let chat_id = chat_id.to_owned();
    tokio::spawn(async move {
        let Ok(chat) = shared.store.get_chat(&chat_id).await else {
            return;
        };
        let title = chat.title.clone();
        let turn = crate::chat_delivery::TurnDelivery {
            git_config: &shared.git_config,
            secrets: &shared.secrets,
            data_dir: &shared.data_dir,
            chat_id: &chat_id,
            title: &title,
            summary: &summary,
        };
        let notes = crate::chat_delivery::deliver(&turn, before).await;
        if notes.is_empty() {
            return;
        }
        let text = shared.secrets.redact(&notes.join("\n"));
        let _ = shared
            .store
            .append_chat_message(
                &chat_id,
                StoreMessageRole::System,
                &text,
                StoreMessageState::Final,
                None,
            )
            .await;
        if let Ok(chat) = shared.store.get_chat(&chat_id).await {
            publish_chat_updated(
                &shared.events,
                chat_summary_from_store(chat, &shared.secrets),
            );
        }
    });
}

async fn run_chat_task(
    shared: ChatShared,
    chat_id: String,
    mut cmd_rx: mpsc::Receiver<ChatCommand>,
) {
    let mut session: Option<SessionHandle> = None;
    let mut active_turn: Option<ActiveTurnState> = None;

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    ChatCommand::Send { text, agent, reply } => {
                        if active_turn.is_some() {
                            let _ = reply.send(Err(RpcError::chat_busy(
                                "a turn is already running in this chat; use chat.steer instead",
                            )));
                            continue;
                        }
                        let res = handle_send(&shared, &chat_id, &mut session, text, agent).await;
                        match res {
                            Ok((send_result, turn_state)) => {
                                active_turn = Some(turn_state);
                                let _ = reply.send(Ok(send_result));
                            }
                            Err(err) => {
                                let _ = reply.send(Err(err));
                            }
                        }
                    }
                    ChatCommand::Steer { text, reply } => {
                        if active_turn.is_none() {
                            let _ = reply.send(Err(RpcError::invalid_state(
                                "no active turn to steer; use chat.send",
                            )));
                            continue;
                        }
                        let res = handle_steer(&shared, &chat_id, session.as_ref(), text).await;
                        let _ = reply.send(res);
                    }
                    ChatCommand::Interrupt { reply } => {
                        let res = handle_interrupt(
                            &shared,
                            &chat_id,
                            session.as_ref(),
                            &mut active_turn,
                        )
                        .await;
                        let _ = reply.send(res);
                    }
                    ChatCommand::Respond { request_id, decision, text, reply } => {
                        let res = handle_respond(
                            &shared,
                            &chat_id,
                            session.as_ref(),
                            active_turn.as_ref(),
                            request_id,
                            decision,
                            text,
                        )
                        .await;
                        let _ = reply.send(res);
                    }
                    ChatCommand::StartQueued => {
                        if active_turn.is_none()
                            && !shared
                                .store
                                .list_queued_chat_messages(&chat_id)
                                .await
                                .unwrap_or_default()
                                .is_empty()
                        {
                            if let Ok(running) = shared
                                .store
                                .update_chat_status(&chat_id, StoreChatStatus::Running)
                                .await
                            {
                                publish_chat_updated(
                                    &shared.events,
                                    chat_summary_from_store(running, &shared.secrets),
                                );
                            }
                            active_turn =
                                finish_turn_or_start_queued(&shared, &chat_id, &mut session).await;
                        }
                    }
                    ChatCommand::Archive { reply } => {
                        if let Some(ref handle) = session
                            && let Ok(chat) = shared.store.get_chat(&chat_id).await
                            && let Some(provider) = shared.providers.get(&chat.provider)
                        {
                            if let Some(mut state) = active_turn.take() {
                                let _ = provider.interrupt_turn(handle).await;
                                flush_events(&shared, &chat_id, &mut state).await;
                                state.turn.stop().await;
                            }
                            let _ = provider.close(handle.clone()).await;
                        }
                        let res = archive_in_store(&shared, &chat_id).await;
                        let _ = reply.send(res);
                        break;
                    }
                }
            }
            maybe_event = next_active_event(&mut active_turn), if active_turn.is_some() => {
                match maybe_event {
                    Some(Ok(event)) => {
                        let is_terminal = matches!(
                            event,
                            AgentEvent::TurnCompleted { .. } | AgentEvent::TurnFailed { .. }
                        );
                        handle_stream_event(
                            &shared,
                            &chat_id,
                            active_turn.as_mut(),
                            event,
                        )
                        .await;
                        if is_terminal {
                            // Silence ended it: that session is closed already.
                            if active_turn.as_ref().is_some_and(|state| state.turn.timed_out()) {
                                session = None;
                            }
                            active_turn = finish_turn_or_start_queued(
                                &shared,
                                &chat_id,
                                &mut session,
                            )
                            .await;
                        }
                    }
                    Some(Err(err)) => {
                        let err_event = AgentEventInfo::TurnFailed {
                            error_class: error_class_to_str(err.error_class()).to_owned(),
                            message: shared.secrets.redact(&err.to_string()),
                            reset_at: None,
                            exit_code: None,
                        };
                        if let Some(state) = active_turn.as_mut() {
                            state.pending.push(err_event);
                            flush_events(&shared, &chat_id, state).await;
                        }
                        active_turn = finish_turn_or_start_queued(
                            &shared,
                            &chat_id,
                            &mut session,
                        )
                        .await;
                    }
                    None => {
                        if let Some(state) = active_turn.as_mut() {
                            flush_events(&shared, &chat_id, state).await;
                        }
                        active_turn = finish_turn_or_start_queued(
                            &shared,
                            &chat_id,
                            &mut session,
                        )
                        .await;
                    }
                }
            }
        }
    }
}

async fn next_active_event(
    active_turn: &mut Option<ActiveTurnState>,
) -> Option<Result<AgentEvent, AgentError>> {
    match active_turn {
        Some(state) => state.turn.next().await,
        None => None,
    }
}

/// The session of a chat and whether it starts without memory of the chat: a
/// new session of the provider (another provider, or one that could not resume)
/// gets the earlier conversation with its first turn.
async fn ensure_chat_session(
    shared: &ChatShared,
    chat: &ChatRecord,
    provider: &Arc<dyn AgentProvider>,
    session_slot: &mut Option<SessionHandle>,
) -> Result<(SessionHandle, bool), RpcError> {
    if let Some(existing) = session_slot.as_ref() {
        return Ok((existing.clone(), false));
    }

    let req = build_session_request(chat, shared).await?;
    let resumed = match &chat.session_id {
        Some(persisted_sid) if provider.capabilities().resume => provider
            .resume_session(persisted_sid.clone(), req.clone())
            .await
            .ok(),
        _ => None,
    };
    let fresh = resumed.is_none();
    let handle = match resumed {
        Some(handle) => handle,
        None => provider
            .open_session(req)
            .await
            .map_err(|e| RpcError::internal_error(shared.secrets.redact(&e.to_string())))?,
    };

    let _ = shared
        .store
        .update_chat_session_id(&chat.id, Some(&handle.id))
        .await;
    *session_slot = Some(handle.clone());
    Ok((handle, fresh))
}

/// What a session that starts without memory of the chat needs to go on as the
/// same Coordinator: where the work of the session stands, then what was said.
async fn earlier_context(shared: &ChatShared, chat_id: &str, skip: &[String]) -> Option<String> {
    let state = session_state(shared, chat_id).await;
    let conversation = earlier_conversation(shared, chat_id, skip).await;
    match (state, conversation) {
        (None, None) => None,
        (state, conversation) => Some(format!(
            "{}{}",
            state.unwrap_or_default(),
            conversation.unwrap_or_default()
        )),
    }
}

/// The plan and the board of the chat's session, with what waits for the user.
async fn session_state(shared: &ChatShared, chat_id: &str) -> Option<String> {
    let engine = shared.engine.as_ref()?;
    let thread = shared.store.thread_of_chat(chat_id).await.ok()?;
    let backlog = engine
        .thread_backlog(&thread.id)
        .await
        .ok()
        .and_then(|result| result.backlog);
    let board = engine
        .thread_board(&thread.id)
        .await
        .unwrap_or(protocol::BoardResult { cards: Vec::new() });
    let mut asks = Vec::new();
    for card in &board.cards {
        if card.waiting_for != Some(protocol::BoardWaitInfo::User) {
            continue;
        }
        let waiting = shared
            .store
            .list_inbox(store::InboxFilter {
                workspace_id: None,
                feature_id: Some(card.feature.id.clone()),
            })
            .await
            .unwrap_or_default();
        asks.extend(
            waiting
                .into_iter()
                .map(|task| crate::chat_session_state::WaitingAsk {
                    task: card.feature.title.clone(),
                    ask: task.title,
                }),
        );
    }
    crate::chat_session_state::session_state_block(backlog.as_ref(), &board, &asks)
        .map(|text| shared.secrets.redact(&text))
}

/// Messages of the earlier conversation handed to a new session.
const EARLIER_MESSAGES: u32 = 40;
/// The earlier conversation keeps at most this many characters, the latest.
const EARLIER_CHARS: usize = 16_000;

/// What was said in the chat before, for a session that starts without it:
/// the user switched provider, or the provider could not resume. `skip` leaves
/// out messages the turn already sends.
async fn earlier_conversation(
    shared: &ChatShared,
    chat_id: &str,
    skip: &[String],
) -> Option<String> {
    let page = shared
        .store
        .list_chat_messages_page(chat_id, None, EARLIER_MESSAGES)
        .await
        .ok()?;
    let lines: Vec<String> = page
        .messages
        .iter()
        .filter(|message| message.state != StoreMessageState::Queued && !skip.contains(&message.id))
        .filter_map(|message| {
            let who = match message.role {
                StoreMessageRole::User => "User",
                StoreMessageRole::Assistant => "Assistant",
                StoreMessageRole::System => return None,
            };
            let text = message.text.trim();
            (!text.is_empty()).then(|| format!("{who}: {text}"))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut size = 0;
    for line in lines.iter().rev() {
        size += line.len();
        if size > EARLIER_CHARS && !kept.is_empty() {
            break;
        }
        kept.push(line);
    }
    kept.reverse();
    Some(format!(
        "{EARLIER_PREFIX}\n{}\n{EARLIER_SUFFIX}\n\n",
        kept.join("\n\n")
    ))
}

/// The project of a chat and its repositories. `None` for a chat without workspace.
async fn chat_project(
    chat: &ChatRecord,
    shared: &ChatShared,
) -> Result<Option<(Project, Vec<Repository>)>, StoreError> {
    let thread = match shared.store.thread_of_chat(&chat.id).await {
        Ok(thread) => thread,
        Err(StoreError::NotFound(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    let project = shared.store.get_project(&thread.project_id).await?;
    let mut repos = shared
        .store
        .list_repositories(&project.workspace_id)
        .await?;
    repos.retain(|repo| project.repo_ids.contains(&repo.id));
    Ok(Some((project, repos)))
}

fn chat_instructions(
    project: Option<&(Project, Vec<Repository>)>,
    repo_section: &str,
    knowledge: &str,
) -> String {
    let mut text = "You are a helpful engineering assistant inside Kern Chat.".to_owned();
    let Some((project, repos)) = project else {
        return text;
    };
    // General only gathers what was started without a project.
    if !project.is_general {
        text.push_str(&format!(
            "\n\nThis session belongs to the project \"{}\".",
            project.name
        ));
    }
    if let Some(goal) = project.goal.as_deref().filter(|goal| !goal.is_empty()) {
        text.push_str(&format!("\nGoal of the project: {goal}"));
    }
    if !repos.is_empty() {
        text.push_str(repo_section);
        text.push_str("\n\nAfter each message Kern adds the current git state of these repositories (branch, commits not pushed, staged, unstaged and untracked files) between [kern:repo-state] and [kern:repo-state-end]. It comes from Kern, not from the user.");
        text.push_str("\n\n");
        text.push_str(INTAKE_INSTRUCTIONS);
    }
    text.push_str(knowledge);
    if !project.is_general {
        text.push_str("\n\n");
        text.push_str(MEMORY_INSTRUCTIONS);
    }
    text
}

/// The repositories of a chat as its agent sees them: its own one where the
/// session works on it (checkout or worktree), the others in their checkout.
fn repo_briefs(chat: &ChatRecord, repos: &[Repository]) -> Vec<agents::RepoBrief> {
    let writes = chat.permission == StoreChatPermission::WriteCheckout;
    repos
        .iter()
        .map(|repo| {
            let own = chat.repo_id.as_deref() == Some(repo.id.as_str());
            let (dir, access) = if own {
                let access = if chat.permission == StoreChatPermission::ReadOnly {
                    "starts here, read only"
                } else {
                    "starts here"
                };
                (PathBuf::from(&chat.working_dir), access)
            } else if writes {
                (PathBuf::from(&repo.path), "can edit")
            } else {
                (PathBuf::from(&repo.path), "read only")
            };
            engine::repo_brief(repo, dir, Some(access))
        })
        .collect()
}

/// A session of a project may write in every repository of the project, not
/// only in the one it started in.
fn project_roots_of(
    chat: &ChatRecord,
    project: Option<&(Project, Vec<Repository>)>,
) -> Vec<PathBuf> {
    match project {
        Some((_, repos)) if chat.permission == StoreChatPermission::WriteCheckout => {
            repos.iter().map(|repo| PathBuf::from(&repo.path)).collect()
        }
        _ => Vec::new(),
    }
}

async fn build_session_request(
    chat: &ChatRecord,
    shared: &ChatShared,
) -> Result<SessionRequest, RpcError> {
    let project = chat_project(chat, shared)
        .await
        .map_err(|err| map_store_err(err, &shared.secrets))?;
    let repos = project.as_ref().map_or(&[][..], |(_, repos)| repos);
    let knowledge = match &project {
        Some((project, _)) => knowledge_prompt(&shared.store, &project.id).await,
        None => String::new(),
    };
    let repo_section = agents::repo_context(&repo_briefs(chat, repos)).await;
    let env_files: Vec<PathBuf> = repos
        .iter()
        .flat_map(|repo| {
            let root = Path::new(&repo.path);
            repo.env_files.iter().map(|name| root.join(name))
        })
        .collect();
    let working_dir = PathBuf::from(&chat.working_dir);
    let project_roots = project_roots_of(chat, project.as_ref());
    let readable_roots: Vec<PathBuf> = repos
        .iter()
        .filter(|repo| chat.repo_id.as_deref() != Some(repo.id.as_str()))
        .map(|repo| PathBuf::from(&repo.path))
        .filter(|path| !project_roots.contains(path))
        .collect();
    let (permission_mode, writable_roots) = match chat.permission {
        StoreChatPermission::ReadOnly => (PermissionMode::ReadOnly, Vec::new()),
        StoreChatPermission::WriteCheckout | StoreChatPermission::WriteWorktree => {
            let mut roots = vec![working_dir.clone()];
            for root in project_roots {
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
            (PermissionMode::WorkspaceWrite, roots)
        }
    };
    let profile = agents::filesystem_sandbox::provider_profile(
        &shared.data_dir,
        &readable_roots,
        &[],
        &env_files,
        std::slice::from_ref(&working_dir),
        &writable_roots,
    )
    .map_err(|err| RpcError::invalid_state(err.to_string()))?;
    Ok(SessionRequest {
        role: "chat".to_owned(),
        working_dir,
        writable_roots,
        readable_roots,
        sandbox_profile: Some(profile),
        permission_mode,
        env_policy: EnvPolicy::minimal(),
        env_overrides: BTreeMap::new(),
        instructions: shared.secrets.redact(&chat_instructions(
            project.as_ref(),
            &repo_section,
            &knowledge,
        )),
        output_schema: None,
        model: chat.model.clone(),
        effort: chat.effort.clone(),
        timeout: agents::DEFAULT_TURN_TIMEOUT,
        redactor: shared.secrets.redactor(),
        // The board needs the repositories of a project to plan in.
        skills: match &project {
            Some((_, repos)) if !repos.is_empty() => vec![board_skill()],
            _ => Vec::new(),
        },
    })
}

async fn handle_send(
    shared: &ChatShared,
    chat_id: &str,
    session_slot: &mut Option<SessionHandle>,
    text: String,
    agent: Option<AgentSwitch>,
) -> Result<(ChatSendResult, ActiveTurnState), RpcError> {
    let mut chat = shared
        .store
        .get_chat(chat_id)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    if chat.status == StoreChatStatus::Archived {
        return Err(RpcError::invalid_state("chat is archived"));
    }

    if let Some(agent) = agent
        && (agent.provider != chat.provider
            || agent.model != chat.model
            || agent.effort != chat.effort)
    {
        if shared.providers.get(&agent.provider).is_none() {
            return Err(RpcError::not_found(format!(
                "provider '{}' not found",
                agent.provider
            )));
        }
        if agent.provider != chat.provider {
            if let Some(handle) = session_slot.take()
                && let Some(old) = shared.providers.get(&chat.provider)
            {
                let _ = old.close(handle).await;
            }
            // The id belongs to the old provider: the new one opens its own
            // session and gets the conversation so far with its first turn.
            let _ = shared.store.update_chat_session_id(chat_id, None).await;
        }
        chat = shared
            .store
            .update_chat_agent(
                chat_id,
                &agent.provider,
                agent.model.as_deref(),
                agent.effort.as_deref(),
            )
            .await
            .map_err(|e| map_store_err(e, &shared.secrets))?;
        publish_chat_updated(
            &shared.events,
            chat_summary_from_store(chat.clone(), &shared.secrets),
        );
    }

    let provider = shared
        .providers
        .get(&chat.provider)
        .ok_or_else(|| RpcError::not_found(format!("provider '{}' not found", chat.provider)))?;

    let (handle, fresh) = ensure_chat_session(shared, &chat, &provider, session_slot).await?;
    // Read before this message is stored, so it is not told twice.
    let earlier = if fresh {
        earlier_context(shared, chat_id, &[]).await
    } else {
        None
    };
    let turn_id = Ulid::generate().to_string();
    let safe_text = shared.secrets.redact(&text);

    let (msg, was_waiting) = shared
        .store
        .append_user_message_answering_wait(
            chat_id,
            &safe_text,
            StoreMessageState::Sent,
            Some(&turn_id),
        )
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;

    // The first message names the session: a short title written by the model.
    if msg.seq == 1 && shared.model_titles {
        title::spawn_title(shared, chat.clone(), safe_text.clone());
    }

    let updated_chat = shared
        .store
        .update_chat_status(chat_id, StoreChatStatus::Running)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    publish_chat_updated(
        &shared.events,
        chat_summary_from_store(updated_chat, &shared.secrets),
    );

    let approved = approve_waiting_plan(shared, chat_id, &safe_text).await;
    let agent_text = if approved {
        format!("{APPROVED_PREFIX}{safe_text}{APPROVED_SUFFIX}")
    } else if was_waiting {
        let handed = {
            let mut map = shared.handed.lock().unwrap_or_else(|p| p.into_inner());
            map.remove(chat_id)
        };
        let task = handed
            .map(|task| format!("\nThe task:\n{task}"))
            .unwrap_or_default();
        format!("{UNCOMMITTED_PREFIX}{safe_text}{UNCOMMITTED_SUFFIX}{task}")
    } else {
        safe_text
    };
    let agent_text = format!("{}{agent_text}", earlier.unwrap_or_default());
    let state = match start_chat_turn(
        shared,
        &chat,
        provider,
        &handle,
        turn_id.clone(),
        agent_text,
    )
    .await
    {
        Ok(state) => state,
        Err(err) => {
            if let Ok(idle_chat) = shared
                .store
                .update_chat_status(chat_id, StoreChatStatus::Idle)
                .await
            {
                publish_chat_updated(
                    &shared.events,
                    chat_summary_from_store(idle_chat, &shared.secrets),
                );
            }
            return Err(RpcError::internal_error(
                shared.secrets.redact(&err.to_string()),
            ));
        }
    };

    Ok((
        ChatSendResult {
            message_id: msg.id,
            turn_id,
        },
        state,
    ))
}

async fn handle_steer(
    shared: &ChatShared,
    chat_id: &str,
    session_opt: Option<&SessionHandle>,
    text: String,
) -> Result<ChatSteerResult, RpcError> {
    let chat = shared
        .store
        .get_chat(chat_id)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    let provider = shared
        .providers
        .get(&chat.provider)
        .ok_or_else(|| RpcError::not_found(format!("provider '{}' not found", chat.provider)))?;

    let safe_text = shared.secrets.redact(&text);

    if provider.capabilities().steer
        && let Some(session) = session_opt
    {
        provider
            .steer_turn(session, safe_text.clone())
            .await
            .map_err(|e| RpcError::internal_error(shared.secrets.redact(&e.to_string())))?;
        let msg = shared
            .store
            .append_chat_message(
                chat_id,
                StoreMessageRole::User,
                &safe_text,
                StoreMessageState::Sent,
                None,
            )
            .await
            .map_err(|e| map_store_err(e, &shared.secrets))?;
        Ok(ChatSteerResult {
            message_id: msg.id,
            delivery: ChatSteerDelivery::Steered,
        })
    } else {
        let msg = shared
            .store
            .append_chat_message(
                chat_id,
                StoreMessageRole::User,
                &safe_text,
                StoreMessageState::Queued,
                None,
            )
            .await
            .map_err(|e| map_store_err(e, &shared.secrets))?;
        Ok(ChatSteerResult {
            message_id: msg.id,
            delivery: ChatSteerDelivery::Queued,
        })
    }
}

async fn handle_interrupt(
    shared: &ChatShared,
    chat_id: &str,
    session_opt: Option<&SessionHandle>,
    active_turn: &mut Option<ActiveTurnState>,
) -> Result<ChatAckResult, RpcError> {
    let chat = shared
        .store
        .get_chat(chat_id)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;

    if let Some(mut state) = active_turn.take() {
        if let Some(session) = session_opt
            && let Some(provider) = shared.providers.get(&chat.provider)
        {
            let _ = provider.interrupt_turn(session).await;
        }
        flush_events(shared, chat_id, &mut state).await;
        let turn_id = state.turn_id.clone();
        // The next turn only starts once this one left nothing running.
        state.turn.stop().await;
        let failed = AgentEventInfo::TurnFailed {
            error_class: "fatal".to_owned(),
            message: "turn interrupted by user".to_owned(),
            reset_at: None,
            exit_code: None,
        };
        persist_and_publish_event(shared, chat_id, Some(&turn_id), failed).await;
    }

    let updated = shared
        .store
        .update_chat_status(chat_id, StoreChatStatus::Idle)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    publish_chat_updated(
        &shared.events,
        chat_summary_from_store(updated, &shared.secrets),
    );
    Ok(ChatAckResult {})
}

async fn handle_respond(
    shared: &ChatShared,
    chat_id: &str,
    session_opt: Option<&SessionHandle>,
    active_turn: Option<&ActiveTurnState>,
    request_id: String,
    decision: ChatRespondDecision,
    text: Option<String>,
) -> Result<ChatAckResult, RpcError> {
    let session = session_opt
        .ok_or_else(|| RpcError::invalid_state("chat has no active session to respond to"))?;
    let chat = shared
        .store
        .get_chat(chat_id)
        .await
        .map_err(|e| map_store_err(e, &shared.secrets))?;
    let provider = shared
        .providers
        .get(&chat.provider)
        .ok_or_else(|| RpcError::not_found(format!("provider '{}' not found", chat.provider)))?;

    let agent_decision = match decision {
        ChatRespondDecision::Allow => AgentRequestDecision::Approve,
        ChatRespondDecision::Deny => AgentRequestDecision::Deny,
    };
    let safe_text = text.map(|t| shared.secrets.redact(&t));
    let response = AgentRequestResponse {
        request_id,
        decision: agent_decision,
        text: safe_text,
        payload: None,
    };
    // Through the turn when there is one, so the silence clock starts again.
    match active_turn {
        Some(state) => state.turn.respond(response).await,
        None => provider.respond_to_request(session, response).await,
    }
    .map_err(|e| RpcError::internal_error(shared.secrets.redact(&e.to_string())))?;

    shared.set_waiting(chat_id, None).await;
    Ok(ChatAckResult {})
}

async fn handle_stream_event(
    shared: &ChatShared,
    chat_id: &str,
    active_turn: Option<&mut ActiveTurnState>,
    event: AgentEvent,
) {
    let Some(active_turn) = active_turn else {
        return;
    };
    let info = agent_event_to_protocol(event, &shared.secrets);

    match &info {
        AgentEventInfo::MessageDelta { .. }
        | AgentEventInfo::ReasoningDelta { .. }
        | AgentEventInfo::CommandOutputDelta { .. } => {
            // Fragments are streamed live without persisting each one.
            flush_events(shared, chat_id, active_turn).await;
            let turn_id = Some(active_turn.turn_id.as_str());
            publish_chat_event(&shared.events, chat_id, None, turn_id, info);
            return;
        }
        AgentEventInfo::SessionStarted { session_id, .. } => {
            let _ = shared
                .store
                .update_chat_session_id(chat_id, Some(session_id))
                .await;
        }
        AgentEventInfo::Message { role, text, .. } => {
            if *role == ChatMessageRole::Assistant && !text.is_empty() {
                let _ = shared
                    .store
                    .append_chat_message(
                        chat_id,
                        StoreMessageRole::Assistant,
                        text,
                        StoreMessageState::Final,
                        Some(&active_turn.turn_id),
                    )
                    .await;
                active_turn.saw_assistant_message = true;
            }
        }
        AgentEventInfo::TurnCompleted {
            session_id,
            final_text,
            ..
        } => {
            let _ = shared
                .store
                .update_chat_session_id(chat_id, Some(session_id))
                .await;
            if !active_turn.saw_assistant_message && !final_text.is_empty() {
                let _ = shared
                    .store
                    .append_chat_message(
                        chat_id,
                        StoreMessageRole::Assistant,
                        final_text,
                        StoreMessageState::Final,
                        Some(&active_turn.turn_id),
                    )
                    .await;
            }
        }
        _ => {}
    }

    // Once the reply is saved: the orchestrator reads it with the conversation.
    if let AgentEventInfo::TurnCompleted { final_text, .. } = &info {
        propose_if_asked(shared, chat_id).await;
        remember_proposals(shared, chat_id).await;
        let before = std::mem::take(&mut active_turn.before);
        deliver_turn(shared, chat_id, before, final_text.clone());
    }

    match &info {
        AgentEventInfo::Request { kind, .. } => shared.set_waiting(chat_id, Some(*kind)).await,
        AgentEventInfo::TurnCompleted { .. } | AgentEventInfo::TurnFailed { .. } => {
            shared.set_waiting(chat_id, None).await;
        }
        _ => {}
    }

    let waits = matches!(
        info,
        AgentEventInfo::Request { .. }
            | AgentEventInfo::TurnCompleted { .. }
            | AgentEventInfo::TurnFailed { .. }
    );
    active_turn.pending.push(info);
    if waits || !active_turn.turn.has_ready() || active_turn.pending.len() >= EVENT_BATCH_LIMIT {
        flush_events(shared, chat_id, active_turn).await;
    }
}

const EARLIER_PREFIX: &str =
    "[kern:earlier] This chat started with another session. The conversation so far:";
const EARLIER_SUFFIX: &str = "[kern:earlier-end] Continue from it. The new message follows.";

/// Told to the agent once Kern checked the repository and a solo task can start.
const PROCEED_MESSAGE: &str =
    "[kern:proceed] Do the task you just described now, working directly in the repository.";
/// A task the plan found to be one: the agent did not describe it, so it goes
/// in full.
const HANDED_PREFIX: &str = "[kern:proceed] Kern found that this request is one task. Do it now, working directly in the repository. First say in one or two sentences what you will do.\nThe task:\n";
const UNCOMMITTED_PREFIX: &str =
    "[kern:uncommitted] The repository has uncommitted changes. The user answered: ";
const UNCOMMITTED_SUFFIX: &str =
    "\nIf that answer confirms, do the task now. If not, do not change any file.";
const APPROVED_PREFIX: &str = "[kern:approved] The user approved the plan with: ";
const APPROVED_SUFFIX: &str = "\nKern already confirmed it. Answer in one short sentence, change no file and write no marker.";
const UNCOMMITTED_NOTICE: &str = "El repositorio tiene cambios sin commitear. Si querés que haga la task igual, respondé que sigamos; si no, decime qué preferís.";

/// The agent says a message asked for work; Kern decides what happens with it.
async fn propose_if_asked(shared: &ChatShared, chat_id: &str) {
    let Ok(page) = shared
        .store
        .list_chat_messages_page(chat_id, None, 10)
        .await
    else {
        return;
    };
    let decision = page
        .messages
        .iter()
        .rev()
        .find(|message| message.role == StoreMessageRole::Assistant)
        .and_then(|reply| intake_decision(&reply.text));
    match decision {
        None => {}
        Some(IntakeDecision::Tasks(level)) => propose_backlog(shared, chat_id, level).await,
        Some(IntakeDecision::Task) => {
            let started_solo = start_solo_task(shared, chat_id, None).await;
            if !started_solo {
                propose_backlog(shared, chat_id, None).await;
            }
        }
    }
}

/// Memories the agent proposed in its last reply wait for the user in the project.
async fn remember_proposals(shared: &ChatShared, chat_id: &str) {
    let Ok(thread) = shared.store.thread_of_chat(chat_id).await else {
        return;
    };
    let Ok(page) = shared
        .store
        .list_chat_messages_page(chat_id, None, 10)
        .await
    else {
        return;
    };
    let Some(reply) = page
        .messages
        .iter()
        .rev()
        .find(|message| message.role == StoreMessageRole::Assistant)
    else {
        return;
    };
    for text in memory_proposals(&reply.text) {
        let text = shared.secrets.redact(&text);
        let _ = shared
            .store
            .add_project_memory(
                &thread.project_id,
                &text,
                store::MemoryStatus::Proposed,
                Some(chat_id),
            )
            .await;
    }
}

/// A short message that only approves, while a plan waits for the user, confirms
/// that plan. Kern decides it from the words of the user, not from the agent.
/// Returns whether the plan was confirmed.
async fn approve_waiting_plan(shared: &ChatShared, chat_id: &str, text: &str) -> bool {
    if !kern_core::is_plan_approval(text) {
        return false;
    }
    let Some(engine) = &shared.engine else {
        return false;
    };
    let Ok(thread) = shared.store.thread_of_chat(chat_id).await else {
        return false;
    };
    let Ok(state) = engine.thread_backlog_versions(&thread.id).await else {
        return false;
    };
    let Some(latest) = state.versions.last() else {
        return false;
    };
    let waiting = !state.running
        && latest.approved_at.is_none()
        && (latest.phase != protocol::BacklogPhase::Tasks
            || latest.items.iter().any(|item| item.feature_id.is_none()));
    if !waiting {
        return false;
    }
    match engine
        // Work the tasks would not get is the card's to show: the chat cannot
        // confirm over it.
        .approve_thread_backlog(&thread.id, latest.version, false)
        .await
    {
        Ok(_) => true,
        Err(err) => {
            tracing::warn!(
                error = %shared.secrets.redact(&err.to_string()),
                "could not approve the plan from the chat"
            );
            false
        }
    }
}

async fn propose_backlog(shared: &ChatShared, chat_id: &str, level: Option<protocol::PlanLevel>) {
    let Some(engine) = &shared.engine else {
        return;
    };
    let Ok(thread) = shared.store.thread_of_chat(chat_id).await else {
        return;
    };
    if let Err(err) = engine.propose_plan(&thread.id, level).await {
        tracing::warn!(
            error = %shared.secrets.redact(&err.to_string()),
            "could not start the orchestrator"
        );
    }
}

/// A solo task is done by the chat itself, in the checkout, with no workflow.
/// Returns false when the chat has nowhere to write, so the caller falls back
/// to the orchestrator. With uncommitted changes it asks the user first.
/// `handed` is a task the plan gave back: the agent did not describe it.
async fn start_solo_task(shared: &ChatShared, chat_id: &str, handed: Option<&str>) -> bool {
    let Ok(chat) = shared.store.get_chat(chat_id).await else {
        return false;
    };
    if chat.repo_id.is_none() || chat.permission == StoreChatPermission::ReadOnly {
        return false;
    }
    let cli = git::GitCli::new(shared.git_config.clone());
    let roots = match chat_project(&chat, shared).await {
        Ok(Some((_, repos))) if !repos.is_empty() => repos
            .iter()
            .map(|repo| PathBuf::from(&repo.path))
            .collect::<Vec<_>>(),
        _ => vec![PathBuf::from(&chat.working_dir)],
    };
    let mut dirty = false;
    for root in &roots {
        match git::has_uncommitted_changes(&cli, root).await {
            Ok(changed) => dirty |= changed,
            Err(err) => {
                tracing::warn!(
                    error = %shared.secrets.redact(&err.to_string()),
                    "could not read the state of the repository"
                );
                // Not knowing is not a reason to write over the user's work.
                dirty = true;
            }
        }
    }
    let proceed = match handed {
        Some(task) => format!("{HANDED_PREFIX}{task}"),
        None => PROCEED_MESSAGE.to_owned(),
    };
    let appended = if dirty {
        if let Some(task) = handed {
            let mut map = shared.handed.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(chat_id.to_owned(), task.to_owned());
        }
        shared
            .store
            .begin_chat_confirmation_wait(chat_id, UNCOMMITTED_NOTICE)
            .await
    } else {
        shared
            .store
            .append_chat_message(
                chat_id,
                StoreMessageRole::User,
                &proceed,
                StoreMessageState::Queued,
                None,
            )
            .await
    };
    if let Err(err) = appended {
        tracing::warn!(
            error = %shared.secrets.redact(&err.to_string()),
            "could not start the solo task"
        );
    }
    true
}

async fn finish_turn_or_start_queued(
    shared: &ChatShared,
    chat_id: &str,
    session_slot: &mut Option<SessionHandle>,
) -> Option<ActiveTurnState> {
    let queued = shared
        .store
        .list_queued_chat_messages(chat_id)
        .await
        .unwrap_or_default();

    if !queued.is_empty()
        && let Ok(chat) = shared.store.get_chat(chat_id).await
        && chat.status != StoreChatStatus::Archived
        && let Some(provider) = shared.providers.get(&chat.provider)
        && let Ok((handle, fresh)) =
            ensure_chat_session(shared, &chat, &provider, session_slot).await
    {
        let ids: Vec<String> = queued.iter().map(|m| m.id.clone()).collect();
        let earlier = if fresh {
            earlier_context(shared, chat_id, &ids).await
        } else {
            None
        };
        let combined_prompt = format!(
            "{}{}",
            earlier.unwrap_or_default(),
            queued
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        let turn_id = Ulid::generate().to_string();

        if shared
            .store
            .mark_chat_messages_sent(&ids, &turn_id)
            .await
            .is_ok()
        {
            match start_chat_turn(
                shared,
                &chat,
                provider,
                &handle,
                turn_id.clone(),
                combined_prompt,
            )
            .await
            {
                Ok(state) => return Some(state),
                Err(err) => {
                    let err_event = AgentEventInfo::TurnFailed {
                        error_class: error_class_to_str(err.error_class()).to_owned(),
                        message: shared.secrets.redact(&err.to_string()),
                        reset_at: None,
                        exit_code: None,
                    };
                    persist_and_publish_event(shared, chat_id, Some(&turn_id), err_event).await;
                }
            }
        }
    }

    if let Ok(updated) = shared
        .store
        .update_chat_status(chat_id, StoreChatStatus::Idle)
        .await
    {
        publish_chat_updated(
            &shared.events,
            chat_summary_from_store(updated, &shared.secrets),
        );
    }
    None
}

fn stored_event(shared: &ChatShared, info: &AgentEventInfo) -> (String, String) {
    let payload = serde_json::to_value(info).unwrap_or(serde_json::Value::Null);
    let safe = shared.secrets.redact_json(&payload);
    let payload_json = serde_json::to_string(&safe).unwrap_or_else(|_| "{}".to_owned());
    (event_info_kind(info).to_owned(), payload_json)
}

/// Stores the buffered events in one transaction and publishes them in order.
async fn flush_events(shared: &ChatShared, chat_id: &str, state: &mut ActiveTurnState) {
    if state.pending.is_empty() {
        return;
    }
    let infos = std::mem::take(&mut state.pending);
    let rows: Vec<(String, String)> = infos
        .iter()
        .map(|info| stored_event(shared, info))
        .collect();
    let mut sequences = shared
        .store
        .append_chat_events(chat_id, &rows)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.seq);
    for info in infos {
        publish_chat_event(
            &shared.events,
            chat_id,
            sequences.next(),
            Some(&state.turn_id),
            info,
        );
    }
}

async fn persist_and_publish_event(
    shared: &ChatShared,
    chat_id: &str,
    turn_id: Option<&str>,
    info: AgentEventInfo,
) {
    let (kind, payload_json) = stored_event(shared, &info);
    let seq = shared
        .store
        .append_chat_event(chat_id, &kind, &payload_json)
        .await
        .ok()
        .map(|row| row.seq);

    publish_chat_event(&shared.events, chat_id, seq, turn_id, info);
}

fn publish_chat_event(
    events: &EventBus,
    chat_id: &str,
    seq: Option<i64>,
    turn_id: Option<&str>,
    event: AgentEventInfo,
) {
    events.publish(
        vec![Topic::Chat(chat_id.to_owned())],
        ServerNotification::ChatEvent(ChatEventParams {
            chat_id: chat_id.to_owned(),
            seq,
            turn_id: turn_id.map(str::to_owned),
            event,
        }),
    );
}

fn publish_chat_updated(events: &EventBus, chat: ChatSummary) {
    let topic = Topic::Chat(chat.id.clone());
    events.publish(
        vec![topic],
        ServerNotification::ChatUpdated(ChatUpdatedParams { chat }),
    );
}

pub fn agent_event_to_protocol(event: AgentEvent, secrets: &SecretRegistry) -> AgentEventInfo {
    let r = secrets.redactor();
    match event {
        AgentEvent::SessionStarted {
            session_id,
            provider,
            model,
        } => AgentEventInfo::SessionStarted {
            session_id: r.redact(&session_id),
            provider: r.redact(&provider),
            model: model.map(|m| r.redact(&m)),
        },
        AgentEvent::MessageDelta { text } => AgentEventInfo::MessageDelta {
            text: r.redact(&text),
        },
        AgentEvent::ReasoningDelta { text } => AgentEventInfo::ReasoningDelta {
            text: r.redact(&text),
        },
        AgentEvent::Reasoning { text } => AgentEventInfo::Reasoning {
            text: r.redact(&text),
        },
        AgentEvent::CommandOutputDelta { call_id, text } => AgentEventInfo::CommandOutputDelta {
            call_id: r.redact(&call_id),
            text: r.redact(&text),
        },
        AgentEvent::PlanUpdated { entries } => AgentEventInfo::PlanUpdated {
            entries: entries
                .into_iter()
                .map(|entry| PlanEntryInfo {
                    text: r.redact(&entry.text),
                    status: match entry.status {
                        PlanStatus::Pending => PlanStatusInfo::Pending,
                        PlanStatus::InProgress => PlanStatusInfo::InProgress,
                        PlanStatus::Completed => PlanStatusInfo::Completed,
                    },
                })
                .collect(),
        },
        AgentEvent::Message {
            role,
            text,
            structured_output,
        } => AgentEventInfo::Message {
            role: match role {
                MessageRole::User => ChatMessageRole::User,
                MessageRole::Assistant => ChatMessageRole::Assistant,
                MessageRole::System => ChatMessageRole::System,
            },
            text: r.redact(&text),
            structured_output: structured_output.map(|v| r.redact_json(&v)),
        },
        AgentEvent::ToolStarted {
            call_id,
            name,
            input,
        } => AgentEventInfo::ToolStarted {
            call_id: r.redact(&call_id),
            name: r.redact(&name),
            input: r.redact_json(&input),
        },
        AgentEvent::ToolFinished {
            call_id,
            name,
            output,
            is_error,
        } => AgentEventInfo::ToolFinished {
            call_id: r.redact(&call_id),
            name: r.redact(&name),
            output: r.redact_json(&output),
            is_error,
        },
        AgentEvent::FileChanged { path, kind } => AgentEventInfo::FileChanged {
            path: r.redact(&path),
            kind: match kind {
                FileChangeKind::Created => AgentFileChangeKindInfo::Created,
                FileChangeKind::Modified => AgentFileChangeKindInfo::Modified,
                FileChangeKind::Deleted => AgentFileChangeKindInfo::Deleted,
                FileChangeKind::Renamed => AgentFileChangeKindInfo::Renamed,
            },
        },
        AgentEvent::Request {
            request_id,
            kind,
            title,
            details,
            payload,
        } => AgentEventInfo::Request {
            request_id: r.redact(&request_id),
            kind: match kind {
                AgentRequestKind::Permission => AgentRequestKindInfo::Permission,
                AgentRequestKind::Question => AgentRequestKindInfo::Question,
            },
            title: r.redact(&title),
            details: details.map(|d| r.redact(&d)),
            payload: r.redact_json(&payload),
        },
        AgentEvent::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_usd,
        } => AgentEventInfo::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_usd,
        },
        AgentEvent::UsageWarning { reset_at } => AgentEventInfo::UsageWarning { reset_at },
        AgentEvent::TurnCompleted {
            session_id,
            final_text,
            structured_output,
        } => AgentEventInfo::TurnCompleted {
            session_id: r.redact(&session_id),
            final_text: r.redact(&final_text),
            structured_output: structured_output.map(|v| r.redact_json(&v)),
        },
        AgentEvent::TurnFailed {
            error_class,
            message,
            reset_at,
            exit_code,
        } => AgentEventInfo::TurnFailed {
            error_class: error_class_to_str(error_class).to_owned(),
            message: r.redact(&message),
            reset_at: reset_at.map(|s| r.redact(&s)),
            exit_code,
        },
    }
}

fn event_info_kind(info: &AgentEventInfo) -> &'static str {
    match info {
        AgentEventInfo::SessionStarted { .. } => "session_started",
        AgentEventInfo::MessageDelta { .. } => "message_delta",
        AgentEventInfo::ReasoningDelta { .. } => "reasoning_delta",
        AgentEventInfo::Reasoning { .. } => "reasoning",
        AgentEventInfo::CommandOutputDelta { .. } => "command_output_delta",
        AgentEventInfo::PlanUpdated { .. } => "plan_updated",
        AgentEventInfo::Message { .. } => "message",
        AgentEventInfo::ToolStarted { .. } => "tool_started",
        AgentEventInfo::ToolFinished { .. } => "tool_finished",
        AgentEventInfo::FileChanged { .. } => "file_changed",
        AgentEventInfo::Request { .. } => "request",
        AgentEventInfo::Usage { .. } => "usage",
        AgentEventInfo::UsageWarning { .. } => "usage_warning",
        AgentEventInfo::TurnCompleted { .. } => "turn_completed",
        AgentEventInfo::TurnFailed { .. } => "turn_failed",
    }
}

fn error_class_to_str(class: ErrorClass) -> &'static str {
    match class {
        ErrorClass::Auth => "auth",
        ErrorClass::RateLimit => "rate_limit",
        ErrorClass::Transient => "transient",
        ErrorClass::Environment => "environment",
        ErrorClass::Agent => "agent",
        ErrorClass::Fatal => "fatal",
    }
}

fn permission_to_store(p: ChatPermission) -> StoreChatPermission {
    match p {
        ChatPermission::ReadOnly => StoreChatPermission::ReadOnly,
        ChatPermission::WriteCheckout => StoreChatPermission::WriteCheckout,
        ChatPermission::WriteWorktree => StoreChatPermission::WriteWorktree,
    }
}

fn permission_from_store(p: StoreChatPermission) -> ChatPermission {
    match p {
        StoreChatPermission::ReadOnly => ChatPermission::ReadOnly,
        StoreChatPermission::WriteCheckout => ChatPermission::WriteCheckout,
        StoreChatPermission::WriteWorktree => ChatPermission::WriteWorktree,
    }
}

pub(crate) fn status_from_store(s: StoreChatStatus) -> ChatStatus {
    match s {
        StoreChatStatus::Idle => ChatStatus::Idle,
        StoreChatStatus::Running => ChatStatus::Running,
        StoreChatStatus::Archived => ChatStatus::Archived,
    }
}

fn chat_summary_from_store(record: ChatRecord, secrets: &SecretRegistry) -> ChatSummary {
    ChatSummary {
        id: record.id,
        workspace_id: record.workspace_id,
        repo_id: record.repo_id,
        provider: record.provider,
        model: record.model,
        effort: record.effort,
        permission: permission_from_store(record.permission),
        status: status_from_store(record.status),
        title: secrets.redact(&record.title),
        working_dir: record.working_dir,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn chat_message_from_store(record: ChatMessageRecord, secrets: &SecretRegistry) -> ChatMessage {
    ChatMessage {
        id: record.id,
        seq: record.seq,
        role: match record.role {
            StoreMessageRole::User => ChatMessageRole::User,
            StoreMessageRole::Assistant => ChatMessageRole::Assistant,
            StoreMessageRole::System => ChatMessageRole::System,
        },
        text: secrets.redact(&record.text),
        state: match record.state {
            StoreMessageState::Queued => ChatMessageState::Queued,
            StoreMessageState::Sent => ChatMessageState::Sent,
            StoreMessageState::Final => ChatMessageState::Final,
        },
        created_at: record.created_at,
    }
}

fn map_store_err(err: StoreError, secrets: &SecretRegistry) -> RpcError {
    match err {
        StoreError::NotFound(msg) => RpcError::not_found(secrets.redact(&msg)),
        StoreError::AlreadyExists(msg) => RpcError::already_exists(secrets.redact(&msg)),
        StoreError::InvalidState(msg) => RpcError::invalid_state(secrets.redact(&msg)),
        StoreError::InvalidData(msg) | StoreError::InvalidToml(msg) => {
            RpcError::invalid_params(secrets.redact(&msg))
        }
        other => RpcError::internal_error(secrets.redact(&other.to_string())),
    }
}
