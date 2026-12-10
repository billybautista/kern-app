//! The column of a task on the board of its project, and what it waits for.
//!
//! The column comes from what Kern recorded, never from what an agent says.
//! Each column is a wait or an agent at work: Backlog (the planner details the
//! task), Por hacer (it waits for a developer), En curso (developers write the
//! code), Code review (review, checks and the pull request) and Listo.

use crate::state_machine::FeatureStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardColumn {
    Backlog,
    Todo,
    InProgress,
    Review,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardWait {
    /// An answer, an approval or a manual check of the user.
    User,
    /// Tasks of the plan it depends on that have not finished.
    Dependencies,
    /// A task of the plan it depends on is blocked: waiting is not enough.
    DependencyBlocked,
    /// Another task in course touches the same files.
    Zone,
    /// A free agent slot in the work queue.
    AgentSlot,
    /// A free heavy slot in the work queue.
    HeavySlot,
    /// The usage limit of a provider.
    UsageLimit,
    Paused,
    Blocked,
    Interrupted,
    Failed,
    /// Its pull request is open: the user's merge makes it done.
    Merge,
    /// Its pull request was closed without merging.
    PullRequestClosed,
}

/// How far the workflow of the task got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardStage {
    /// The workflow did not start: the task waits to be planned.
    NotTaken,
    /// The steps before the first work step: brief, architecture, plan approval.
    Planning,
    /// The plan is approved and the first work step has no agent yet.
    Ready,
    /// The first work step up to the last step that writes code, or a fix.
    Development,
    /// Everything after the last step that writes code.
    Review,
}

/// What a running task waits for inside Kern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueWait {
    Dependencies,
    DependencyBlocked,
    Zone,
    /// The scheduler holds the tasks of the plan until the user answers.
    Decisions,
    AgentSlot,
    HeavySlot,
    UsageLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardPlacement {
    pub column: BoardColumn,
    pub wait: Option<BoardWait>,
}

/// Places a task on the board. A cancelled task keeps the column where it stopped;
/// the board does not show it.
pub fn place_task(
    status: FeatureStatus,
    stage: BoardStage,
    queue: Option<QueueWait>,
) -> BoardPlacement {
    let column = match (status, stage) {
        (FeatureStatus::Completed, _) => BoardColumn::Done,
        (_, BoardStage::NotTaken | BoardStage::Planning) => BoardColumn::Backlog,
        (_, BoardStage::Ready) => BoardColumn::Todo,
        (_, BoardStage::Development) => BoardColumn::InProgress,
        (_, BoardStage::Review) => BoardColumn::Review,
    };
    let wait = match status {
        FeatureStatus::Running => queue.map(|queue| match queue {
            QueueWait::Dependencies => BoardWait::Dependencies,
            QueueWait::DependencyBlocked => BoardWait::DependencyBlocked,
            QueueWait::Zone => BoardWait::Zone,
            QueueWait::Decisions => BoardWait::User,
            QueueWait::AgentSlot => BoardWait::AgentSlot,
            QueueWait::HeavySlot => BoardWait::HeavySlot,
            QueueWait::UsageLimit => BoardWait::UsageLimit,
        }),
        FeatureStatus::WaitingForUser => Some(BoardWait::User),
        FeatureStatus::Paused => Some(BoardWait::Paused),
        FeatureStatus::Blocked => Some(BoardWait::Blocked),
        FeatureStatus::Interrupted => Some(BoardWait::Interrupted),
        FeatureStatus::Failed => Some(BoardWait::Failed),
        FeatureStatus::Completed | FeatureStatus::Cancelled => None,
    };
    BoardPlacement { column, wait }
}

