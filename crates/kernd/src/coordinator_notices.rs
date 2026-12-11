//! The Coordinator tells the chat of a session how its work goes: a pull
//! request ready, a task that stopped, a decision that waits, a model that
//! changed, halfway and the end. Kern writes them from the board, with a fixed
//! text the app shows in the user's language, so they cost no tokens. When
//! every task is done the Coordinator sums up the session in a short turn.

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use protocol::{
    BoardColumnInfo, BoardResult, COORDINATOR_NOTICE_PREFIX, CoordinatorNotice,
    CoordinatorNoticeItem,
};
use store::Store;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::chat::ChatService;

/// Start of the hidden message that asks the Coordinator for the summary.
pub const SUMMARY_PREFIX: &str = "[kern:summary]";

/// Changes that land together become one message.
const SETTLE: Duration = Duration::from_millis(400);

/// Follows the tasks that changed and tells their sessions' chats what is new.
pub async fn run(
    mut changed: UnboundedReceiver<String>,
    store: Store,
    engine: engine::EngineHandle,
    chats: ChatService,
) {
    while let Some(first) = changed.recv().await {
        tokio::time::sleep(SETTLE).await;
        let mut features = BTreeSet::from([first]);
        while let Ok(more) = changed.try_recv() {
            features.insert(more);
        }
        let mut threads = BTreeSet::new();
        for feature_id in &features {
            if let Ok(thread) = store.thread_of_feature(feature_id).await
                && let Some(chat_id) = thread.chat_id
            {
                threads.insert((thread.id, chat_id));
            }
        }
        for (thread_id, chat_id) in threads {
            tell(&engine, &chats, &thread_id, &chat_id).await;
        }
    }
}

async fn tell(engine: &engine::EngineHandle, chats: &ChatService, thread_id: &str, chat_id: &str) {
    let items = match engine.thread_notices(thread_id).await {
        Ok(items) => items,
        Err(err) => {
            tracing::warn!(error = %err, "could not read the board of the session");
            return;
        }
    };
    if items.is_empty() {
        return;
    }
    let summary = if items.iter().any(is_all_done) {
        engine
            .thread_board(thread_id)
            .await
            .ok()
            .map(|board| summary_prompt(&board))
    } else {
        None
    };
    chats.tell_progress(chat_id, items, summary).await;
}

pub fn is_all_done(item: &CoordinatorNoticeItem) -> bool {
    matches!(item.notice, CoordinatorNotice::AllDone { .. })
}

/// The keys the chat already told, read from its notice messages.
pub fn told_keys<'a>(texts: impl Iterator<Item = &'a str>) -> HashSet<String> {
    texts
        .filter_map(|text| text.strip_prefix(COORDINATOR_NOTICE_PREFIX))
        .filter_map(|json| serde_json::from_str::<Vec<CoordinatorNoticeItem>>(json).ok())
        .flatten()
        .map(|item| item.key)
        .collect()
}

/// The text of the system message that carries `items`.
pub fn notice_message(items: &serde_json::Value) -> String {
    format!("{COORDINATOR_NOTICE_PREFIX}{items}")
}

/// What the Coordinator is asked once every task is done.
pub fn summary_prompt(board: &BoardResult) -> String {
    let mut text = format!(
        "{SUMMARY_PREFIX} Every task of this session is done. In a few lines, tell the user what was done, list the pull requests and say what is left, if anything. Do not change any file or start new work.\nThe tasks:"
    );
    for card in &board.cards {
        let state = if card.column == BoardColumnInfo::Done {
            "done"
        } else {
            "not done"
        };
        text.push_str(&format!("\n- {} ({state})", card.feature.title));
        if !card.pr_urls.is_empty() {
            text.push_str(&format!(": {}", card.pr_urls.join(", ")));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_told_come_from_the_notice_messages_only() {
        let told = notice_message(&serde_json::json!([
            { "key": "pr:a", "notice": { "type": "pull_request_open", "task": "A", "urls": [] } },
            { "key": "halfway:4", "notice": { "type": "halfway", "finished": 2, "total": 4 } }
        ]));
        let keys = told_keys(
            [
                told.as_str(),
                "pr:b is not a notice",
                "[kern:notice] not json",
            ]
            .into_iter(),
        );
        assert_eq!(
            keys,
            HashSet::from(["pr:a".to_owned(), "halfway:4".to_owned()])
        );
    }
}
