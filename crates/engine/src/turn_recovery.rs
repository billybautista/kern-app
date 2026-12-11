//! Write turns interrupted by a crash or a pause run again, and any technical
//! block can be resumed by the user.

use kern_core::HumanTaskKind;
use store::{BlockedResumePlan, BlockedResumeReceipt, RepoTurnRef, Repository, TurnRecovery};

use store::review_state::ExecutionCursorRecord;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_summary::{
    block_feature_with_keyed_technical_task, core_status_to_protocol, task_record_to_protocol,
};

/// Automatic recoveries of one turn before the feature blocks. A pause does not count.
pub const RECOVERY_LIMIT: u32 = 3;

/// Added to the prompt of a write turn that runs again after an interruption.
pub const INTERRUPTED_NOTICE: &str = "# Intento interrumpido\n\
Un intento anterior de este trabajo se interrumpió antes de terminar y el worktree puede tener \
parte de lo que ya hizo. Mirá los cambios actuales (`git status` y `git diff`), conservá lo que \
esté bien y terminá lo que falta en vez de empezar de nuevo. No borres ni limpies el worktree.";

pub(crate) enum RecoveryStart {
    Run,
    Blocked,
}

/// Makes the interrupted turn runnable, or blocks the feature when it has been
/// recovered too many times without finishing.
pub(crate) async fn begin_turn_recovery(
    shared: &EngineShared,
    turn: RepoTurnRef<'_>,
    repo: &Repository,
    counted: bool,
) -> Result<RecoveryStart, EngineError> {
    let recovery = shared
        .store
        .recover_repo_turn(turn, counted, RECOVERY_LIMIT)
        .await?;
    match recovery {
        TurnRecovery::Recovered { .. } => {
            cancel_stale_requests(shared, turn.feature_id, turn.step_id).await?;
            Ok(RecoveryStart::Run)
        }
        TurnRecovery::LimitReached { recoveries } => {
            let reason = format!(
                "El turno de escritura del repo '{}' en el paso '{}' (ciclo {}) se interrumpió {recoveries} veces seguidas sin terminar. Revisá los cambios del worktree y reanudá la feature para intentarlo de nuevo.",
                repo.name, turn.step_id, turn.cycle
            );
            // Keyed per turn, so repeating the block reuses the same task.
            let logical_key = format!("technical:{}:{}:{}", turn.step_id, turn.cycle, repo.id);
            block_feature_with_keyed_technical_task(
                shared,
                turn.feature_id,
                turn.step_id,
                &logical_key,
                &reason,
            )
            .await?;
            Ok(RecoveryStart::Blocked)
        }
    }
}

/// What the interrupted agent asked belongs to a session that is gone.
async fn cancel_stale_requests(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
) -> Result<(), EngineError> {
    let mut requests = Vec::new();
    for kind in [HumanTaskKind::Question, HumanTaskKind::Permission] {
        requests.extend(
            shared
                .store
                .list_pending_tasks_by_kind(feature_id, kind)
                .await?,
        );
    }
    // A side question never held the session: it stays for the user.
    for request in requests
        .into_iter()
        .filter(|task| task.step == step_id && task.blocking)
    {
        let receipt = shared
            .store
            .cancel_human_task(&request.id, Some(&shared.redactor))
            .await?;
        shared.events.publish(FeatureNotification::TaskResolved {
            task: task_record_to_protocol(receipt.task),
            feature_status: core_status_to_protocol(receipt.feature_status),
            remaining_pending_tasks: receipt.remaining_pending_tasks,
        });
    }
    Ok(())
}

/// Unblocks the feature whatever the cause and cancels its technical task, in
/// one transaction. The runner then evaluates the blocked step again.
pub(crate) async fn resume_blocked(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<BlockedResumeReceipt, EngineError> {
    let restart_cursor = delivery_restart_cursor(shared, feature_id).await?;
    Ok(shared
        .store
        .resume_blocked_feature(
            feature_id,
            BlockedResumePlan { restart_cursor },
            Some(&shared.redactor),
        )
        .await?)
}

/// A delivery revision that failed keeps its cursor while blocked. Resuming
/// runs it again under a new key, so its failed steps do not count as the
/// current run.
async fn delivery_restart_cursor(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<ExecutionCursorRecord>, EngineError> {
    let blocked_on_revision = shared
        .store
        .list_pending_tasks_by_kind(feature_id, HumanTaskKind::TechnicalBlock)
        .await?
        .iter()
        .any(|task| {
            task.logical_key.as_deref().is_some_and(|key| {
                key.starts_with("technical:delivery:") || key.contains(":delivery:")
            })
        });
    if !blocked_on_revision {
        return Ok(None);
    }
    let Some(cursor) = shared
        .store
        .get_execution_cursor(feature_id)
        .await?
        .filter(|cursor| cursor.status == "active" && cursor.kind == "delivery_revision")
    else {
        return Ok(None);
    };
    let steps = shared.store.list_feature_steps(feature_id).await?;
    Ok(Some(ExecutionCursorRecord {
        execution_key: crate::step_planner::next_delivery_key(&steps, cursor.revision),
        ..cursor
    }))
}
