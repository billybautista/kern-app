//! What the Coordinator tells the user about the work of a session. Every
//! notice comes from the board, which reads what Kern recorded: a pull request
//! that opened, a task that stopped, a decision that waits. Each one carries a
//! key so whoever posts them tells each fact once.

use protocol::{
    BoardCard, BoardColumnInfo, BoardWaitInfo, CoordinatorNotice, CoordinatorNoticeItem,
    ModelFallbackInfo,
};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

/// Fewer tasks than this and halfway is not news.
const HALFWAY_MIN_TASKS: usize = 4;

/// A decision a task waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingDecision {
    pub feature_id: String,
    pub task_id: String,
    pub title: String,
}

/// The notices the board of a session gives now, per task first and then for
/// the whole session.
pub fn notices(
    cards: &[BoardCard],
    fallbacks: &[(String, ModelFallbackInfo)],
    decisions: &[WaitingDecision],
) -> Vec<CoordinatorNoticeItem> {
    let mut out = Vec::new();
    let title_of = |feature_id: &str| {
        cards
            .iter()
            .find(|card| card.feature.id == feature_id)
            .map(|card| card.feature.title.clone())
    };
    for card in cards {
        let id = &card.feature.id;
        match card.waiting_for {
            Some(BoardWaitInfo::Merge) if !card.pr_urls.is_empty() => out.push(item(
                format!("pr:{id}"),
                CoordinatorNotice::PullRequestOpen {
                    task: card.feature.title.clone(),
                    urls: card.pr_urls.clone(),
                },
            )),
            Some(wait @ (BoardWaitInfo::Blocked | BoardWaitInfo::Failed)) => out.push(item(
                // A task that stops again later is news again.
                format!("blocked:{id}:{}", card.feature.updated_at),
                CoordinatorNotice::Blocked {
                    task: card.feature.title.clone(),
                    failed: wait == BoardWaitInfo::Failed,
                },
            )),
            _ => {}
        }
    }
    for decision in decisions {
        if let Some(task) = title_of(&decision.feature_id) {
            out.push(item(
                format!("ask:{}", decision.task_id),
                CoordinatorNotice::NeedsYou {
                    task,
                    feature_id: decision.feature_id.clone(),
                    task_id: decision.task_id.clone(),
                    ask: decision.title.clone(),
                },
            ));
        }
    }
    for (feature_id, fallback) in fallbacks {
        if let Some(task) = title_of(feature_id) {
            out.push(item(
                format!("model:{feature_id}:{}:{}", fallback.agent, fallback.to),
                CoordinatorNotice::ModelChanged {
                    task,
                    agent: fallback.agent.clone(),
                    from: fallback.from.clone(),
                    to: fallback.to.clone(),
                },
            ));
        }
    }

    let total = cards.len();
    if total == 0 {
        return out;
    }
    let done = cards
        .iter()
        .filter(|card| card.column == BoardColumnInfo::Done)
        .count();
    let merging = cards
        .iter()
        .filter(|card| card.waiting_for == Some(BoardWaitInfo::Merge))
        .count();
    let finished = done + merging;
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if done == total {
        out.push(item(
            format!("all_done:{total}"),
            CoordinatorNotice::AllDone {
                total: count(total),
            },
        ));
    } else if finished == total && merging > 1 {
        out.push(item(
            format!("ready:{total}"),
            CoordinatorNotice::ReadyToMerge {
                count: count(merging),
            },
        ));
    } else if total >= HALFWAY_MIN_TASKS && finished * 2 >= total {
        out.push(item(
            format!("halfway:{total}"),
            CoordinatorNotice::Halfway {
                finished: count(finished),
                total: count(total),
            },
        ));
    }
    out
}

fn item(key: String, notice: CoordinatorNotice) -> CoordinatorNoticeItem {
    CoordinatorNoticeItem { key, notice }
}

