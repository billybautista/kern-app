//! Threads of a project (migrations 0015 and 0017): a conversation and its tasks.
//!
//! The user sees a thread as a session.

use sqlx::{FromRow, Sqlite, Transaction};

use crate::db::{Store, new_ulid};
use crate::error::StoreError;
use crate::projects::{Project, general_project_tx, project_tx};

/// Longest conversation handed to a task. The most recent messages win.
const MAX_TASK_CONTEXT_CHARS: usize = 40_000;
const OMITTED_MESSAGES: &str = "[Earlier messages omitted]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub project_id: String,
    pub workspace_id: String,
    /// The title of the chat, or of the first task when there is no chat.
    pub title: String,
    pub chat_id: Option<String>,
    /// Its tasks, in the order they were created.
    pub feature_ids: Vec<String>,
    /// The chat is archived and there is no task to follow.
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(FromRow)]
struct ThreadRow {
    id: String,
    project_id: String,
    workspace_id: String,
    title: String,
    chat_id: Option<String>,
    feature_ids_json: String,
    archived: bool,
    created_at: String,
    updated_at: String,
}

impl TryFrom<ThreadRow> for Thread {
    type Error = StoreError;

    fn try_from(row: ThreadRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            project_id: row.project_id,
            workspace_id: row.workspace_id,
            title: row.title,
            chat_id: row.chat_id,
            feature_ids: serde_json::from_str(&row.feature_ids_json)?,
            archived: row.archived,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

/// Where a new task goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskTarget<'a> {
    /// A new thread in the General project of the workspace.
    Workspace(&'a str),
    /// A new thread in the project.
    Project(&'a str),
    /// An existing thread, after its other tasks. Its conversation goes to the task.
    Thread(&'a str),
}

macro_rules! select_threads {
    ($tail:literal) => {
        concat!(
            "SELECT t.id, t.project_id, p.workspace_id,
                    COALESCE(c.title, (SELECT f.title FROM thread_tasks tt
                                       JOIN features f ON f.id = tt.feature_id
                                       WHERE tt.thread_id = t.id
                                       ORDER BY tt.position LIMIT 1), '') AS title,
                    t.chat_id,
                    (SELECT json_group_array(feature_id)
                     FROM (SELECT tt.feature_id FROM thread_tasks tt
                           WHERE tt.thread_id = t.id ORDER BY tt.position)) AS feature_ids_json,
                    (c.status = 'archived' AND NOT EXISTS (
                        SELECT 1 FROM thread_tasks tt WHERE tt.thread_id = t.id)) IS TRUE
                        AS archived,
                    t.created_at,
                    MAX(t.created_at, COALESCE(c.updated_at, ''),
                        COALESCE((SELECT MAX(f.updated_at) FROM thread_tasks tt
                                  JOIN features f ON f.id = tt.feature_id
                                  WHERE tt.thread_id = t.id), '')) AS updated_at
             FROM threads t
             JOIN projects p ON p.id = t.project_id
             LEFT JOIN chats c ON c.id = t.chat_id ",
            $tail
        )
    };
}

async fn thread_tx(
    tx: &mut Transaction<'_, Sqlite>,
    thread_id: &str,
) -> Result<Thread, StoreError> {
    sqlx::query_as::<_, ThreadRow>(select_threads!("WHERE t.id = ?"))
        .bind(thread_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("thread {thread_id}")))?
        .try_into()
}

async fn insert_thread_tx(
    tx: &mut Transaction<'_, Sqlite>,
    project_id: &str,
    chat_id: Option<&str>,
    now: &str,
) -> Result<String, StoreError> {
    let id = new_ulid();
    sqlx::query("INSERT INTO threads (id, project_id, chat_id, created_at) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(project_id)
        .bind(chat_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(id)
}

/// Adds a task after the others of its thread.
async fn insert_thread_task_tx(
    tx: &mut Transaction<'_, Sqlite>,
    thread_id: &str,
    feature_id: &str,
    context: Option<&str>,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO thread_tasks (feature_id, thread_id, position, context)
         VALUES (?, ?, (SELECT COALESCE(MAX(position), 0) + 1 FROM thread_tasks
                        WHERE thread_id = ?), ?)",
    )
    .bind(feature_id)
    .bind(thread_id)
    .bind(thread_id)
    .bind(context)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A chat works on its own repository, so the project of its thread must have it.
async fn check_chat_repo_tx(
    tx: &mut Transaction<'_, Sqlite>,
    chat_id: &str,
    project: &Project,
) -> Result<(), StoreError> {
    let repo_id: Option<String> = sqlx::query_scalar("SELECT repo_id FROM chats WHERE id = ?")
        .bind(chat_id)
        .fetch_one(&mut **tx)
        .await?;
    if repo_id.is_some_and(|id| !project.repo_ids.contains(&id)) {
        return Err(StoreError::InvalidData(
            "el proyecto no tiene el repositorio de este chat".to_owned(),
        ));
    }
    Ok(())
}

/// Puts a new chat in a thread of `project_id`, or of General. A chat without a
/// workspace has no thread.
pub(crate) async fn add_chat_thread_tx(
    tx: &mut Transaction<'_, Sqlite>,
    chat_id: &str,
    workspace_id: Option<&str>,
    project_id: Option<&str>,
    now: &str,
) -> Result<(), StoreError> {
    let project_id = match (project_id, workspace_id) {
        (Some(project_id), workspace_id) => {
            let project = project_tx(tx, project_id).await?;
            if workspace_id != Some(project.workspace_id.as_str()) {
                return Err(StoreError::InvalidData(
                    "el proyecto es de otro workspace".to_owned(),
                ));
            }
            check_chat_repo_tx(tx, chat_id, &project).await?;
            project.id
        }
        (None, Some(workspace_id)) => general_project_tx(tx, workspace_id, now).await?,
        (None, None) => return Ok(()),
    };
    insert_thread_tx(tx, &project_id, Some(chat_id), now).await?;
    Ok(())
}

/// The workspace a task for `target` belongs to.
pub(crate) async fn task_workspace_tx(
    tx: &mut Transaction<'_, Sqlite>,
    target: TaskTarget<'_>,
) -> Result<String, StoreError> {
    match target {
        TaskTarget::Workspace(workspace_id) => Ok(workspace_id.to_owned()),
        TaskTarget::Project(project_id) => Ok(project_tx(tx, project_id).await?.workspace_id),
        TaskTarget::Thread(thread_id) => Ok(thread_tx(tx, thread_id).await?.workspace_id),
    }
}

/// Links a task that was just inserted to its thread.
pub(crate) async fn attach_task_tx(
    tx: &mut Transaction<'_, Sqlite>,
    target: TaskTarget<'_>,
    feature_id: &str,
    now: &str,
) -> Result<(), StoreError> {
    match target {
        TaskTarget::Workspace(workspace_id) => {
            let project_id = general_project_tx(tx, workspace_id, now).await?;
            let thread_id = insert_thread_tx(tx, &project_id, None, now).await?;
            insert_thread_task_tx(tx, &thread_id, feature_id, None).await
        }
        TaskTarget::Project(project_id) => {
            let thread_id = insert_thread_tx(tx, project_id, None, now).await?;
            insert_thread_task_tx(tx, &thread_id, feature_id, None).await
        }
        TaskTarget::Thread(thread_id) => {
            let messages: Vec<(String, String)> = sqlx::query_as(
                "SELECT m.role, m.text FROM chat_messages m
                 JOIN threads t ON t.chat_id = m.chat_id
                 WHERE t.id = ? AND m.state != 'queued' AND m.role IN ('user', 'assistant')
                 ORDER BY m.seq ASC",
            )
            .bind(thread_id)
            .fetch_all(&mut **tx)
            .await?;
            let context = conversation_text(&messages);
            insert_thread_task_tx(tx, thread_id, feature_id, context.as_deref()).await
        }
    }
}

/// The conversation as text, without its oldest messages when it is too long.
fn conversation_text(messages: &[(String, String)]) -> Option<String> {
    let mut kept = Vec::new();
    let mut used = 0usize;
    for (role, text) in messages.iter().rev() {
        let speaker = if role == "user" { "User" } else { "Agent" };
        let entry = format!("{speaker}: {}", text.trim());
        let size = entry.chars().count();
        if used + size > MAX_TASK_CONTEXT_CHARS {
            // A single huge message still leaves its end, where the request usually is.
            if kept.is_empty() {
                let skip = size - MAX_TASK_CONTEXT_CHARS;
                kept.push(entry.chars().skip(skip).collect());
            }
            kept.push(OMITTED_MESSAGES.to_owned());
            break;
        }
        used += size;
        kept.push(entry);
    }
    kept.reverse();
    (!kept.is_empty()).then(|| kept.join("\n\n"))
}

impl Store {
    pub async fn get_thread(&self, thread_id: &str) -> Result<Thread, StoreError> {
        sqlx::query_as::<_, ThreadRow>(select_threads!("WHERE t.id = ?"))
            .bind(thread_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("thread {thread_id}")))?
            .try_into()
    }

    /// What was said in the session, without its oldest messages when it is too long.
    pub async fn thread_conversation(&self, thread_id: &str) -> Result<Option<String>, StoreError> {
        let messages: Vec<(String, String)> = sqlx::query_as(
            "SELECT m.role, m.text FROM chat_messages m
             JOIN threads t ON t.chat_id = m.chat_id
             WHERE t.id = ? AND m.state != 'queued' AND m.role IN ('user', 'assistant')
             ORDER BY m.seq ASC",
        )
        .bind(thread_id)
        .fetch_all(self.pool())
        .await?;
        Ok(conversation_text(&messages))
    }

    pub async fn thread_of_chat(&self, chat_id: &str) -> Result<Thread, StoreError> {
        sqlx::query_as::<_, ThreadRow>(select_threads!("WHERE t.chat_id = ?"))
            .bind(chat_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("thread of chat {chat_id}")))?
            .try_into()
    }

    pub async fn thread_of_feature(&self, feature_id: &str) -> Result<Thread, StoreError> {
        sqlx::query_as::<_, ThreadRow>(select_threads!(
            "WHERE t.id = (SELECT thread_id FROM thread_tasks WHERE feature_id = ?)"
        ))
        .bind(feature_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("thread of feature {feature_id}")))?
        .try_into()
    }

    /// The threads of a project, the most recently used first.
    pub async fn list_threads(
        &self,
        project_id: &str,
        include_archived: bool,
    ) -> Result<Vec<Thread>, StoreError> {
        let rows = sqlx::query_as::<_, ThreadRow>(select_threads!(
            "WHERE t.project_id = ? ORDER BY updated_at DESC, t.id DESC"
        ))
        .bind(project_id)
        .fetch_all(self.pool())
        .await?;
        let mut threads = rows
            .into_iter()
            .map(Thread::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        threads.retain(|thread| include_archived || !thread.archived);
        Ok(threads)
    }

    /// Moves a thread to another project of its workspace while none of its tasks started.
    pub async fn move_thread(
        &self,
        thread_id: &str,
        project_id: &str,
    ) -> Result<Thread, StoreError> {
        let mut tx = self.begin_write().await?;
        let thread = thread_tx(&mut tx, thread_id).await?;
        let project = project_tx(&mut tx, project_id).await?;
        if project.workspace_id != thread.workspace_id {
            return Err(StoreError::InvalidData(
                "el proyecto es de otro workspace".to_owned(),
            ));
        }
        let started: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM thread_tasks tt JOIN features f ON f.id = tt.feature_id
                            WHERE tt.thread_id = ? AND f.workflow_started_at IS NOT NULL)",
        )
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await?;
        if started {
            return Err(StoreError::InvalidState(
                "la sesión tiene una task empezada: no se puede mover de proyecto".to_owned(),
            ));
        }
        if let Some(chat_id) = &thread.chat_id {
            check_chat_repo_tx(&mut tx, chat_id, &project).await?;
        }
        sqlx::query("UPDATE threads SET project_id = ? WHERE id = ?")
            .bind(project_id)
            .bind(thread_id)
            .execute(&mut *tx)
            .await?;
        let moved = thread_tx(&mut tx, thread_id).await?;
        tx.commit().await?;
        Ok(moved)
    }

    /// Whether a task of the thread is running, which keeps it from being deleted.
    pub async fn thread_has_running_task(&self, thread_id: &str) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM thread_tasks tt JOIN features f ON f.id = tt.feature_id
             WHERE tt.thread_id = ? AND f.workflow_started_at IS NOT NULL
               AND f.status NOT IN ('completed', 'failed', 'cancelled'))",
        )
        .bind(thread_id)
        .fetch_one(self.pool())
        .await?)
    }

    /// Deletes a thread for good with its conversation and its tasks. Refuses
    /// while a task is running. Returns how many tasks went with it.
    pub async fn delete_thread(&self, thread_id: &str) -> Result<u64, StoreError> {
        let mut tx = self.begin_write().await?;
        let thread = thread_tx(&mut tx, thread_id).await?;
        let running: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM thread_tasks tt JOIN features f ON f.id = tt.feature_id
             WHERE tt.thread_id = ? AND f.workflow_started_at IS NOT NULL
               AND f.status NOT IN ('completed', 'failed', 'cancelled')",
        )
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await?;
        if running > 0 {
            return Err(StoreError::InvalidState(
                "la sesión tiene tasks en curso: cancelalas o esperá a que terminen".to_owned(),
            ));
        }
        let features: Vec<String> =
            sqlx::query_scalar("SELECT feature_id FROM thread_tasks WHERE thread_id = ?")
                .bind(thread_id)
                .fetch_all(&mut *tx)
                .await?;
        for feature_id in &features {
            sqlx::query("DELETE FROM features WHERE id = ?")
                .bind(feature_id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("DELETE FROM threads WHERE id = ?")
            .bind(thread_id)
            .execute(&mut *tx)
            .await?;
        if let Some(chat_id) = &thread.chat_id {
            sqlx::query("DELETE FROM chats WHERE id = ?")
                .bind(chat_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(features.len() as u64)
    }

    /// The conversation the task was created from, if it came from one.
    pub async fn task_conversation(&self, feature_id: &str) -> Result<Option<String>, StoreError> {
        let context: Option<Option<String>> =
            sqlx::query_scalar("SELECT context FROM thread_tasks WHERE feature_id = ?")
                .bind(feature_id)
                .fetch_optional(self.pool())
                .await?;
        Ok(context.flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: &str, text: &str) -> (String, String) {
        (role.to_owned(), text.to_owned())
    }

    #[test]
    fn conversation_keeps_the_order_and_names_who_speaks() {
        let text = conversation_text(&[message("user", "hola"), message("assistant", "qué tal")]);
        assert_eq!(text.as_deref(), Some("User: hola\n\nAgent: qué tal"));
        assert_eq!(conversation_text(&[]), None);
    }

    #[test]
    fn a_long_conversation_keeps_the_latest_messages() {
        let half = "ñ".repeat(MAX_TASK_CONTEXT_CHARS / 2 + 1);
        let text = conversation_text(&[
            message("user", "lo primero"),
            message("assistant", &half),
            message("user", &format!("{half} fin")),
        ])
        .unwrap_or_default();
        assert!(text.starts_with(OMITTED_MESSAGES));
        assert!(text.ends_with("fin"));
        assert!(!text.contains("lo primero"));
    }

    #[test]
    fn one_huge_message_keeps_its_end() {
        let text = conversation_text(&[message(
            "user",
            &format!("{} fin", "ñ".repeat(MAX_TASK_CONTEXT_CHARS)),
        )])
        .unwrap_or_default();
        assert!(text.starts_with(OMITTED_MESSAGES) && text.ends_with("fin"));
    }
}