/// A task delivered on its own finished its work: it is done once the user
/// merges its pull requests and stays in review until then.
pub fn place_delivered(placed: BoardPlacement, open: bool, closed: bool) -> BoardPlacement {
    match (closed, open) {
        (true, _) => BoardPlacement {
            column: BoardColumn::Review,
            wait: Some(BoardWait::PullRequestClosed),
        },
        (false, true) => BoardPlacement {
            column: BoardColumn::Review,
            wait: Some(BoardWait::Merge),
        },
        (false, false) => placed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivered_task_waits_in_review_for_its_merge() {
        let done = place_task(FeatureStatus::Completed, BoardStage::Review, None);
        assert_eq!(done.column, BoardColumn::Done);
        let waiting = place_delivered(done, true, false);
        assert_eq!(
            (waiting.column, waiting.wait),
            (BoardColumn::Review, Some(BoardWait::Merge))
        );
        let closed = place_delivered(done, true, true);
        assert_eq!(closed.wait, Some(BoardWait::PullRequestClosed));
        assert_eq!(place_delivered(done, false, false), done);
    }

    #[test]
    fn every_status_has_its_column_and_its_wait() {
        let waits = [
            (FeatureStatus::Running, None),
            (FeatureStatus::WaitingForUser, Some(BoardWait::User)),
            (FeatureStatus::Paused, Some(BoardWait::Paused)),
            (FeatureStatus::Blocked, Some(BoardWait::Blocked)),
            (FeatureStatus::Interrupted, Some(BoardWait::Interrupted)),
            (FeatureStatus::Completed, None),
            (FeatureStatus::Failed, Some(BoardWait::Failed)),
            (FeatureStatus::Cancelled, None),
        ];
        assert_eq!(waits.map(|(status, _)| status), FeatureStatus::ALL);
        let stages = [
            (BoardStage::NotTaken, BoardColumn::Backlog),
            (BoardStage::Planning, BoardColumn::Backlog),
            (BoardStage::Ready, BoardColumn::Todo),
            (BoardStage::Development, BoardColumn::InProgress),
            (BoardStage::Review, BoardColumn::Review),
        ];
        for (status, wait) in waits {
            for (stage, column) in stages {
                let column = if status == FeatureStatus::Completed {
                    BoardColumn::Done
                } else {
                    column
                };
                assert_eq!(
                    place_task(status, stage, None),
                    BoardPlacement { column, wait },
                    "{status} {stage:?}"
                );
            }
        }
    }

    #[test]
    fn a_task_that_comes_back_from_review_is_in_progress() {
        let review = place_task(FeatureStatus::Running, BoardStage::Review, None);
        let fixing = place_task(FeatureStatus::Running, BoardStage::Development, None);
        assert_eq!(review.column, BoardColumn::Review);
        assert_eq!(fixing.column, BoardColumn::InProgress);
    }

    #[test]
    fn the_plan_approval_waits_for_the_user_in_the_backlog() {
        let placed = place_task(FeatureStatus::WaitingForUser, BoardStage::Planning, None);
        assert_eq!(placed.column, BoardColumn::Backlog);
        assert_eq!(placed.wait, Some(BoardWait::User));
    }

    #[test]
    fn a_task_of_a_plan_that_waits_for_others_stays_in_the_backlog() {
        for (queue, wait) in [
            (QueueWait::Dependencies, BoardWait::Dependencies),
            (QueueWait::DependencyBlocked, BoardWait::DependencyBlocked),
            (QueueWait::Zone, BoardWait::Zone),
            (QueueWait::Decisions, BoardWait::User),
        ] {
            let placed = place_task(FeatureStatus::Running, BoardStage::NotTaken, Some(queue));
            assert_eq!(placed.column, BoardColumn::Backlog);
            assert_eq!(placed.wait, Some(wait));
        }
    }

    #[test]
    fn a_planned_task_waits_for_a_developer_in_todo() {
        for (queue, wait) in [
            (QueueWait::AgentSlot, BoardWait::AgentSlot),
            (QueueWait::HeavySlot, BoardWait::HeavySlot),
            (QueueWait::UsageLimit, BoardWait::UsageLimit),
        ] {
            let placed = place_task(FeatureStatus::Running, BoardStage::Ready, Some(queue));
            assert_eq!(placed.column, BoardColumn::Todo);
            assert_eq!(placed.wait, Some(wait));
        }
        // The answer of the user matters more than a place in the queue.
        let asked = place_task(
            FeatureStatus::WaitingForUser,
            BoardStage::Development,
            Some(QueueWait::AgentSlot),
        );
        assert_eq!(asked.wait, Some(BoardWait::User));
    }
}
