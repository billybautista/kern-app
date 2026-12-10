//! The team of a workspace and the rules each project adds to its agents.

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::db::{Store, new_ulid, now_rfc3339};
use crate::error::StoreError;

/// The primary model and its fallbacks, at most.
pub const MAX_MODEL_CHAIN: usize = 5;
pub const ROLE_PM: &str = "pm";
pub const ROLE_TECH_LEAD: &str = "tech_lead";
pub const ROLE_DEV: &str = "dev";
const ROLES: [&str; 3] = [ROLE_PM, ROLE_TECH_LEAD, ROLE_DEV];

/// One model an agent can run on. The first of a chain is the primary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRefRecord {
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamAgentRecord {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub role: String,
    pub specialty: String,
    pub rules: Vec<String>,
    pub model_chain: Vec<ModelRefRecord>,
    pub position: i64,
    pub created_at: String,
}

/// What the user writes to create or change an agent. No id creates one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamAgentInput {
    pub id: Option<String>,
    pub name: String,
    pub role: String,
    pub specialty: String,
    pub rules: Vec<String>,
    pub model_chain: Vec<ModelRefRecord>,
}

#[derive(Debug, FromRow)]
struct TeamAgentRow {
    id: String,
    workspace_id: String,
    name: String,
    role: String,
    specialty: String,
    rules_json: String,
    model_chain_json: String,
    position: i64,
    created_at: String,
}

impl TeamAgentRow {
    fn into_record(self) -> Result<TeamAgentRecord, StoreError> {
        Ok(TeamAgentRecord {
            id: self.id,
            workspace_id: self.workspace_id,
            name: self.name,
            role: self.role,
            specialty: self.specialty,
            rules: serde_json::from_str(&self.rules_json)
                .map_err(|err| StoreError::InvalidData(format!("agent rules: {err}")))?,
            model_chain: serde_json::from_str(&self.model_chain_json)
                .map_err(|err| StoreError::InvalidData(format!("agent models: {err}")))?,
            position: self.position,
            created_at: self.created_at,
        })
    }
}

fn check_input(input: &TeamAgentInput) -> Result<(), StoreError> {
    if input.name.trim().is_empty() {
        return Err(StoreError::InvalidData("the agent needs a name".to_owned()));
    }
    if !ROLES.contains(&input.role.as_str()) {
        return Err(StoreError::InvalidData(format!(
            "unknown agent role: {}",
            input.role
        )));
    }
    if input.model_chain.len() > MAX_MODEL_CHAIN {
        return Err(StoreError::InvalidData(format!(
            "an agent has at most {MAX_MODEL_CHAIN} models"
        )));
    }
    if input.model_chain.is_empty()
        || input
            .model_chain
            .iter()
            .any(|model| model.provider.trim().is_empty())
    {
        return Err(StoreError::InvalidData(
            "the agent needs at least one model with its provider".to_owned(),
        ));
    }
    Ok(())
}

fn to_json<T: Serialize>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|err| StoreError::InvalidData(err.to_string()))
}

