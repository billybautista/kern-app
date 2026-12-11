//! Repository for `chats`, `chat_messages` and `chat_events` (migration 0004).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::threads::add_chat_thread_tx;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatPermission {
    ReadOnly,
    WriteCheckout,
    WriteWorktree,
}

impl ChatPermission {
    pub const fn as_str(self) -> &'static str {
        match self {
            ChatPermission::ReadOnly => "read_only",
            ChatPermission::WriteCheckout => "write_checkout",
            ChatPermission::WriteWorktree => "write_worktree",
        }
    }
}

impl fmt::Display for ChatPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ChatPermission {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "read_only" => Ok(ChatPermission::ReadOnly),
            "write_checkout" => Ok(ChatPermission::WriteCheckout),
            "write_worktree" => Ok(ChatPermission::WriteWorktree),
            other => Err(StoreError::InvalidData(format!(
                "unknown chat permission: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatStatus {
    Idle,
    Running,
    Archived,
}

impl ChatStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            ChatStatus::Idle => "idle",
            ChatStatus::Running => "running",
            ChatStatus::Archived => "archived",
        }
    }
}

impl FromStr for ChatStatus {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "idle" => Ok(ChatStatus::Idle),
            "running" => Ok(ChatStatus::Running),
            "archived" => Ok(ChatStatus::Archived),
            other => Err(StoreError::InvalidData(format!(
                "unknown chat status: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageRole {
    User,
    Assistant,
    System,
}

impl ChatMessageRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            ChatMessageRole::User => "user",
            ChatMessageRole::Assistant => "assistant",
            ChatMessageRole::System => "system",
        }
    }
}

