//! Projects of a workspace (migration 0015).
//!
//! Every workspace has one General project for loose work. It cannot be deleted.

use sqlx::{FromRow, Sqlite, Transaction};

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

pub const GENERAL_PROJECT_NAME: &str = "General";

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub goal: Option<String>,
    pub is_general: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectUpdate {
    pub name: Option<String>,
    /// An empty goal clears it.
    pub goal: Option<String>,
}

fn clean_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::InvalidData(
            "el proyecto necesita un nombre".to_owned(),
        ));
    }
    Ok(name.to_owned())
}

fn clean_goal(goal: &str) -> Option<String> {
    let goal = goal.trim();
    (!goal.is_empty()).then(|| goal.to_owned())
}

pub(crate) async fn project_tx(
    tx: &mut Transaction<'_, Sqlite>,
    project_id: &str,
) -> Result<Project, StoreError> {
    sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("project {project_id}")))
}

/// The General project of the workspace, created the first time.
pub(crate) async fn general_project_tx(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: &str,
    now: &str,
) -> Result<String, StoreError> {
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM projects WHERE workspace_id = ? AND is_general = 1")
            .bind(workspace_id)
            .fetch_optional(&mut **tx)
            .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = new_ulid();
    sqlx::query(
        "INSERT INTO projects (id, workspace_id, name, goal, is_general, created_at, updated_at)
         VALUES (?, ?, ?, NULL, 1, ?, ?)",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(GENERAL_PROJECT_NAME)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

impl Store {
    pub async fn create_project(
        &self,
        workspace_id: &str,
        name: &str,
        goal: Option<&str>,
    ) -> Result<Project, StoreError> {
        let name = clean_name(name)?;
        let mut tx = self.begin_write().await?;
        let workspace: Option<String> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE id = ?")
                .bind(workspace_id)
                .fetch_optional(&mut *tx)
                .await?;
        if workspace.is_none() {
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        }
        let id = new_ulid();
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO projects (id, workspace_id, name, goal, is_general, created_at, updated_at)
             VALUES (?, ?, ?, ?, 0, ?, ?)",
        )
        .bind(&id)
        .bind(workspace_id)
        .bind(&name)
        .bind(goal.and_then(clean_goal))
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        let project = project_tx(&mut tx, &id).await?;
        tx.commit().await?;
        Ok(project)
    }

    pub async fn get_project(&self, project_id: &str) -> Result<Project, StoreError> {
        sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
            .bind(project_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("project {project_id}")))
    }

    /// The projects of a workspace: General first, then by creation.
    pub async fn list_projects(&self, workspace_id: &str) -> Result<Vec<Project>, StoreError> {
        Ok(sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE workspace_id = ?
             ORDER BY is_general DESC, created_at ASC, id ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn update_project(
        &self,
        project_id: &str,
        update: ProjectUpdate,
    ) -> Result<Project, StoreError> {
        let mut tx = self.begin_write().await?;
        let mut project = project_tx(&mut tx, project_id).await?;
        if let Some(name) = update.name {
            project.name = clean_name(&name)?;
        }
        if let Some(goal) = update.goal {
            project.goal = clean_goal(&goal);
        }
        project.updated_at = now_rfc3339();
        sqlx::query("UPDATE projects SET name = ?, goal = ?, updated_at = ? WHERE id = ?")
            .bind(&project.name)
            .bind(&project.goal)
            .bind(&project.updated_at)
            .bind(project_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(project)
    }

    /// Deletes a project and moves its threads to General. Returns how many moved.
    pub async fn delete_project(&self, project_id: &str) -> Result<u64, StoreError> {
        let mut tx = self.begin_write().await?;
        let project = project_tx(&mut tx, project_id).await?;
        if project.is_general {
            return Err(StoreError::InvalidState(
                "el proyecto General no se puede borrar".to_owned(),
            ));
        }
        let in_progress: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM threads t JOIN features f ON f.id = t.feature_id
             WHERE t.project_id = ? AND f.workflow_started_at IS NOT NULL
               AND f.status NOT IN ('completed', 'failed', 'cancelled')",
        )
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
        if in_progress > 0 {
            return Err(StoreError::InvalidState(
                "el proyecto tiene tasks en curso: no se puede borrar".to_owned(),
            ));
        }
        let general = general_project_tx(&mut tx, &project.workspace_id, &now_rfc3339()).await?;
        let moved = sqlx::query("UPDATE threads SET project_id = ? WHERE project_id = ?")
            .bind(&general)
            .bind(project_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(moved)
    }
}
