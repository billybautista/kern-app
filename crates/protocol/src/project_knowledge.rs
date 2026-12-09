//! What a project knows: context, notes and memories (`project.knowledge`,
//! `project.context.*`, `project.note.*`, `project.memory.*`).

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectNoteInfo {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub body: String,
    /// The agents of the project read it.
    pub shared: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMemoryInfo {
    pub id: String,
    pub project_id: String,
    pub text: String,
    /// An agent proposed it and the user has not decided yet.
    pub proposed: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectKnowledgeResult {
    pub context: String,
    pub notes: Vec<ProjectNoteInfo>,
    pub memories: Vec<ProjectMemoryInfo>,
}

/// An empty `context` clears it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContextSetParams {
    pub project_id: String,
    pub context: String,
}

/// Without `noteId` it creates a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectNoteSaveParams {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    pub title: String,
    pub body: String,
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectNoteIdParams {
    pub note_id: String,
}

/// A memory the user writes is accepted at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMemoryAddParams {
    pub project_id: String,
    pub text: String,
}

/// Refusing a proposal, or removing an accepted memory, is `accept: false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMemoryDecideParams {
    pub memory_id: String,
    pub accept: bool,
}
