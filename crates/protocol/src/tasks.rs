//! Human Task, inbox, and feature status wire types.

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use specta::Type;
use specta_typescript::Unknown;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FeatureStatus {
    Running,
    WaitingForUser,
    Paused,
    Blocked,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HumanTaskKind {
    Question,
    Approval,
    Permission,
    MissingSetup,
    ManualVerification,
    DeliveryApproval,
    TechnicalBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HumanTaskStatus {
    Pending,
    Resolved,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HumanTaskOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HumanTaskResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Unknown)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HumanTaskItem {
    pub id: String,
    pub feature_id: String,
    pub step: String,
    pub kind: HumanTaskKind,
    pub title: String,
    pub instructions_md: String,
    pub options: Vec<HumanTaskOption>,
    pub expected_response: String,
    pub status: HumanTaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<HumanTaskResponse>,
    /// RFC 3339, UTC.
    pub created_at: String,
    /// RFC 3339, UTC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
    /// `false` when the task waits on the side and its feature goes on.
    #[serde(default = "stops_the_task")]
    pub blocking: bool,
}

fn stops_the_task() -> bool {
    true
}

/// Optional filters for `inbox.list`. Accepts `null`, `{}` or an object with
/// optional `workspaceId` and/or `featureId`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct InboxListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
}

impl<'de> Deserialize<'de> for InboxListParams {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InboxListVisitor;

        impl<'de> Visitor<'de> for InboxListVisitor {
            type Value = InboxListParams;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("no params, null, or an object with optional workspaceId/featureId")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(InboxListParams::default())
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(InboxListParams::default())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut workspace_id: Option<String> = None;
                let mut feature_id: Option<String> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "workspaceId" => {
                            if workspace_id.is_some() {
                                return Err(de::Error::duplicate_field("workspaceId"));
                            }
                            workspace_id = map.next_value()?;
                        }
                        "featureId" => {
                            if feature_id.is_some() {
                                return Err(de::Error::duplicate_field("featureId"));
                            }
                            feature_id = map.next_value()?;
                        }
                        other => {
                            return Err(de::Error::unknown_field(
                                other,
                                &["workspaceId", "featureId"],
                            ));
                        }
                    }
                }

                Ok(InboxListParams {
                    workspace_id,
                    feature_id,
                })
            }
        }

        deserializer.deserialize_any(InboxListVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct InboxListResult {
    pub tasks: Vec<HumanTaskItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskGetParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskRespondParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Unknown)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskRespondResult {
    pub task: HumanTaskItem,
    pub feature_status: FeatureStatus,
    pub remaining_pending_tasks: u32,
}

/// Params of `task.created` (published on `system` and `feature:<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreatedParams {
    pub task: HumanTaskItem,
}

/// Params of `task.resolved` (published on `system` and `feature:<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskResolvedParams {
    pub task: HumanTaskItem,
    pub feature_status: FeatureStatus,
    pub remaining_pending_tasks: u32,
}
