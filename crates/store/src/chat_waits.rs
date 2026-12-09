//! The wait for the user's answer about uncommitted changes (migration 0025).

use crate::chats::{ChatMessageRecord, ChatMessageRole, ChatMessageState, append_chat_message_tx};
use crate::db::{Store, now_rfc3339};
use crate::error::StoreError;

impl Store {
    /// Records that the chat waits for the user and tells them why, in one transaction.
    pub async fn begin_chat_confirmation_wait(
        &self,
        chat_id: &str,
        notice: &str,
    ) -> Result<ChatMessageRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        sqlx::query(
            "INSERT INTO chat_confirmation_waits (chat_id, created_at) VALUES (?, ?)
             ON CONFLICT(chat_id) DO NOTHING",
        )
        .bind(chat_id)
        .bind(now_rfc3339())
        .execute(&mut *tx)
        .await?;
        let notice = append_chat_message_tx(
            &mut tx,
            chat_id,
            ChatMessageRole::System,
            notice,
            ChatMessageState::Final,
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(notice)
    }

    /// Saves the user's message and clears the wait it answers, in one transaction.
    /// The flag says whether the chat was waiting.
    pub async fn append_user_message_answering_wait(
        &self,
        chat_id: &str,
        text: &str,
        state: ChatMessageState,
        turn_id: Option<&str>,
    ) -> Result<(ChatMessageRecord, bool), StoreError> {
        let mut tx = self.begin_write().await?;
        let cleared = sqlx::query("DELETE FROM chat_confirmation_waits WHERE chat_id = ?")
            .bind(chat_id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
        let message = append_chat_message_tx(
            &mut tx,
            chat_id,
            ChatMessageRole::User,
            text,
            state,
            turn_id,
        )
        .await?;
        tx.commit().await?;
        Ok((message, cleared))
    }

    pub async fn chat_waits_for_confirmation(&self, chat_id: &str) -> Result<bool, StoreError> {
        let found: Option<String> =
            sqlx::query_scalar("SELECT chat_id FROM chat_confirmation_waits WHERE chat_id = ?")
                .bind(chat_id)
                .fetch_optional(self.pool())
                .await?;
        Ok(found.is_some())
    }

    pub async fn list_chat_confirmation_waits(&self) -> Result<Vec<String>, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT chat_id FROM chat_confirmation_waits ORDER BY chat_id")
                .fetch_all(self.pool())
                .await?,
        )
    }
}
