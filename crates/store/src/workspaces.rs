use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::models::{
    NewWorkspace, UpdateWorkspace, Workspace, WorkspaceSummary, WorkspaceWithRepos,
};
use crate::projects::{add_project_repo_tx, general_project_tx};
use crate::repositories::{insert_repository_tx, list_repositories_tx, update_repository_tx};

#[derive(Debug, FromRow)]
struct WorkspaceRow {
    id: String,
    name: String,
    root_path: Option<String>,
    next_feature_seq: i64,
    agent_idle_timeout_seconds: u32,
    created_at: String,
    updated_at: String,
}

/// The silence warning is sent at this point, so a shorter limit makes no sense.
const IDLE_WARNING_SECONDS: u32 = 120;
const DEFAULT_IDLE_TIMEOUT_SECONDS: u32 = 600;

impl From<WorkspaceRow> for Workspace {
    fn from(row: WorkspaceRow) -> Self {
        Workspace {
            id: row.id,
            name: row.name,
            root_path: row.root_path,
            next_feature_seq: row.next_feature_seq,
            agent_idle_timeout_seconds: row.agent_idle_timeout_seconds,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, FromRow)]
struct WorkspaceSummaryRow {
    id: String,
    name: String,
    root_path: Option<String>,
    repository_count: i64,
    created_at: String,
    updated_at: String,
}

impl TryFrom<WorkspaceSummaryRow> for WorkspaceSummary {
    type Error = StoreError;

    fn try_from(row: WorkspaceSummaryRow) -> Result<Self, Self::Error> {
        let repository_count = u32::try_from(row.repository_count).map_err(|_| {
            StoreError::InvalidData(format!(
                "invalid repository count: {}",
                row.repository_count
            ))
        })?;
        Ok(WorkspaceSummary {
            id: row.id,
            name: row.name,
            root_path: row.root_path,
            repository_count,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

impl Store {
    pub async fn create_workspace(
        &self,
        input: NewWorkspace,
    ) -> Result<WorkspaceWithRepos, StoreError> {
        if input.name.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "workspace name must not be empty".to_owned(),
            ));
        }

        let mut tx = self.begin_write().await?;
        let id = new_ulid();
        let now = now_rfc3339();

        sqlx::query(
            "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
             VALUES (?, ?, ?, 1, ?, ?)",
        )
        .bind(&id)
        .bind(&input.name)
        .bind(&input.root_path)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let general = general_project_tx(&mut tx, &id, &now).await?;

        for repo in input.repositories {
            let repo = insert_repository_tx(&mut tx, &id, repo).await?;
            add_project_repo_tx(&mut tx, &general, &repo.id).await?;
        }

        let repositories = list_repositories_tx(&mut tx, &id).await?;
        tx.commit().await?;

        Ok(WorkspaceWithRepos {
            workspace: Workspace {
                id,
                name: input.name,
                root_path: input.root_path,
                next_feature_seq: 1,
                agent_idle_timeout_seconds: DEFAULT_IDLE_TIMEOUT_SECONDS,
                created_at: now.clone(),
                updated_at: now,
            },
            repositories,
        })
    }

    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, StoreError> {
        let rows = sqlx::query_as::<_, WorkspaceSummaryRow>(
            "SELECT w.id, w.name, w.root_path, COUNT(r.id) AS repository_count,
                    w.created_at, w.updated_at
             FROM workspaces w
             LEFT JOIN repositories r ON r.workspace_id = w.id
             GROUP BY w.id
             ORDER BY w.created_at ASC, w.id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(WorkspaceSummary::try_from).collect()
    }

    pub async fn get_workspace(&self, id: &str) -> Result<WorkspaceWithRepos, StoreError> {
        let row = sqlx::query_as::<_, WorkspaceRow>(
            "SELECT id, name, root_path, next_feature_seq, agent_idle_timeout_seconds,
                    created_at, updated_at
             FROM workspaces
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("workspace {id}")))?;

        let repositories = self.list_repositories(id).await?;
        Ok(WorkspaceWithRepos {
            workspace: Workspace::from(row),
            repositories,
        })
    }

    pub async fn update_workspace(
        &self,
        id: &str,
        update: UpdateWorkspace,
    ) -> Result<WorkspaceWithRepos, StoreError> {
        let mut tx = self.begin_write().await?;
        let row = sqlx::query_as::<_, WorkspaceRow>(
            "SELECT id, name, root_path, next_feature_seq, agent_idle_timeout_seconds,
                    created_at, updated_at
             FROM workspaces
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("workspace {id}")))?;

        let mut workspace = Workspace::from(row);

        if let Some(name) = update.name {
            if name.trim().is_empty() {
                let _ = tx.rollback().await;
                return Err(StoreError::InvalidData(
                    "workspace name must not be empty".to_owned(),
                ));
            }
            workspace.name = name;
        }
        if let Some(root_path) = update.root_path {
            workspace.root_path = Some(root_path);
        }
        if let Some(seconds) = update.agent_idle_timeout_seconds {
            if seconds <= IDLE_WARNING_SECONDS {
                let _ = tx.rollback().await;
                return Err(StoreError::InvalidData(format!(
                    "the agent idle timeout must be above {IDLE_WARNING_SECONDS} seconds"
                )));
            }
            workspace.agent_idle_timeout_seconds = seconds;
        }

        let now = now_rfc3339();
        sqlx::query(
            "UPDATE workspaces
             SET name = ?, root_path = ?, agent_idle_timeout_seconds = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&workspace.name)
        .bind(&workspace.root_path)
        .bind(workspace.agent_idle_timeout_seconds)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        workspace.updated_at = now;

        if let Some(repo_updates) = update.repositories {
            for repo_update in repo_updates {
                if let Err(err) = update_repository_tx(&mut tx, id, repo_update).await {
                    let _ = tx.rollback().await;
                    return Err(err);
                }
            }
        }

        let repositories = list_repositories_tx(&mut tx, id).await?;
        tx.commit().await?;

        Ok(WorkspaceWithRepos {
            workspace,
            repositories,
        })
    }

