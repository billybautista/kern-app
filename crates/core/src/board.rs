//! The column of a task on the board of its project, and what it waits for.
//!
//! The column comes from what Kern recorded, never from what an agent says.

use crate::state_machine::FeatureStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardColumn {
    Todo,
    InProgress,
    Review,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardWait {
    /// An answer, an approval or a manual check of the user.
    User,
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
}

/// How far the workflow of the task got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardStage {
    /// No agent took the work of the approved task yet.
    NotTaken,
    /// Planning, development or a fix.
    Development,
    /// Everything after the last development step.
    Review,
}

/// What a running task waits for inside Kern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueWait {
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
        (_, BoardStage::NotTaken) => BoardColumn::Todo,
        (_, BoardStage::Development) => BoardColumn::InProgress,
        (_, BoardStage::Review) => BoardColumn::Review,
    };
    let wait = match status {
        FeatureStatus::Running => queue.map(|queue| match queue {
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

#[cfg(test)]
mod tests {
    use super::*;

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
            (BoardStage::NotTaken, BoardColumn::Todo),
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
    fn a_queued_task_says_what_it_waits_for() {
        for (queue, wait) in [
            (QueueWait::AgentSlot, BoardWait::AgentSlot),
            (QueueWait::HeavySlot, BoardWait::HeavySlot),
            (QueueWait::UsageLimit, BoardWait::UsageLimit),
        ] {
            let placed = place_task(FeatureStatus::Running, BoardStage::NotTaken, Some(queue));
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
