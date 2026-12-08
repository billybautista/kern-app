use std::str::FromStr;

use sqlx::{FromRow, Sqlite, Transaction};

use crate::db::{Store, map_sqlx_error, new_ulid, now_rfc3339};
use crate::error::StoreError;
use crate::models::{
    NewRepository, PackageManager, RepoCommands, RepoStack, Repository, UpdateRepository,
    validate_env_file_name, validate_new_repository, validate_port,
};

#[derive(Debug, FromRow)]
pub(crate) struct RepositoryRow {
    id: String,
    workspace_id: String,
    name: String,
    path: String,
    stack: String,
    package_manager: Option<String>,
    cmd_install: Option<String>,
    cmd_lint: Option<String>,
    cmd_typecheck: Option<String>,
    cmd_test: Option<String>,
    cmd_build: Option<String>,
    cmd_start: Option<String>,
    cmd_e2e: Option<String>,
    port: Option<i64>,
    env_files_json: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<RepositoryRow> for Repository {
    type Error = StoreError;

    fn try_from(row: RepositoryRow) -> Result<Self, Self::Error> {
        let stack = RepoStack::from_str(&row.stack)?;
        let package_manager = match row.package_manager {
            Some(ref pm) => Some(PackageManager::from_str(pm)?),
            None => None,
        };
        let port = match row.port {
            Some(p) => {
                let port_u16 = u16::try_from(p)
                    .map_err(|_| StoreError::InvalidData(format!("port out of range: {p}")))?;
                validate_port(Some(port_u16))?;
                Some(port_u16)
            }
            None => None,
        };
        let env_files: Vec<String> = serde_json::from_str(&row.env_files_json)?;
        Ok(Repository {
            id: row.id,
            workspace_id: row.workspace_id,
            name: row.name,
            path: row.path,
            stack,
            package_manager,
            commands: RepoCommands {
                install: row.cmd_install,
                lint: row.cmd_lint,
                typecheck: row.cmd_typecheck,
                test: row.cmd_test,
                build: row.cmd_build,
                start: row.cmd_start,
                e2e: row.cmd_e2e,
            },
            port,
            env_files,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

pub(crate) async fn insert_repository_tx(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: &str,
    input: NewRepository,
) -> Result<Repository, StoreError> {
    validate_new_repository(&input)?;
    let id = new_ulid();
    let now = now_rfc3339();
    let env_files_json = serde_json::to_string(&input.env_files)?;
    let port_i64 = input.port.map(i64::from);

    sqlx::query(
        "INSERT INTO repositories (
            id, workspace_id, name, path, stack, package_manager,
            cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
            port, env_files_json, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&input.name)
    .bind(&input.path)
    .bind(input.stack.as_str())
    .bind(input.package_manager.map(PackageManager::as_str))
    .bind(&input.commands.install)
    .bind(&input.commands.lint)
    .bind(&input.commands.typecheck)
    .bind(&input.commands.test)
    .bind(&input.commands.build)
    .bind(&input.commands.start)
    .bind(&input.commands.e2e)
    .bind(port_i64)
    .bind(&env_files_json)
    .bind(&now)
    .bind(&now)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        map_sqlx_error(err, || {
            format!(
                "repository '{}' ({}) already exists in workspace {workspace_id}",
                input.name, input.path
            )
        })
    })?;

    Ok(Repository {
        id,
        workspace_id: workspace_id.to_owned(),
        name: input.name,
        path: input.path,
        stack: input.stack,
        package_manager: input.package_manager,
        commands: input.commands,
        port: input.port,
        env_files: input.env_files,
        created_at: now.clone(),
        updated_at: now,
    })
}

pub(crate) async fn update_repository_tx(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: &str,
    update: UpdateRepository,
) -> Result<Repository, StoreError> {
    let row = sqlx::query_as::<_, RepositoryRow>(
        "SELECT id, workspace_id, name, path, stack, package_manager,
                cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                port, env_files_json, created_at, updated_at
         FROM repositories
         WHERE id = ? AND workspace_id = ?",
    )
    .bind(&update.id)
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        StoreError::NotFound(format!(
            "repository {} in workspace {workspace_id}",
            update.id
        ))
    })?;

    let mut repo = Repository::try_from(row)?;

    if let Some(name) = update.name {
        if name.trim().is_empty() {
            return Err(StoreError::InvalidData(
                "repository name must not be empty".to_owned(),
            ));
        }
        repo.name = name;
    }
    if let Some(stack) = update.stack {
        repo.stack = stack;
    }
    if let Some(pm) = update.package_manager {
        repo.package_manager = Some(pm);
    }
    if let Some(commands) = update.commands {
        repo.commands = commands;
    }
    if let Some(port) = update.port {
        validate_port(Some(port))?;
        repo.port = Some(port);
    }
    if let Some(env_files) = update.env_files {
        for env_file in &env_files {
            validate_env_file_name(env_file)?;
        }
        repo.env_files = env_files;
    }

    let now = now_rfc3339();
    let env_files_json = serde_json::to_string(&repo.env_files)?;
    let port_i64 = repo.port.map(i64::from);

    sqlx::query(
        "UPDATE repositories
         SET name = ?, stack = ?, package_manager = ?,
             cmd_install = ?, cmd_lint = ?, cmd_typecheck = ?,
             cmd_test = ?, cmd_build = ?, cmd_start = ?, cmd_e2e = ?,
             port = ?, env_files_json = ?, updated_at = ?
         WHERE id = ? AND workspace_id = ?",
    )
    .bind(&repo.name)
    .bind(repo.stack.as_str())
    .bind(repo.package_manager.map(PackageManager::as_str))
    .bind(&repo.commands.install)
    .bind(&repo.commands.lint)
    .bind(&repo.commands.typecheck)
    .bind(&repo.commands.test)
    .bind(&repo.commands.build)
    .bind(&repo.commands.start)
    .bind(&repo.commands.e2e)
    .bind(port_i64)
    .bind(&env_files_json)
    .bind(&now)
    .bind(&repo.id)
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        map_sqlx_error(err, || {
            format!(
                "repository '{}' already exists in workspace {workspace_id}",
                repo.name
            )
        })
    })?;

    repo.updated_at = now;
    Ok(repo)
}