impl FromStr for ChatMessageRole {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "user" => Ok(ChatMessageRole::User),
            "assistant" => Ok(ChatMessageRole::Assistant),
            "system" => Ok(ChatMessageRole::System),
            other => Err(StoreError::InvalidData(format!(
                "unknown chat message role: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageState {
    Queued,
    Sent,
    Final,
}

impl ChatMessageState {
    pub const fn as_str(self) -> &'static str {
        match self {
            ChatMessageState::Queued => "queued",
            ChatMessageState::Sent => "sent",
            ChatMessageState::Final => "final",
        }
    }
}

impl FromStr for ChatMessageState {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "queued" => Ok(ChatMessageState::Queued),
            "sent" => Ok(ChatMessageState::Sent),
            "final" => Ok(ChatMessageState::Final),
            other => Err(StoreError::InvalidData(format!(
                "unknown chat message state: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRecord {
    pub id: String,
    pub workspace_id: Option<String>,
    pub repo_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission: ChatPermission,
    pub title: String,
    pub working_dir: String,
    pub worktree_branch: Option<String>,
    pub session_id: Option<String>,
    pub status: ChatStatus,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChat {
    pub id: Option<String>,
    pub workspace_id: Option<String>,
    pub repo_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission: ChatPermission,
    pub title: String,
    pub working_dir: String,
    pub worktree_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessageRecord {
    pub id: String,
    pub chat_id: String,
    pub seq: i64,
    pub role: ChatMessageRole,
    pub text: String,
    pub state: ChatMessageState,
    pub turn_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEventRecord {
    pub id: String,
    pub chat_id: String,
    pub seq: i64,
    pub kind: String,
    pub payload_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessagePage {
    pub messages: Vec<ChatMessageRecord>,
    pub next_before_seq: Option<i64>,
}

#[derive(Debug, FromRow)]
struct ChatRow {
    id: String,
    workspace_id: Option<String>,
    repo_id: Option<String>,
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    permission: String,
    title: String,
    working_dir: String,
    worktree_branch: Option<String>,
    session_id: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
    archived_at: Option<String>,
}

impl TryFrom<ChatRow> for ChatRecord {
    type Error = StoreError;

    fn try_from(row: ChatRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            workspace_id: row.workspace_id,
            repo_id: row.repo_id,
            provider: row.provider,
            model: row.model,
            effort: row.effort,
            permission: ChatPermission::from_str(&row.permission)?,
            title: row.title,
            working_dir: row.working_dir,
            worktree_branch: row.worktree_branch,
            session_id: row.session_id,
            status: ChatStatus::from_str(&row.status)?,
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        })
    }
}

#[derive(Debug, FromRow)]
struct ChatMessageRow {
    id: String,
    chat_id: String,
    seq: i64,
    role: String,
    text: String,
    state: String,
    turn_id: Option<String>,
    created_at: String,
}

impl TryFrom<ChatMessageRow> for ChatMessageRecord {
    type Error = StoreError;

    fn try_from(row: ChatMessageRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            chat_id: row.chat_id,
            seq: row.seq,
            role: ChatMessageRole::from_str(&row.role)?,
            text: row.text,
            state: ChatMessageState::from_str(&row.state)?,
            turn_id: row.turn_id,
            created_at: row.created_at,
        })
    }
}

#[derive(Debug, FromRow)]
struct ChatEventRow {
    id: String,
    chat_id: String,
    seq: i64,
    kind: String,
    payload_json: String,
    created_at: String,
}

impl From<ChatEventRow> for ChatEventRecord {
    fn from(row: ChatEventRow) -> Self {
        Self {
            id: row.id,
            chat_id: row.chat_id,
            seq: row.seq,
            kind: row.kind,
            payload_json: row.payload_json,
            created_at: row.created_at,
        }
    }
}

impl Store {
    /// Creates a chat with its thread in the General project of the workspace.
    pub async fn create_chat(&self, input: NewChat) -> Result<ChatRecord, StoreError> {
        self.create_chat_in_project(input, None).await
    }

    /// Creates a chat with its thread in `project_id`, or in General.
    pub async fn create_chat_in_project(
        &self,
        input: NewChat,
        project_id: Option<&str>,
    ) -> Result<ChatRecord, StoreError> {
        let id = input.id.unwrap_or_else(new_ulid);
        let now = now_rfc3339();
        let mut tx = self.begin_write().await?;
        sqlx::query(
            "INSERT INTO chats (
                id, workspace_id, repo_id, provider, model, effort, permission, title,
                working_dir, worktree_branch, session_id, status,
                created_at, updated_at, archived_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 'idle', ?, ?, NULL)",
        )
        .bind(&id)
        .bind(&input.workspace_id)
        .bind(&input.repo_id)
        .bind(&input.provider)
        .bind(&input.model)
        .bind(&input.effort)
        .bind(input.permission.as_str())
        .bind(&input.title)
        .bind(&input.working_dir)
        .bind(&input.worktree_branch)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO chat_providers (chat_id, provider, first_used_at) VALUES (?, ?, ?)",
        )
        .bind(&id)
        .bind(&input.provider)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        add_chat_thread_tx(
            &mut tx,
            &id,
            input.workspace_id.as_deref(),
            project_id,
            &now,
        )
        .await?;
        tx.commit().await?;

        self.get_chat(&id).await
    }

    pub async fn get_chat(&self, chat_id: &str) -> Result<ChatRecord, StoreError> {
        let row = sqlx::query_as::<_, ChatRow>(
            "SELECT id, workspace_id, repo_id, provider, model, effort, permission, title,
                    working_dir, worktree_branch, session_id, status,
                    created_at, updated_at, archived_at
             FROM chats
             WHERE id = ?",
        )
        .bind(chat_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("chat {chat_id}")))?;

        ChatRecord::try_from(row)
    }

    pub async fn list_chats(
        &self,
        workspace_id: Option<&str>,
        include_archived: bool,
    ) -> Result<Vec<ChatRecord>, StoreError> {
        let rows =
            match (workspace_id, include_archived) {
                (Some(ws), true) => sqlx::query_as::<_, ChatRow>(
                    "SELECT id, workspace_id, repo_id, provider, model, effort, permission, title,
                            working_dir, worktree_branch, session_id, status,
                            created_at, updated_at, archived_at
                     FROM chats
                     WHERE workspace_id = ?
                     ORDER BY updated_at DESC, id DESC",
                )
                .bind(ws)
                .fetch_all(self.pool())
                .await?,
                (Some(ws), false) => sqlx::query_as::<_, ChatRow>(
                    "SELECT id, workspace_id, repo_id, provider, model, effort, permission, title,
                            working_dir, worktree_branch, session_id, status,
                            created_at, updated_at, archived_at
                     FROM chats
                     WHERE workspace_id = ? AND status != 'archived'
                     ORDER BY updated_at DESC, id DESC",
                )
                .bind(ws)
                .fetch_all(self.pool())
                .await?,
                (None, true) => sqlx::query_as::<_, ChatRow>(
                    "SELECT id, workspace_id, repo_id, provider, model, effort, permission, title,
                            working_dir, worktree_branch, session_id, status,
                            created_at, updated_at, archived_at
                     FROM chats
                     ORDER BY updated_at DESC, id DESC",
                )
                .fetch_all(self.pool())
                .await?,
                (None, false) => sqlx::query_as::<_, ChatRow>(
                    "SELECT id, workspace_id, repo_id, provider, model, effort, permission, title,
                            working_dir, worktree_branch, session_id, status,
                            created_at, updated_at, archived_at
                     FROM chats
                     WHERE status != 'archived'
                     ORDER BY updated_at DESC, id DESC",
                )
                .fetch_all(self.pool())
                .await?,
            };

        rows.into_iter().map(ChatRecord::try_from).collect()
    }

    pub async fn update_chat_status(
        &self,
        chat_id: &str,
        status: ChatStatus,
    ) -> Result<ChatRecord, StoreError> {
        let now = now_rfc3339();
        let archived_at = if status == ChatStatus::Archived {
            Some(now.clone())
        } else {
            None
        };
        let res = sqlx::query(
            "UPDATE chats
             SET status = ?, updated_at = ?, archived_at = COALESCE(?, archived_at)
             WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(&now)
        .bind(&archived_at)
        .bind(chat_id)
        .execute(self.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!("chat {chat_id}")));
        }
        self.get_chat(chat_id).await
    }

    /// Changes the agent of a chat. A different provider cannot resume the old
    /// session, so `session_id` is cleared in the same statement.
    pub async fn update_chat_agent(
        &self,
        chat_id: &str,
        provider: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<ChatRecord, StoreError> {
        let now = now_rfc3339();
        let mut tx = self.begin_write().await?;
        sqlx::query(
            "UPDATE chats SET
                session_id = CASE WHEN provider = ? THEN session_id ELSE NULL END,
                provider = ?, model = ?, effort = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(provider)
        .bind(provider)
        .bind(model)
        .bind(effort)
        .bind(&now)
        .bind(chat_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO chat_providers (chat_id, provider, first_used_at)
             VALUES (?, ?, ?)",
        )
        .bind(chat_id)
        .bind(provider)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.get_chat(chat_id).await
    }

    /// Renames a chat. The order of the lists does not change: only the title.
    pub async fn update_chat_title(
        &self,
        chat_id: &str,
        title: &str,
    ) -> Result<ChatRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("UPDATE chats SET title = ? WHERE id = ?")
            .bind(title)
            .bind(chat_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.get_chat(chat_id).await
    }

    /// Providers a chat has run with, the first one used first.
    pub async fn list_chat_providers(&self, chat_id: &str) -> Result<Vec<String>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT provider FROM chat_providers WHERE chat_id = ?
             ORDER BY first_used_at, rowid",
        )
        .bind(chat_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(|(provider,)| provider).collect())
    }

    pub async fn update_chat_session_id(
        &self,
        chat_id: &str,
        session_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let now = now_rfc3339();
        sqlx::query("UPDATE chats SET session_id = ?, updated_at = ? WHERE id = ?")
            .bind(session_id)
            .bind(&now)
            .bind(chat_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Recovers chats that were left in `running` status before an abrupt restart,
    /// switching them back to `idle` and appending a `turn_failed` interruption event.
    pub async fn recover_running_chats(&self) -> Result<Vec<String>, StoreError> {
        let mut tx = self.begin_write().await?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM chats WHERE status = 'running' ORDER BY id ASC")
                .fetch_all(&mut *tx)
                .await?;
        let now = now_rfc3339();
        for chat_id in &ids {
            sqlx::query("UPDATE chats SET status = 'idle', updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(chat_id)
                .execute(&mut *tx)
                .await?;

            let next_seq: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_events WHERE chat_id = ?",
            )
            .bind(chat_id)
            .fetch_one(&mut *tx)
            .await?;
            let payload = serde_json::json!({
                "type": "turn_failed",
                "error_class": "fatal",
                "message": "daemon restarted while turn was running"
            })
            .to_string();
            sqlx::query(
                "INSERT INTO chat_events (id, chat_id, seq, kind, payload_json, created_at)
                 VALUES (?, ?, ?, 'turn_failed', ?, ?)",
            )
            .bind(new_ulid())
            .bind(chat_id)
            .bind(next_seq)
            .bind(&payload)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(ids)
    }

    pub async fn append_chat_message(
        &self,
        chat_id: &str,
        role: ChatMessageRole,
        text: &str,
        state: ChatMessageState,
        turn_id: Option<&str>,
    ) -> Result<ChatMessageRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let record = append_chat_message_tx(&mut tx, chat_id, role, text, state, turn_id).await?;
        tx.commit().await?;
        Ok(record)
    }

    /// Returns a page of chat messages in ascending `seq` order, with `next_before_seq`
    /// set when older messages exist before the first message of the page.
    pub async fn list_chat_messages_page(
        &self,
        chat_id: &str,
        before_seq: Option<i64>,
        limit: u32,
    ) -> Result<ChatMessagePage, StoreError> {
        let effective_limit = i64::from(limit.clamp(1, 200));
        let fetch_limit = effective_limit + 1;

        let mut rows = match before_seq {
            Some(before) => {
                sqlx::query_as::<_, ChatMessageRow>(
                    "SELECT id, chat_id, seq, role, text, state, turn_id, created_at
                     FROM chat_messages
                     WHERE chat_id = ? AND seq < ?
                     ORDER BY seq DESC
                     LIMIT ?",
                )
                .bind(chat_id)
                .bind(before)
                .bind(fetch_limit)
                .fetch_all(self.pool())
                .await?
            }
            None => {
                sqlx::query_as::<_, ChatMessageRow>(
                    "SELECT id, chat_id, seq, role, text, state, turn_id, created_at
                     FROM chat_messages
                     WHERE chat_id = ?
                     ORDER BY seq DESC
                     LIMIT ?",
                )
                .bind(chat_id)
                .bind(fetch_limit)
                .fetch_all(self.pool())
                .await?
            }
        };

        let has_more = i64::try_from(rows.len()).unwrap_or(0) > effective_limit;
        if has_more {
            rows.truncate(usize::try_from(effective_limit).unwrap_or(50));
        }
        rows.reverse();

        let messages: Vec<ChatMessageRecord> = rows
            .into_iter()
            .map(ChatMessageRecord::try_from)
            .collect::<Result<_, _>>()?;

        let next_before_seq = if has_more {
            messages.first().map(|m| m.seq)
        } else {
            None
        };

        Ok(ChatMessagePage {
            messages,
            next_before_seq,
        })
    }

    /// Lists all messages currently in `queued` state for `chat_id`, in ascending `seq` order.
    pub async fn list_queued_chat_messages(
        &self,
        chat_id: &str,
    ) -> Result<Vec<ChatMessageRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ChatMessageRow>(
            "SELECT id, chat_id, seq, role, text, state, turn_id, created_at
             FROM chat_messages
             WHERE chat_id = ? AND state = 'queued'
             ORDER BY seq ASC",
        )
        .bind(chat_id)
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(ChatMessageRecord::try_from).collect()
    }

    /// Marks the given message IDs as `sent` and associates them with `turn_id`.
    pub async fn mark_chat_messages_sent(
        &self,
        message_ids: &[String],
        turn_id: &str,
    ) -> Result<(), StoreError> {
        if message_ids.is_empty() {
            return Ok(());
        }
        let mut tx = self.begin_write().await?;
        for id in message_ids {
            sqlx::query("UPDATE chat_messages SET state = 'sent', turn_id = ? WHERE id = ?")
                .bind(turn_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn append_chat_event(
        &self,
        chat_id: &str,
        kind: &str,
        payload_json: &str,
    ) -> Result<ChatEventRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let next_seq: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_events WHERE chat_id = ?",
        )
        .bind(chat_id)
        .fetch_one(&mut *tx)
        .await?;
        let id = new_ulid();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO chat_events (id, chat_id, seq, kind, payload_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(chat_id)
        .bind(next_seq)
        .bind(kind)
        .bind(payload_json)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(ChatEventRecord {
            id,
            chat_id: chat_id.to_owned(),
            seq: next_seq,
            kind: kind.to_owned(),
            payload_json: payload_json.to_owned(),
            created_at: now,
        })
    }

    /// Appends `(kind, payload_json)` events in one transaction, in the given order.
    pub async fn append_chat_events(
        &self,
        chat_id: &str,
        events: &[(String, String)],
    ) -> Result<Vec<ChatEventRecord>, StoreError> {
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_write().await?;
        let mut seq: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM chat_events WHERE chat_id = ?")
                .bind(chat_id)
                .fetch_one(&mut *tx)
                .await?;
        let now = now_rfc3339();
        let mut records = Vec::with_capacity(events.len());
        for (kind, payload_json) in events {
            seq += 1;
            let id = new_ulid();
            sqlx::query(
                "INSERT INTO chat_events (id, chat_id, seq, kind, payload_json, created_at)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(chat_id)
            .bind(seq)
            .bind(kind)
            .bind(payload_json)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            records.push(ChatEventRecord {
                id,
                chat_id: chat_id.to_owned(),
                seq,
                kind: kind.clone(),
                payload_json: payload_json.clone(),
                created_at: now.clone(),
            });
        }
        tx.commit().await?;
        Ok(records)
    }

    pub async fn list_chat_events(
        &self,
        chat_id: &str,
    ) -> Result<Vec<ChatEventRecord>, StoreError> {
        let rows = sqlx::query_as::<_, ChatEventRow>(
            "SELECT id, chat_id, seq, kind, payload_json, created_at
             FROM chat_events
             WHERE chat_id = ?
             ORDER BY seq ASC",
        )
        .bind(chat_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(ChatEventRecord::from).collect())
    }
}

/// Appends a message inside a transaction the caller owns.
pub(crate) async fn append_chat_message_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    chat_id: &str,
    role: ChatMessageRole,
    text: &str,
    state: ChatMessageState,
    turn_id: Option<&str>,
) -> Result<ChatMessageRecord, StoreError> {
    let next_seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM chat_messages WHERE chat_id = ?")
            .bind(chat_id)
            .fetch_one(&mut **tx)
            .await?;
    let id = new_ulid();
    let now = now_rfc3339();

    sqlx::query(
        "INSERT INTO chat_messages (id, chat_id, seq, role, text, state, turn_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(chat_id)
    .bind(next_seq)
    .bind(role.as_str())
    .bind(text)
    .bind(state.as_str())
    .bind(turn_id)
    .bind(&now)
    .execute(&mut **tx)
    .await?;

    sqlx::query("UPDATE chats SET updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(chat_id)
        .execute(&mut **tx)
        .await?;

    Ok(ChatMessageRecord {
        id,
        chat_id: chat_id.to_owned(),
        seq: next_seq,
        role,
        text: text.to_owned(),
        state,
        turn_id: turn_id.map(str::to_owned),
        created_at: now,
    })
}
