//! JSON-RPC handlers for `project.knowledge`, `project.context.set`,
//! `project.note.*` and `project.memory.*`.

use protocol::{
    ProjectContextSetParams, ProjectIdParams, ProjectKnowledgeResult, ProjectMemoryAddParams,
    ProjectMemoryDecideParams, ProjectMemoryInfo, ProjectNoteIdParams, ProjectNoteInfo,
    ProjectNoteSaveParams, RpcError,
};
use serde_json::Value;
use store::{MemoryStatus, StoreError};

use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

fn store_error(err: StoreError, ctx: &RpcContext) -> RpcError {
    map_store_error(err, &ctx.secrets)
}

/// Everything the project knows, as the screen shows it.
async fn knowledge(project_id: &str, ctx: &RpcContext) -> Result<Value, RpcError> {
    let context = ctx
        .store
        .project_context(project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    let notes = ctx
        .store
        .list_project_notes(project_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .map(|note| ProjectNoteInfo {
            id: note.id,
            project_id: note.project_id,
            title: ctx.secrets.redact(&note.title),
            body: ctx.secrets.redact(&note.body),
            shared: note.shared,
            updated_at: note.updated_at,
        })
        .collect();
    let memories = ctx
        .store
        .list_project_memories(project_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .map(|memory| ProjectMemoryInfo {
            id: memory.id,
            project_id: memory.project_id,
            text: ctx.secrets.redact(&memory.text),
            proposed: memory.status == MemoryStatus::Proposed,
            created_at: memory.created_at,
        })
        .collect();
    to_value(&ProjectKnowledgeResult {
        context: ctx.secrets.redact(&context),
        notes,
        memories,
    })
}

pub async fn handle_get(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectIdParams = parse_params(params)?;
    knowledge(&params.project_id, ctx).await
}

pub async fn handle_context_set(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ProjectContextSetParams = parse_params(params)?;
    ctx.store
        .set_project_context(&params.project_id, &ctx.secrets.redact(&params.context))
        .await
        .map_err(|err| store_error(err, ctx))?;
    knowledge(&params.project_id, ctx).await
}

pub async fn handle_note_save(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectNoteSaveParams = parse_params(params)?;
    ctx.store
        .save_project_note(
            &params.project_id,
            params.note_id.as_deref(),
            &ctx.secrets.redact(&params.title),
            &ctx.secrets.redact(&params.body),
            params.shared,
        )
        .await
        .map_err(|err| store_error(err, ctx))?;
    knowledge(&params.project_id, ctx).await
}

/// The note says which project it was of, so the answer can be the whole knowledge.
pub async fn handle_note_delete(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ProjectNoteIdParams = parse_params(params)?;
    let project_id = ctx
        .store
        .project_of_note(&params.note_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    ctx.store
        .delete_project_note(&params.note_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    knowledge(&project_id, ctx).await
}

pub async fn handle_memory_add(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectMemoryAddParams = parse_params(params)?;
    ctx.store
        .add_project_memory(
            &params.project_id,
            &ctx.secrets.redact(&params.text),
            MemoryStatus::Accepted,
            None,
        )
        .await
        .map_err(|err| store_error(err, ctx))?;
    knowledge(&params.project_id, ctx).await
}

pub async fn handle_memory_decide(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ProjectMemoryDecideParams = parse_params(params)?;
    let project_id = ctx
        .store
        .project_of_memory(&params.memory_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    ctx.store
        .decide_project_memory(&params.memory_id, params.accept)
        .await
        .map_err(|err| store_error(err, ctx))?;
    knowledge(&project_id, ctx).await
}