/// The notices of a thread's board now.
pub(crate) async fn thread_notices(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Vec<CoordinatorNoticeItem>, EngineError> {
    let board = crate::thread_board::thread_board(shared, thread_id).await?;
    let mut fallbacks = Vec::new();
    let mut decisions = Vec::new();
    for card in &board.cards {
        let id = &card.feature.id;
        if let Some(fallback) = shared.usage_limits.fallback(id) {
            fallbacks.push((id.clone(), fallback));
        }
        if card.waiting_for == Some(BoardWaitInfo::User) {
            let waiting = shared
                .store
                .list_inbox(store::InboxFilter {
                    workspace_id: None,
                    feature_id: Some(id.clone()),
                })
                .await?;
            decisions.extend(waiting.into_iter().map(|task| WaitingDecision {
                feature_id: task.feature_id,
                task_id: task.id,
                title: shared.redactor.redact(&task.title),
            }));
        }
    }
    Ok(notices(&board.cards, &fallbacks, &decisions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{FeatureStatus, FeatureSummary};

    fn card(id: &str, column: BoardColumnInfo, wait: Option<BoardWaitInfo>) -> BoardCard {
        BoardCard {
            thread_id: "t".to_owned(),
            feature: FeatureSummary {
                id: id.to_owned(),
                workspace_id: "w".to_owned(),
                readable_id: id.to_owned(),
                title: format!("Task {id}"),
                status: FeatureStatus::Running,
                current_step: None,
                created_at: "2026-12-11T00:00:00Z".to_owned(),
                updated_at: "2026-12-11T00:00:00Z".to_owned(),
            },
            column,
            waiting_for: wait,
            step_label: None,
            agents: Vec::new(),
            crew: Vec::new(),
            activity: None,
            repo_ids: Vec::new(),
            subtasks_done: 0,
            subtasks_total: 0,
            pr_urls: if wait == Some(BoardWaitInfo::Merge) {
                vec![format!("https://example.test/pr/{id}")]
            } else {
                Vec::new()
            },
        }
    }

    fn keys(items: &[CoordinatorNoticeItem]) -> Vec<&str> {
        items.iter().map(|item| item.key.as_str()).collect()
    }

    #[test]
    fn a_board_that_moves_on_its_own_says_nothing() {
        let cards = [
            card("a", BoardColumnInfo::InProgress, None),
            card("b", BoardColumnInfo::Todo, Some(BoardWaitInfo::AgentSlot)),
        ];
        assert!(notices(&cards, &[], &[]).is_empty());
        assert!(notices(&[], &[], &[]).is_empty());
    }

    #[test]
    fn each_task_tells_its_pull_request_its_stop_and_its_question() {
        let cards = [
            card("a", BoardColumnInfo::Review, Some(BoardWaitInfo::Merge)),
            card(
                "b",
                BoardColumnInfo::InProgress,
                Some(BoardWaitInfo::Failed),
            ),
            card("c", BoardColumnInfo::InProgress, Some(BoardWaitInfo::User)),
            card("d", BoardColumnInfo::InProgress, None),
        ];
        let decisions = [WaitingDecision {
            feature_id: "c".to_owned(),
            task_id: "h1".to_owned(),
            title: "Which port?".to_owned(),
        }];
        let fallbacks = [(
            "d".to_owned(),
            ModelFallbackInfo {
                agent: "Dev".to_owned(),
                from: "claude (big)".to_owned(),
                provider: "codex".to_owned(),
                to: "codex (fast)".to_owned(),
                until: None,
            },
        )];
        let items = notices(&cards, &fallbacks, &decisions);
        assert_eq!(
            keys(&items),
            [
                "pr:a",
                "blocked:b:2026-12-11T00:00:00Z",
                "ask:h1",
                "model:d:Dev:codex (fast)"
            ]
        );
        assert_eq!(
            items[1].notice,
            CoordinatorNotice::Blocked {
                task: "Task b".to_owned(),
                failed: true
            }
        );
        assert_eq!(
            items[2].notice,
            CoordinatorNotice::NeedsYou {
                task: "Task c".to_owned(),
                feature_id: "c".to_owned(),
                task_id: "h1".to_owned(),
                ask: "Which port?".to_owned(),
            }
        );
    }

    #[test]
    fn the_session_tells_halfway_ready_to_merge_and_all_done_once_each() {
        let halfway = [
            card("a", BoardColumnInfo::Done, None),
            card("b", BoardColumnInfo::Review, Some(BoardWaitInfo::Merge)),
            card("c", BoardColumnInfo::InProgress, None),
            card("d", BoardColumnInfo::Todo, None),
        ];
        assert_eq!(keys(&notices(&halfway, &[], &[])), ["pr:b", "halfway:4"]);

        let ready = [
            card("a", BoardColumnInfo::Done, None),
            card("b", BoardColumnInfo::Review, Some(BoardWaitInfo::Merge)),
            card("c", BoardColumnInfo::Review, Some(BoardWaitInfo::Merge)),
        ];
        let items = notices(&ready, &[], &[]);
        assert_eq!(keys(&items), ["pr:b", "pr:c", "ready:3"]);
        assert_eq!(
            items[2].notice,
            CoordinatorNotice::ReadyToMerge { count: 2 }
        );

        let done = [
            card("a", BoardColumnInfo::Done, None),
            card("b", BoardColumnInfo::Done, None),
        ];
        assert_eq!(keys(&notices(&done, &[], &[])), ["all_done:2"]);
    }
}
