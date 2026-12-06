//! Per-workspace role preferences and the assignments snapshotted onto a feature.

use sqlx::FromRow;

use crate::db::Store;
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSettingRecord {
    pub role_id: String,
    pub provider_id: String,
    pub model_id: Option<String>,
    pub permissions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureRoleAssignment {
    pub feature_id: String,
    pub role_id: String,
    pub provider_id: String,
    pub model_id: Option<String>,
    pub permissions: Option<String>,
}

#[derive(Debug, FromRow)]
struct RoleSettingRow {
    role_id: String,
    provider_id: String,
    model_id: Option<String>,
    permissions: Option<String>,
}

#[derive(Debug, FromRow)]
struct FeatureRoleRow {
    feature_id: String,
    role_id: String,
    provider_id: String,
    model_id: Option<String>,
    permissions: Option<String>,
}

fn map_permission(value: Option<String>) -> Result<Option<String>, StoreError> {
    match value.as_deref() {
        None => Ok(None),
        Some("read" | "write") => Ok(value),
        Some(other) => Err(StoreError::InvalidData(format!(
            "unknown role permission: {other}"
        ))),
    }
}

impl Store {
    /// Replaces every role preference of `workspace_id` in one transaction.
    pub async fn replace_workspace_role_settings(
        &self,
        workspace_id: &str,
        roles: &[RoleSettingRecord],
    ) -> Result<Vec<RoleSettingRecord>, StoreError> {
        for role in roles {
            map_permission(role.permissions.clone())?;
            if role.role_id.trim().is_empty() || role.provider_id.trim().is_empty() {
                return Err(StoreError::InvalidData(
                    "role id and provider id must not be empty".to_owned(),
                ));
            }
        }

        let mut tx = self.begin_write().await?;
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
        if exists == 0 {
            let _ = tx.rollback().await;
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        }

        sqlx::query("DELETE FROM workspace_role_settings WHERE workspace_id = ?")
            .bind(workspace_id)
            .execute(&mut *tx)
            .await?;

        for role in roles {
            sqlx::query(
                "INSERT INTO workspace_role_settings (
                    workspace_id, role_id, provider_id, model_id, permissions
                 ) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(workspace_id)
            .bind(&role.role_id)
            .bind(&role.provider_id)
            .bind(&role.model_id)
            .bind(&role.permissions)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        self.list_workspace_role_settings(workspace_id).await
    }

    pub async fn list_workspace_role_settings(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<RoleSettingRecord>, StoreError> {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_one(self.pool())
            .await?;
        if exists == 0 {
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        }
        let rows = sqlx::query_as::<_, RoleSettingRow>(
            "SELECT role_id, provider_id, model_id, permissions
             FROM workspace_role_settings
             WHERE workspace_id = ?
             ORDER BY role_id ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(RoleSettingRecord {
                    role_id: row.role_id,
                    provider_id: row.provider_id,
                    model_id: row.model_id,
                    permissions: map_permission(row.permissions)?,
                })
            })
            .collect()
    }

    pub async fn get_workspace_role_setting(
        &self,
        workspace_id: &str,
        role_id: &str,
    ) -> Result<Option<RoleSettingRecord>, StoreError> {
        let row = sqlx::query_as::<_, RoleSettingRow>(
            "SELECT role_id, provider_id, model_id, permissions
             FROM workspace_role_settings
             WHERE workspace_id = ? AND role_id = ?",
        )
        .bind(workspace_id)
        .bind(role_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok(RoleSettingRecord {
                role_id: row.role_id,
                provider_id: row.provider_id,
                model_id: row.model_id,
                permissions: map_permission(row.permissions)?,
            })
        })
        .transpose()
    }

    pub async fn upsert_feature_role_assignment(
        &self,
        assignment: FeatureRoleAssignment,
    ) -> Result<(), StoreError> {
        map_permission(assignment.permissions.clone())?;
        sqlx::query(
            "INSERT INTO feature_role_assignments (
                feature_id, role_id, provider_id, model_id, permissions
             ) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(feature_id, role_id) DO UPDATE SET
                provider_id = excluded.provider_id,
                model_id = excluded.model_id,
                permissions = excluded.permissions",
        )
        .bind(&assignment.feature_id)
        .bind(&assignment.role_id)
        .bind(&assignment.provider_id)
        .bind(&assignment.model_id)
        .bind(&assignment.permissions)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn get_feature_role_assignment(
        &self,
        feature_id: &str,
        role_id: &str,
    ) -> Result<Option<FeatureRoleAssignment>, StoreError> {
        let row = sqlx::query_as::<_, FeatureRoleRow>(
            "SELECT feature_id, role_id, provider_id, model_id, permissions
             FROM feature_role_assignments
             WHERE feature_id = ? AND role_id = ?",
        )
        .bind(feature_id)
        .bind(role_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok(FeatureRoleAssignment {
                feature_id: row.feature_id,
                role_id: row.role_id,
                provider_id: row.provider_id,
                model_id: row.model_id,
                permissions: map_permission(row.permissions)?,
            })
        })
        .transpose()
    }

    pub async fn list_feature_role_assignments(
        &self,
        feature_id: &str,
    ) -> Result<Vec<FeatureRoleAssignment>, StoreError> {
        let rows = sqlx::query_as::<_, FeatureRoleRow>(
            "SELECT feature_id, role_id, provider_id, model_id, permissions
             FROM feature_role_assignments
             WHERE feature_id = ?
             ORDER BY role_id ASC",
        )
        .bind(feature_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(FeatureRoleAssignment {
                    feature_id: row.feature_id,
                    role_id: row.role_id,
                    provider_id: row.provider_id,
                    model_id: row.model_id,
                    permissions: map_permission(row.permissions)?,
                })
            })
            .collect()
    }
}
