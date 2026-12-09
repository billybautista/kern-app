//! Which tasks of a confirmed backlog start now, and why each other one waits.

use crate::backlog::{BacklogEntry, WorkState, Zone};
use crate::waves::overlap;

/// With this many decisions waiting for the user, nothing else starts.
pub const MAX_PENDING_DECISIONS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueReason {
    Dependencies,
    /// A dependency is blocked, so waiting will not be enough.
    Blocked,
    Zone,
    Concurrency,
    PendingDecisions,
}

impl QueueReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dependencies => "dependencies",
            Self::Blocked => "blocked",
            Self::Zone => "zone",
            Self::Concurrency => "concurrency",
            Self::PendingDecisions => "pending_decisions",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScheduledTask {
    pub entry: BacklogEntry,
    pub started: bool,
    /// Started, and stopped until the user answers: it takes no place.
    pub waits_for_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Schedule {
    pub start: Vec<String>,
    pub queued: Vec<(String, QueueReason)>,
}

pub fn schedule(
    tasks: &[ScheduledTask],
    max_parallel: usize,
    pending_decisions: usize,
) -> Schedule {
    let state_of = |key: &str| {
        tasks
            .iter()
            .find(|task| task.entry.key == key)
            .map(|task| task.entry.state)
    };
    let unfinished = |task: &&ScheduledTask| task.started && task.entry.state == WorkState::Pending;
    let mut busy: usize = tasks
        .iter()
        .filter(unfinished)
        .filter(|task| !task.waits_for_user)
        .count();
    let mut held: Vec<&[Zone]> = tasks
        .iter()
        .filter(unfinished)
        .map(|task| task.entry.zones.as_slice())
        .collect();
    let mut plan = Schedule::default();
    for task in tasks
        .iter()
        .filter(|task| !task.started && task.entry.state == WorkState::Pending)
    {
        let dependencies = &task.entry.depends_on;
        let reason = if dependencies
            .iter()
            .any(|key| state_of(key) == Some(WorkState::Blocked))
        {
            Some(QueueReason::Blocked)
        } else if dependencies
            .iter()
            .any(|key| state_of(key) != Some(WorkState::Done))
        {
            Some(QueueReason::Dependencies)
        } else if held.iter().any(|zones| overlap(zones, &task.entry.zones)) {
            Some(QueueReason::Zone)
        } else if pending_decisions >= MAX_PENDING_DECISIONS {
            Some(QueueReason::PendingDecisions)
        } else if busy >= max_parallel {
            Some(QueueReason::Concurrency)
        } else {
            None
        };
        match reason {
            Some(reason) => plan.queued.push((task.entry.key.clone(), reason)),
            None => {
                busy += 1;
                held.push(&task.entry.zones);
                plan.start.push(task.entry.key.clone());
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(key: &str, depends_on: &[&str], path: &str) -> ScheduledTask {
        ScheduledTask {
            entry: BacklogEntry {
                key: key.to_owned(),
                depends_on: depends_on.iter().map(|k| (*k).to_owned()).collect(),
                zones: vec![Zone {
                    repo: "app".to_owned(),
                    paths: vec![path.to_owned()],
                }],
                weight: 1,
                state: WorkState::Pending,
            },
            started: false,
            waits_for_user: false,
        }
    }

    fn reasons(plan: &Schedule) -> Vec<(&str, QueueReason)> {
        plan.queued.iter().map(|(k, r)| (k.as_str(), *r)).collect()
    }

    #[test]
    fn dependencies_zones_and_places_hold_tasks_with_their_reason() {
        let tasks = [
            task("a", &[], "a"),
            task("b", &["a"], "b"),
            task("c", &[], "a/x"),
            task("d", &[], "d"),
            task("e", &[], "e"),
        ];
        let plan = schedule(&tasks, 2, 0);
        assert_eq!(plan.start, ["a", "d"]);
        assert_eq!(
            reasons(&plan),
            [
                ("b", QueueReason::Dependencies),
                ("c", QueueReason::Zone),
                ("e", QueueReason::Concurrency),
            ]
        );
        assert!(schedule(&tasks, 2, MAX_PENDING_DECISIONS).start.is_empty());
    }

    #[test]
    fn a_stopped_task_holds_only_what_depends_on_it() {
        let mut blocked = task("a", &[], "a");
        blocked.started = true;
        blocked.entry.state = WorkState::Blocked;
        let mut asking = task("b", &[], "b");
        asking.started = true;
        asking.waits_for_user = true;
        let tasks = [
            blocked,
            asking,
            task("c", &["a"], "c"),
            task("d", &["b"], "d"),
            task("e", &[], "e"),
        ];
        let plan = schedule(&tasks, 1, 1);
        assert_eq!(plan.start, ["e"]);
        assert_eq!(
            reasons(&plan),
            [
                ("c", QueueReason::Blocked),
                ("d", QueueReason::Dependencies)
            ]
        );
    }
}