    pub async fn delete_workspace(&self, id: &str) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;

        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!("workspace {id}")));
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::models::{NewRepository, PackageManager, RepoCommands, RepoStack, UpdateRepository};

    fn sample_repo(name: &str, path: &str) -> NewRepository {
        NewRepository {
            name: name.to_owned(),
            path: path.to_owned(),
            stack: RepoStack::Rust,
            package_manager: Some(PackageManager::Cargo),
            commands: RepoCommands {
                install: Some("cargo fetch".to_owned()),
                lint: Some("cargo clippy".to_owned()),
                typecheck: Some("cargo check".to_owned()),
                test: Some("cargo test".to_owned()),
                build: Some("cargo build".to_owned()),
                start: Some("cargo run".to_owned()),
                e2e: None,
            },
            port: Some(8080),
            env_files: vec![".env".to_owned(), ".env.local".to_owned()],
        }
    }

    #[tokio::test]
    async fn workspace_and_repository_crud_persists_ulids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

        let created = store
            .create_workspace(NewWorkspace {
                name: "Kern".to_owned(),
                root_path: Some("/work/kern".to_owned()),
                repositories: vec![sample_repo("api", "/work/kern/api")],
            })
            .await
            .unwrap();

        // ULIDs are valid 26-character identifiers.
        assert_eq!(created.workspace.id.len(), 26);
        assert!(created.workspace.id.parse::<ulid::Ulid>().is_ok());
        assert_eq!(created.repositories.len(), 1);
        assert!(created.repositories[0].id.parse::<ulid::Ulid>().is_ok());

        let listed = store.list_workspaces().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].repository_count, 1);

        let added = store
            .add_repository(&created.workspace.id, sample_repo("web", "/work/kern/web"))
            .await
            .unwrap();
        assert!(added.id.parse::<ulid::Ulid>().is_ok());

        // Duplicate path or name returns AlreadyExists.
        let dup = store
            .add_repository(
                &created.workspace.id,
                sample_repo("web-other", "/work/kern/web"),
            )
            .await;
        assert!(matches!(dup, Err(StoreError::AlreadyExists(_))));

        let updated = store
            .update_workspace(
                &created.workspace.id,
                UpdateWorkspace {
                    agent_idle_timeout_seconds: None,
                    name: Some("Kern Main".to_owned()),
                    root_path: None,
                    repositories: Some(vec![UpdateRepository {
                        id: added.id.clone(),
                        name: Some("frontend".to_owned()),
                        stack: Some(RepoStack::Node),
                        package_manager: Some(PackageManager::Pnpm),
                        commands: None,
                        port: Some(3000),
                        env_files: Some(vec![".env".to_owned()]),
                    }]),
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.workspace.name, "Kern Main");
        let frontend = updated
            .repositories
            .iter()
            .find(|r| r.id == added.id)
            .unwrap();
        assert_eq!(frontend.name, "frontend");
        assert_eq!(frontend.stack, RepoStack::Node);
        assert_eq!(frontend.port, Some(3000));

        store
            .remove_repository(&created.workspace.id, &added.id)
            .await
            .unwrap();
        let after_remove = store.get_workspace(&created.workspace.id).await.unwrap();
        assert_eq!(after_remove.repositories.len(), 1);

        let missing = store
            .remove_repository(&created.workspace.id, &added.id)
            .await;
        assert!(matches!(missing, Err(StoreError::NotFound(_))));
    }
}