impl Store {
    /// The agents of a workspace, by role and position. A workspace without a
    /// team gets one agent per role, on the models its old role settings chose.
    pub async fn list_workspace_agents(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<TeamAgentRecord>, StoreError> {
        let agents = self.read_workspace_agents(workspace_id).await?;
        if !agents.is_empty() {
            return Ok(agents);
        }
        self.seed_team(workspace_id).await?;
        self.read_workspace_agents(workspace_id).await
    }

    async fn read_workspace_agents(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<TeamAgentRecord>, StoreError> {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_one(self.pool())
            .await?;
        if exists == 0 {
            return Err(StoreError::NotFound(format!("workspace {workspace_id}")));
        }
        let rows = sqlx::query_as::<_, TeamAgentRow>(
            "SELECT id, workspace_id, name, role, specialty, rules_json,
        model_chain_json, position, created_at
     FROM workspace_agents WHERE workspace_id = ?
             ORDER BY CASE role WHEN 'pm' THEN 0 WHEN 'tech_lead' THEN 1 ELSE 2 END,
                      position ASC, created_at ASC",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(TeamAgentRow::into_record).collect()
    }

    async fn seed_team(&self, workspace_id: &str) -> Result<(), StoreError> {
        let settings = self.list_workspace_role_settings(workspace_id).await?;
        let model_of = |role_id: &str| {
            settings
                .iter()
                .find(|setting| setting.role_id == role_id)
                .map(|setting| ModelRefRecord {
                    provider: setting.provider_id.clone(),
                    model: setting.model_id.clone(),
                })
                .unwrap_or_else(|| ModelRefRecord {
                    provider: "claude".to_owned(),
                    model: None,
                })
        };
        let defaults = [
            ("PM", ROLE_PM, model_of("setter")),
            ("Tech Lead", ROLE_TECH_LEAD, model_of("architect")),
            ("Dev", ROLE_DEV, model_of("developer")),
        ];
        let mut tx = self.begin_write().await?;
        // Another reader may have seeded it in the meantime.
        let existing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM workspace_agents WHERE workspace_id = ?")
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?;
        if existing > 0 {
            tx.commit().await?;
            return Ok(());
        }
        for (name, role, model) in defaults {
            sqlx::query(
                "INSERT INTO workspace_agents (
                    id, workspace_id, name, role, specialty, rules_json,
                    model_chain_json, position, created_at
                 ) VALUES (?, ?, ?, ?, '', '[]', ?, 0, ?)",
            )
            .bind(new_ulid())
            .bind(workspace_id)
            .bind(name)
            .bind(role)
            .bind(to_json(&vec![model])?)
            .bind(now_rfc3339())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_workspace_agent(&self, id: &str) -> Result<TeamAgentRecord, StoreError> {
        sqlx::query_as::<_, TeamAgentRow>(
            "SELECT id, workspace_id, name, role, specialty, rules_json,
        model_chain_json, position, created_at
     FROM workspace_agents WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| StoreError::NotFound(format!("agent {id}")))?
        .into_record()
    }

    /// Creates an agent, or changes one of this workspace. An agent never
    /// leaves the last place of its role empty.
    pub async fn save_workspace_agent(
        &self,
        workspace_id: &str,
        input: TeamAgentInput,
    ) -> Result<TeamAgentRecord, StoreError> {
        check_input(&input)?;
        let current = self.list_workspace_agents(workspace_id).await?;
        let rules = to_json(&input.rules)?;
        let chain = to_json(&input.model_chain)?;
        let id = match &input.id {
            Some(id) => {
                let Some(before) = current.iter().find(|agent| &agent.id == id) else {
                    return Err(StoreError::NotFound(format!("agent {id}")));
                };
                if before.role != input.role
                    && current
                        .iter()
                        .filter(|agent| agent.role == before.role)
                        .count()
                        == 1
                {
                    return Err(StoreError::InvalidData(
                        "the team needs at least one agent in each role".to_owned(),
                    ));
                }
                sqlx::query(
                    "UPDATE workspace_agents
                     SET name = ?, role = ?, specialty = ?, rules_json = ?, model_chain_json = ?
                     WHERE id = ? AND workspace_id = ?",
                )
                .bind(input.name.trim())
                .bind(&input.role)
                .bind(input.specialty.trim())
                .bind(&rules)
                .bind(&chain)
                .bind(id)
                .bind(workspace_id)
                .execute(self.pool())
                .await?;
                id.clone()
            }
            None => {
                let id = new_ulid();
                let position = current
                    .iter()
                    .filter(|agent| agent.role == input.role)
                    .map(|agent| agent.position + 1)
                    .max()
                    .unwrap_or(0);
                sqlx::query(
                    "INSERT INTO workspace_agents (
                        id, workspace_id, name, role, specialty, rules_json,
                        model_chain_json, position, created_at
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(workspace_id)
                .bind(input.name.trim())
                .bind(&input.role)
                .bind(input.specialty.trim())
                .bind(&rules)
                .bind(&chain)
                .bind(position)
                .bind(now_rfc3339())
                .execute(self.pool())
                .await?;
                id
            }
        };
        self.get_workspace_agent(&id).await
    }

    /// Removes an agent of this workspace, unless it is the last of its role.
    pub async fn delete_workspace_agent(
        &self,
        workspace_id: &str,
        id: &str,
    ) -> Result<(), StoreError> {
        let current = self.list_workspace_agents(workspace_id).await?;
        let Some(agent) = current.iter().find(|agent| agent.id == id) else {
            return Err(StoreError::NotFound(format!("agent {id}")));
        };
        if current
            .iter()
            .filter(|other| other.role == agent.role)
            .count()
            == 1
        {
            return Err(StoreError::InvalidData(
                "the team needs at least one agent in each role".to_owned(),
            ));
        }
        sqlx::query("DELETE FROM workspace_agents WHERE id = ? AND workspace_id = ?")
            .bind(id)
            .bind(workspace_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// The rules a project adds to each of its agents, by agent id.
    pub async fn list_project_agent_rules(
        &self,
        project_id: &str,
    ) -> Result<Vec<(String, Vec<String>)>, StoreError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT agent_id, rules_json FROM project_agent_rules WHERE project_id = ?
             ORDER BY agent_id",
        )
        .bind(project_id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|(agent_id, json)| {
                let rules = serde_json::from_str(&json)
                    .map_err(|err| StoreError::InvalidData(format!("project rules: {err}")))?;
                Ok((agent_id, rules))
            })
            .collect()
    }

    /// Replaces the rules a project adds to one agent. No rules removes them.
    pub async fn set_project_agent_rules(
        &self,
        project_id: &str,
        agent_id: &str,
        rules: &[String],
    ) -> Result<(), StoreError> {
        if rules.is_empty() {
            sqlx::query("DELETE FROM project_agent_rules WHERE project_id = ? AND agent_id = ?")
                .bind(project_id)
                .bind(agent_id)
                .execute(self.pool())
                .await?;
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO project_agent_rules (project_id, agent_id, rules_json) VALUES (?, ?, ?)
             ON CONFLICT(project_id, agent_id) DO UPDATE SET rules_json = excluded.rules_json",
        )
        .bind(project_id)
        .bind(agent_id)
        .bind(to_json(&rules)?)
        .execute(self.pool())
        .await?;
        Ok(())
    }
}
