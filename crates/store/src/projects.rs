//! Projects of a workspace (migrations 0015 and 0017) and the repositories of each one.
//!
//! Every workspace has one General project for loose work. It cannot be deleted, and it
//! takes the repositories that are added without a project.

use sqlx::{FromRow, Sqlite, Transaction};

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

pub const GENERAL_PROJECT_NAME: &str = "General";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub goal: Option<String>,
    pub is_general: bool,
    /// The only repositories its chats and tasks see.
    pub repo_ids: Vec<String>,
    /// Workflow the tasks of the project use unless they have their own.
    pub workflow_yaml: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(FromRow)]
struct ProjectRow {
    id: String,
    workspace_id: String,
    name: String,
    goal: Option<String>,
    is_general: bool,
    repo_ids_json: String,
    workflow_yaml: Option<String>,
    created_at: String,
    updated_at: String,
}

impl TryFrom<ProjectRow> for Project {
    type Error = StoreError;

    fn try_from(row: ProjectRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            workspace_id: row.workspace_id,
            name: row.name,
            goal: row.goal,
            is_general: row.is_general,
            repo_ids: serde_json::from_str(&row.repo_ids_json)?,
            workflow_yaml: row.workflow_yaml,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

macro_rules! select_projects {
    ($tail:literal) => {
        concat!(
            "SELECT p.id, p.workspace_id, p.name, p.goal, p.is_general,
                    (SELECT json_group_array(id)
                     FROM (SELECT r.id FROM project_repositories pr
                           JOIN repositories r ON r.id = pr.repo_id
                           WHERE pr.project_id = p.id ORDER BY r.name, r.id)) AS repo_ids_json,
                    p.workflow_yaml, p.created_at, p.updated_at
             FROM projects p ",
            $tail
        )
    };
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectUpdate {
    pub name: Option<String>,
    /// An empty goal clears it.
    pub goal: Option<String>,
    /// Replaces the repositories of the project.
    pub repo_ids: Option<Vec<String>>,
    /// An empty workflow goes back to the default.
    pub workflow_yaml: Option<String>,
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
    sqlx::query_as::<_, ProjectRow>(select_projects!("WHERE p.id = ?"))
        .bind(project_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("project {project_id}")))?
        .try_into()
}

pub(crate) async fn add_project_repo_tx(
    tx: &mut Transaction<'_, Sqlite>,
    project_id: &str,
    repo_id: &str,
) -> Result<(), StoreError> {
    sqlx::query("INSERT OR IGNORE INTO project_repositories (project_id, repo_id) VALUES (?, ?)")
        .bind(project_id)
        .bind(repo_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Replaces the repositories of a project. All of them must be of its workspace.
async fn set_project_repos_tx(
    tx: &mut Transaction<'_, Sqlite>,
    project_id: &str,
    workspace_id: &str,
    repo_ids: &[String],
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM project_repositories WHERE project_id = ?")
        .bind(project_id)
        .execute(&mut **tx)
        .await?;
    for repo_id in repo_ids {
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM repositories WHERE id = ? AND workspace_id = ?)",
        )
        .bind(repo_id)
        .bind(workspace_id)
        .fetch_one(&mut **tx)
        .await?;
        if !known {
            return Err(StoreError::NotFound(format!("repository {repo_id}")));
        }
        add_project_repo_tx(tx, project_id, repo_id).await?;
    }
    Ok(())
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
    /// Without `repo_ids` the project takes every repository of the workspace.
    pub async fn create_project(
        &self,
        workspace_id: &str,
        name: &str,
        goal: Option<&str>,
        repo_ids: Option<&[String]>,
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
        match repo_ids {
            Some(repo_ids) => set_project_repos_tx(&mut tx, &id, workspace_id, repo_ids).await?,
            None => {
                sqlx::query(
                    "INSERT INTO project_repositories (project_id, repo_id)
                     SELECT ?, id FROM repositories WHERE workspace_id = ?",
                )
                .bind(&id)
                .bind(workspace_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        let project = project_tx(&mut tx, &id).await?;
        tx.commit().await?;
        Ok(project)
    }

    pub async fn get_project(&self, project_id: &str) -> Result<Project, StoreError> {
        sqlx::query_as::<_, ProjectRow>(select_projects!("WHERE p.id = ?"))
            .bind(project_id)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("project {project_id}")))?
            .try_into()
    }

    /// The projects of a workspace: General first, then by creation.
    pub async fn list_projects(&self, workspace_id: &str) -> Result<Vec<Project>, StoreError> {
        let rows = sqlx::query_as::<_, ProjectRow>(select_projects!(
            "WHERE p.workspace_id = ? ORDER BY p.is_general DESC, p.created_at ASC, p.id ASC"
        ))
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(Project::try_from).collect()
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
        if let Some(yaml) = update.workflow_yaml {
            project.workflow_yaml = (!yaml.trim().is_empty()).then_some(yaml);
        }
        project.updated_at = now_rfc3339();
        sqlx::query(
            "UPDATE projects SET name = ?, goal = ?, workflow_yaml = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&project.name)
        .bind(&project.goal)
        .bind(&project.workflow_yaml)
        .bind(&project.updated_at)
        .bind(project_id)
        .execute(&mut *tx)
        .await?;
        if let Some(repo_ids) = update.repo_ids {
            set_project_repos_tx(&mut tx, project_id, &project.workspace_id, &repo_ids).await?;
            project = project_tx(&mut tx, project_id).await?;
        }
        tx.commit().await?;
        Ok(project)
    }

    /// Deletes a project and moves its threads to General, which also gets its
    /// repositories so that those threads
    /// can go on. Returns how many moved.
    pub async fn delete_project(&self, project_id: &str) -> Result<u64, StoreError> {
        let mut tx = self.begin_write().await?;
        let project = project_tx(&mut tx, project_id).await?;
        if project.is_general {
            return Err(StoreError::InvalidState(
                "el proyecto General no se puede borrar".to_owned(),
            ));
        }
        let in_progress: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM threads t
             JOIN thread_tasks tt ON tt.thread_id = t.id
             JOIN features f ON f.id = tt.feature_id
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
        for repo_id in &project.repo_ids {
            add_project_repo_tx(&mut tx, &general, repo_id).await?;
        }
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(moved)
    }
}
