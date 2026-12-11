//! Where the work of a session stands, for a Coordinator that starts again
//! with another model: what was asked and decided in the plan, where each task
//! is and what waits for the user. With the earlier conversation, the new
//! model goes on as the same Coordinator.

use std::fmt::Write as _;

use protocol::{Backlog, BoardColumnInfo, BoardResult, BoardWaitInfo};

pub(crate) const SESSION_STATE_PREFIX: &str = "[kern:session-state] You are the Coordinator of this session and it now runs on another model. This is where its work stands, from what Kern recorded:";
pub(crate) const SESSION_STATE_SUFFIX: &str = "[kern:session-state-end]";

/// A decision a task of the session waits for.
pub(crate) struct WaitingAsk {
    pub task: String,
    pub ask: String,
}

/// The block for a new session, or `None` when the session has no plan yet.
pub(crate) fn session_state_block(
    backlog: Option<&Backlog>,
    board: &BoardResult,
    asks: &[WaitingAsk],
) -> Option<String> {
    if backlog.is_none() && board.cards.is_empty() {
        return None;
    }
    let mut text = String::from(SESSION_STATE_PREFIX);
    if let Some(plan) = backlog {
        let state = if plan.approved_at.is_some() {
            "approved by the user"
        } else {
            "proposed, waiting for the user's approval"
        };
        let _ = write!(text, "\nThe plan (version {}) is {state}.", plan.version);
        if let Some(goal) = plan.understanding.as_ref().map(|u| u.goal.as_str())
            && !goal.is_empty()
        {
            let _ = write!(text, "\nGoal: {goal}");
        }
        if let Some(summary) = plan.summary.as_deref()
            && !summary.is_empty()
        {
            let _ = write!(text, "\nSummary: {summary}");
        }
        if board.cards.is_empty() && !plan.items.is_empty() {
            text.push_str("\nIts tasks:");
            for item in &plan.items {
                let _ = write!(text, "\n- {}", item.title);
            }
        }
    }
    if !board.cards.is_empty() {
        text.push_str("\nThe tasks on the board:");
        for card in &board.cards {
            let _ = write!(
                text,
                "\n- {}: {}",
                card.feature.title,
                column_text(card.column)
            );
            if let Some(wait) = card.waiting_for {
                let _ = write!(text, ", {}", wait_text(wait));
            }
            if !card.pr_urls.is_empty() {
                let _ = write!(text, " ({})", card.pr_urls.join(", "));
            }
        }
    }
    if !asks.is_empty() {
        text.push_str("\nWaiting for the user's answer:");
        for ask in asks {
            let _ = write!(text, "\n- {}: {}", ask.task, ask.ask);
        }
    }
    let _ = write!(text, "\n{SESSION_STATE_SUFFIX}\n\n");
    Some(text)
}

fn column_text(column: BoardColumnInfo) -> &'static str {
    match column {
        BoardColumnInfo::Backlog => "not started",
        BoardColumnInfo::Todo => "planned, waiting for a developer",
        BoardColumnInfo::InProgress => "in progress",
        BoardColumnInfo::Review => "in review",
        BoardColumnInfo::Done => "done",
    }
}

fn wait_text(wait: BoardWaitInfo) -> &'static str {
    match wait {
        BoardWaitInfo::User => "waiting for the user",
        BoardWaitInfo::Dependencies => "waiting for the tasks it depends on",
        BoardWaitInfo::DependencyBlocked => "a task it depends on is blocked",
        BoardWaitInfo::Zone => "waiting for another task on the same files",
        BoardWaitInfo::AgentSlot | BoardWaitInfo::HeavySlot => "waiting for a free slot",
        BoardWaitInfo::UsageLimit => "waiting for a usage limit to reset",
        BoardWaitInfo::Paused => "paused",
        BoardWaitInfo::Blocked => "blocked",
        BoardWaitInfo::Interrupted => "interrupted",
        BoardWaitInfo::Failed => "failed",
        BoardWaitInfo::Merge => "its pull request waits for the user's merge",
        BoardWaitInfo::PullRequestClosed => "its pull request was closed without merging",
    }
}