pub(crate) async fn list_repositories_tx(
    tx: &mut Transaction<'_, Sqlite>,
    workspace_id: &str,
) -> Result<Vec<Repository>, StoreError> {
    let rows = sqlx::query_as::<_, RepositoryRow>(
        "SELECT id, workspace_id, name, path, stack, package_manager,
                cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                port, env_files_json, created_at, updated_at
         FROM repositories
         WHERE workspace_id = ?
         ORDER BY name ASC, id ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await?;

    rows.into_iter().map(Repository::try_from).collect()
}

impl Store {
    pub async fn add_repository(
        &self,
        workspace_id: &str,
        input: NewRepository,
    ) -> Result<Repository, StoreError> {
        let mut tx = self.begin_write().await?;
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
        if exists == 0 {
            let _ = tx.rollback().await;
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        }

        let repo = match insert_repository_tx(&mut tx, workspace_id, input).await {
            Ok(repo) => repo,
            Err(err) => {
                let _ = tx.rollback().await;
                return Err(err);
            }
        };

        tx.commit().await?;
        Ok(repo)
    }

    pub async fn list_repositories(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<Repository>, StoreError> {
        let rows = sqlx::query_as::<_, RepositoryRow>(
            "SELECT id, workspace_id, name, path, stack, package_manager,
                    cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                    port, env_files_json, created_at, updated_at
             FROM repositories
             WHERE workspace_id = ?
             ORDER BY name ASC, id ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(Repository::try_from).collect()
    }

    pub async fn get_repository(
        &self,
        workspace_id: &str,
        repo_id: &str,
    ) -> Result<Repository, StoreError> {
        let row = sqlx::query_as::<_, RepositoryRow>(
            "SELECT id, workspace_id, name, path, stack, package_manager,
                    cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                    port, env_files_json, created_at, updated_at
             FROM repositories
             WHERE id = ? AND workspace_id = ?",
        )
        .bind(repo_id)
        .bind(workspace_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| {
            StoreError::NotFound(format!("repository {repo_id} in workspace {workspace_id}"))
        })?;

        Repository::try_from(row)
    }

    pub async fn get_repository_by_id(&self, repo_id: &str) -> Result<Repository, StoreError> {
        let row = sqlx::query_as::<_, RepositoryRow>(
            "SELECT id, workspace_id, name, path, stack, package_manager,
                    cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                    port, env_files_json, created_at, updated_at
             FROM repositories
             WHERE id = ?",
        )
        .bind(repo_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("repository {repo_id}")))?;

        Repository::try_from(row)
    }

    pub async fn list_all_repositories(&self) -> Result<Vec<Repository>, StoreError> {
        let rows = sqlx::query_as::<_, RepositoryRow>(
            "SELECT id, workspace_id, name, path, stack, package_manager,
                    cmd_install, cmd_lint, cmd_typecheck, cmd_test, cmd_build, cmd_start, cmd_e2e,
                    port, env_files_json, created_at, updated_at
             FROM repositories
             ORDER BY name ASC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;

        rows.into_iter().map(Repository::try_from).collect()
    }

    pub async fn remove_repository(
        &self,
        workspace_id: &str,
        repo_id: &str,
    ) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM repositories WHERE id = ? AND workspace_id = ?")
            .bind(repo_id)
            .bind(workspace_id)
            .execute(self.pool())
            .await?;

        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!(
                "repository {repo_id} in workspace {workspace_id}"
            )));
        }

        Ok(())
    }
}
