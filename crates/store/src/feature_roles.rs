//! Role assignments snapshotted onto a feature, so resuming keeps its agents.

use sqlx::FromRow;

use crate::db::Store;
use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureRoleAssignment {
    pub feature_id: String,
    pub role_id: String,
    pub provider_id: String,
    pub model_id: Option<String>,
    pub permissions: Option<String>,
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
}
