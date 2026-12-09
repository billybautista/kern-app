//! Context, notes and memories of a project (migration 0026).

use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

/// Most characters a project keeps in its context, a note or a memory.
pub const CONTEXT_LIMIT: usize = 8_000;
pub const NOTE_LIMIT: usize = 20_000;
pub const MEMORY_LIMIT: usize = 400;
/// Most memories waiting for the user, so an agent cannot flood the list.
pub const PROPOSED_LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct ProjectNote {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub body: String,
    pub shared: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryStatus {
    Proposed,
    Accepted,
}

impl MemoryStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemory {
    pub id: String,
    pub project_id: String,
    pub text: String,
    pub status: MemoryStatus,
    pub source_chat_id: Option<String>,
    pub created_at: String,
}

#[derive(FromRow)]
struct MemoryRow {
    id: String,
    project_id: String,
    text: String,
    status: String,
    source_chat_id: Option<String>,
    created_at: String,
}

impl From<MemoryRow> for ProjectMemory {
    fn from(row: MemoryRow) -> Self {
        Self {
            id: row.id,
            project_id: row.project_id,
            text: row.text,
            status: if row.status == "accepted" {
                MemoryStatus::Accepted
            } else {
                MemoryStatus::Proposed
            },
            source_chat_id: row.source_chat_id,
            created_at: row.created_at,
        }
    }
}

fn too_long(what: &str, limit: usize) -> StoreError {
    StoreError::InvalidData(format!("{what} no puede pasar de {limit} caracteres"))
}

impl Store {
    pub async fn project_context(&self, project_id: &str) -> Result<String, StoreError> {
        let body: Option<String> =
            sqlx::query_scalar("SELECT body FROM project_context WHERE project_id = ?")
                .bind(project_id)
                .fetch_optional(self.pool())
                .await?;
        Ok(body.unwrap_or_default())
    }

    /// An empty text clears the context.
    pub async fn set_project_context(
        &self,
        project_id: &str,
        body: &str,
    ) -> Result<(), StoreError> {
        let body = body.trim();
        if body.chars().count() > CONTEXT_LIMIT {
            return Err(too_long("el contexto", CONTEXT_LIMIT));
        }
        let mut tx = self.begin_write().await?;
        crate::projects::project_tx(&mut tx, project_id).await?;
        if body.is_empty() {
            sqlx::query("DELETE FROM project_context WHERE project_id = ?")
                .bind(project_id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "INSERT INTO project_context (project_id, body, updated_at) VALUES (?, ?, ?)
                 ON CONFLICT(project_id) DO UPDATE SET body = excluded.body,
                                                       updated_at = excluded.updated_at",
            )
            .bind(project_id)
            .bind(body)
            .bind(now_rfc3339())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_project_notes(
        &self,
        project_id: &str,
    ) -> Result<Vec<ProjectNote>, StoreError> {
        Ok(sqlx::query_as::<_, ProjectNote>(
            "SELECT id, project_id, title, body, shared, created_at, updated_at
             FROM project_notes WHERE project_id = ? ORDER BY updated_at DESC, id DESC",
        )
        .bind(project_id)
        .fetch_all(self.pool())
        .await?)
    }

    /// Creates the note, or updates it when `note_id` is given.
    pub async fn save_project_note(
        &self,
        project_id: &str,
        note_id: Option<&str>,
        title: &str,
        body: &str,
        shared: bool,
    ) -> Result<ProjectNote, StoreError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::InvalidData(
                "la nota necesita un título".to_owned(),
            ));
        }
        if body.chars().count() > NOTE_LIMIT {
            return Err(too_long("la nota", NOTE_LIMIT));
        }
        let now = now_rfc3339();
        let mut tx = self.begin_write().await?;
        crate::projects::project_tx(&mut tx, project_id).await?;
        let id = match note_id {
            Some(id) => {
                let changed = sqlx::query(
                    "UPDATE project_notes SET title = ?, body = ?, shared = ?, updated_at = ?
                     WHERE id = ? AND project_id = ?",
                )
                .bind(title)
                .bind(body)
                .bind(shared)
                .bind(&now)
                .bind(id)
                .bind(project_id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if changed == 0 {
                    return Err(StoreError::NotFound(format!("note {id}")));
                }
                id.to_owned()
            }
            None => {
                let id = new_ulid();
                sqlx::query(
                    "INSERT INTO project_notes
                       (id, project_id, title, body, shared, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(project_id)
                .bind(title)
                .bind(body)
                .bind(shared)
                .bind(&now)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
                id
            }
        };
        let note = sqlx::query_as::<_, ProjectNote>(
            "SELECT id, project_id, title, body, shared, created_at, updated_at
             FROM project_notes WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(note)
    }

    pub async fn delete_project_note(&self, note_id: &str) -> Result<(), StoreError> {
        let deleted = sqlx::query("DELETE FROM project_notes WHERE id = ?")
            .bind(note_id)
            .execute(self.pool())
            .await?
            .rows_affected();
        if deleted == 0 {
            return Err(StoreError::NotFound(format!("note {note_id}")));
        }
        Ok(())
    }

    pub async fn list_project_memories(
        &self,
        project_id: &str,
    ) -> Result<Vec<ProjectMemory>, StoreError> {
        let rows = sqlx::query_as::<_, MemoryRow>(
            "SELECT id, project_id, text, status, source_chat_id, created_at
             FROM project_memories WHERE project_id = ? ORDER BY created_at, id",
        )
        .bind(project_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Stores a memory. An agent's proposal waits for the user; one the user
    /// writes is accepted. Returns `None` when the same text is already there
    /// or too many proposals wait.
    pub async fn add_project_memory(
        &self,
        project_id: &str,
        text: &str,
        status: MemoryStatus,
        source_chat_id: Option<&str>,
    ) -> Result<Option<ProjectMemory>, StoreError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::InvalidData("la memoria está vacía".to_owned()));
        }
        if text.chars().count() > MEMORY_LIMIT {
            return Err(too_long("la memoria", MEMORY_LIMIT));
        }
        let mut tx = self.begin_write().await?;
        crate::projects::project_tx(&mut tx, project_id).await?;
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM project_memories
                            WHERE project_id = ? AND lower(text) = lower(?))",
        )
        .bind(project_id)
        .bind(text)
        .fetch_one(&mut *tx)
        .await?;
        if known {
            return Ok(None);
        }
        if status == MemoryStatus::Proposed {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM project_memories
                 WHERE project_id = ? AND status = 'proposed'",
            )
            .bind(project_id)
            .fetch_one(&mut *tx)
            .await?;
            if waiting as usize >= PROPOSED_LIMIT {
                return Ok(None);
            }
        }
        let memory = ProjectMemory {
            id: new_ulid(),
            project_id: project_id.to_owned(),
            text: text.to_owned(),
            status,
            source_chat_id: source_chat_id.map(str::to_owned),
            created_at: now_rfc3339(),
        };
        sqlx::query(
            "INSERT INTO project_memories (id, project_id, text, status, source_chat_id, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&memory.id)
        .bind(&memory.project_id)
        .bind(&memory.text)
        .bind(status.as_str())
        .bind(&memory.source_chat_id)
        .bind(&memory.created_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(memory))
    }

    /// Accepting keeps the memory; refusing, or removing an accepted one, deletes it.
    pub async fn decide_project_memory(
        &self,
        memory_id: &str,
        accept: bool,
    ) -> Result<(), StoreError> {
        let done = if accept {
            sqlx::query("UPDATE project_memories SET status = 'accepted' WHERE id = ?")
        } else {
            sqlx::query("DELETE FROM project_memories WHERE id = ?")
        }
        .bind(memory_id)
        .execute(self.pool())
        .await?
        .rows_affected();
        if done == 0 {
            return Err(StoreError::NotFound(format!("memory {memory_id}")));
        }
        Ok(())
    }

    pub async fn project_of_note(&self, note_id: &str) -> Result<String, StoreError> {
        sqlx::query_scalar("SELECT project_id FROM project_notes WHERE id = ?")
            .bind(note_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("note {note_id}")))
    }

    pub async fn project_of_memory(&self, memory_id: &str) -> Result<String, StoreError> {
        sqlx::query_scalar("SELECT project_id FROM project_memories WHERE id = ?")
            .bind(memory_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("memory {memory_id}")))
    }
}
