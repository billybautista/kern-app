#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use store::{
    ChatMessageRole, ChatMessageState, ChatPermission, NewChat, NewWorkspace, Store, StoreError,
    TaskTarget,
};

const PROJECTS_MIGRATION: i64 = 15;
const OLD: &str = "2024-01-01T00:00:00.000Z";

/// A database from before projects, with chats and features in different states.
async fn create_database_without_projects(db_path: &Path) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let partial = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(&source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let version: i64 = name.split('_').next().unwrap().parse().unwrap();
        if version < PROJECTS_MIGRATION {
            std::fs::copy(&path, partial.path().join(name)).unwrap();
        }
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(db_path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(partial.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    for statement in [
        "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
         VALUES ('ws-1', 'Uno', NULL, 3, $now, $now), ('ws-2', 'Dos', NULL, 1, $now, $now)",
        "INSERT INTO chats (id, workspace_id, provider, permission, title, working_dir, status, created_at, updated_at)
         VALUES ('chat-1', 'ws-1', 'fake', 'read_only', 'Charla', '/x', 'idle', $now, $now),
                ('chat-old', 'ws-1', 'fake', 'read_only', 'Vieja', '/x', 'archived', $now, $now),
                ('chat-loose', NULL, 'fake', 'read_only', 'Suelta', '/x', 'idle', $now, $now)",
        "INSERT INTO chat_messages (id, chat_id, seq, role, text, state, created_at)
         VALUES ('m-1', 'chat-1', 1, 'user', 'hola', 'sent', $now),
                ('m-2', 'chat-1', 2, 'assistant', 'qué tal', 'final', $now)",
        "INSERT INTO features (id, workspace_id, readable_id, title, description, status, current_step, workflow_started_at, created_at, updated_at)
         VALUES ('feat-1', 'ws-1', 'FEAT-001', 'En curso', 'd', 'paused', 'developer', $now, $now, $now),
                ('feat-2', 'ws-1', 'FEAT-002', 'Lista', 'd', 'completed', NULL, $now, $now, $now)",
        "INSERT INTO feature_events (id, feature_id, seq, kind, payload_json, created_at)
         VALUES ('e-1', 'feat-1', 1, 'feature_started', '{}', $now)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(statement.replace("$now", &format!("'{OLD}'"))))
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;
}

#[tokio::test]
async fn migrating_puts_chats_and_features_in_general_with_their_state() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    create_database_without_projects(&db_path).await;
    let store = Store::open(&db_path).await.unwrap();

    for workspace in ["ws-1", "ws-2"] {
        let projects = store.list_projects(workspace).await.unwrap();
        assert_eq!(projects.len(), 1, "{workspace}");
        assert!(projects[0].is_general);
    }
    let general = store.list_projects("ws-1").await.unwrap().remove(0);
    let threads = store.list_threads(&general.id, true).await.unwrap();
    assert_eq!(threads.len(), 4);
    let visible = store.list_threads(&general.id, false).await.unwrap();
    assert_eq!(visible.len(), 3, "the archived chat stays archived");

    let chat = store.thread_of_chat("chat-1").await.unwrap();
    assert_eq!((chat.title.as_str(), chat.feature_ids), ("Charla", vec![]));
    let page = store
        .list_chat_messages_page("chat-1", None, 50)
        .await
        .unwrap();
    let texts: Vec<_> = page.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["hola", "qué tal"]);

    let task = store.thread_of_feature("feat-1").await.unwrap();
    assert_eq!((task.title.as_str(), task.chat_id), ("En curso", None));
    let feature = store.get_feature("feat-1").await.unwrap();
    assert_eq!(feature.status, "paused");
    assert_eq!(feature.current_step.as_deref(), Some("developer"));
    let events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM feature_events WHERE feature_id = 'feat-1'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(events, 1);
    assert_eq!(
        store.get_feature("feat-2").await.unwrap().status,
        "completed"
    );

    // A chat without a workspace has no project, and it is not lost.
    assert_eq!(store.get_chat("chat-loose").await.unwrap().title, "Suelta");
    assert!(matches!(
        store.thread_of_chat("chat-loose").await,
        Err(StoreError::NotFound(_))
    ));
}

async fn open_with_workspace(dir: &Path) -> (Store, String) {
    let store = Store::open(&dir.join("kern.db")).await.unwrap();
    let id = add_workspace(&store, "Uno").await;
    (store, id)
}

async fn add_workspace(store: &Store, name: &str) -> String {
    let created = store
        .create_workspace(NewWorkspace {
            name: name.to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap();
    created.workspace.id
}

async fn add_chat(store: &Store, workspace_id: &str, project_id: Option<&str>) -> String {
    let chat = store
        .create_chat_in_project(
            NewChat {
                id: None,
                workspace_id: Some(workspace_id.to_owned()),
                repo_id: None,
                provider: "fake".to_owned(),
                model: None,
                effort: None,
                permission: ChatPermission::ReadOnly,
                title: "Charla".to_owned(),
                working_dir: "/x".to_owned(),
                worktree_branch: None,
            },
            project_id,
        )
        .await
        .unwrap();
    store.thread_of_chat(&chat.id).await.unwrap().id
}

async fn add_task(store: &Store, target: TaskTarget<'_>) -> Result<String, StoreError> {
    store
        .create_running_feature_in(target, "Task", "d", "setter", 1_700_000_000_000)
        .await
        .map(|(feature, _)| feature.id)
}

async fn mark_started(store: &Store, feature_id: &str) {
    sqlx::query("UPDATE features SET workflow_started_at = ? WHERE id = ?")
        .bind(OLD)
        .bind(feature_id)
        .execute(store.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_thread_gives_its_conversation_to_each_of_its_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let (store, workspace) = open_with_workspace(dir.path()).await;
    let project = store
        .create_project(&workspace, "Pagos", Some("Cobrar"), None)
        .await
        .unwrap();
    let thread = add_chat(&store, &workspace, Some(&project.id)).await;
    let chat = store.get_thread(&thread).await.unwrap().chat_id.unwrap();
    for (role, text, state) in [
        (
            ChatMessageRole::User,
            "quiero cobrar",
            ChatMessageState::Sent,
        ),
        (
            ChatMessageRole::Assistant,
            "con tarjeta",
            ChatMessageState::Final,
        ),
        (
            ChatMessageRole::User,
            "sin enviar",
            ChatMessageState::Queued,
        ),
    ] {
        store
            .append_chat_message(&chat, role, text, state, None)
            .await
            .unwrap();
    }

    let task = add_task(&store, TaskTarget::Thread(&thread)).await.unwrap();
    let linked = store.get_thread(&thread).await.unwrap();
    assert_eq!(linked.feature_ids, [task.as_str()]);
    assert_eq!(linked.project_id, project.id);
    assert_eq!(
        store.task_conversation(&task).await.unwrap().as_deref(),
        Some("User: quiero cobrar\n\nAgent: con tarjeta")
    );

    store
        .append_chat_message(
            &chat,
            ChatMessageRole::User,
            "y con efectivo",
            ChatMessageState::Sent,
            None,
        )
        .await
        .unwrap();
    let second = add_task(&store, TaskTarget::Thread(&thread)).await.unwrap();
    let linked = store.get_thread(&thread).await.unwrap();
    assert_eq!(linked.feature_ids, [task.as_str(), second.as_str()]);
    assert_eq!(linked.title, "Charla");
    let context = store.task_conversation(&second).await.unwrap().unwrap();
    assert!(context.ends_with("y con efectivo"));
    assert_eq!(
        store.task_conversation(&task).await.unwrap().as_deref(),
        Some("User: quiero cobrar\n\nAgent: con tarjeta"),
        "a task keeps the conversation it was created with"
    );
    assert_eq!(store.thread_of_feature(&second).await.unwrap().id, thread);

    let alone = add_task(&store, TaskTarget::Project(&project.id))
        .await
        .unwrap();
    assert_eq!(store.task_conversation(&alone).await.unwrap(), None);
}

#[tokio::test]
async fn general_stays_and_a_started_task_keeps_its_project() {
    let dir = tempfile::tempdir().unwrap();
    let (store, workspace) = open_with_workspace(dir.path()).await;
    let general = store.list_projects(&workspace).await.unwrap().remove(0);
    assert!(matches!(
        store.delete_project(&general.id).await,
        Err(StoreError::InvalidState(_))
    ));

    let project = store
        .create_project(&workspace, "Pagos", None, None)
        .await
        .unwrap();
    let task = add_task(&store, TaskTarget::Workspace(&workspace))
        .await
        .unwrap();
    let thread = store.thread_of_feature(&task).await.unwrap();
    assert_eq!(thread.project_id, general.id);
    let moved = store.move_thread(&thread.id, &project.id).await.unwrap();
    assert_eq!(moved.project_id, project.id);

    mark_started(&store, &task).await;
    assert!(matches!(
        store.move_thread(&thread.id, &general.id).await,
        Err(StoreError::InvalidState(_))
    ));
    assert!(matches!(
        store.delete_project(&project.id).await,
        Err(StoreError::InvalidState(_))
    ));
    assert_eq!(
        store.get_thread(&thread.id).await.unwrap().project_id,
        project.id
    );
}

#[tokio::test]
async fn deleting_a_project_moves_its_threads_to_general() {
    let dir = tempfile::tempdir().unwrap();
    let (store, workspace) = open_with_workspace(dir.path()).await;
    let general = store.list_projects(&workspace).await.unwrap().remove(0);
    let project = store
        .create_project(&workspace, "Pagos", None, None)
        .await
        .unwrap();
    let thread = add_chat(&store, &workspace, Some(&project.id)).await;

    assert_eq!(store.delete_project(&project.id).await.unwrap(), 1);
    assert_eq!(
        store.get_thread(&thread).await.unwrap().project_id,
        general.id
    );
    assert!(matches!(
        store.get_project(&project.id).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_thread_does_not_leave_its_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (store, workspace) = open_with_workspace(dir.path()).await;
    let other = add_workspace(&store, "Dos").await;
    let foreign = store.list_projects(&other).await.unwrap().remove(0);
    let thread = add_chat(&store, &workspace, None).await;
    assert!(matches!(
        store.move_thread(&thread, &foreign.id).await,
        Err(StoreError::InvalidData(_))
    ));
}

#[tokio::test]
async fn deleting_a_thread_removes_its_chat_and_tasks_unless_one_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let (store, workspace) = open_with_workspace(dir.path()).await;
    let thread = add_chat(&store, &workspace, None).await;
    let task = add_task(&store, TaskTarget::Thread(&thread)).await.unwrap();
    let chat = store.get_thread(&thread).await.unwrap().chat_id.unwrap();

    mark_started(&store, &task).await;
    assert!(matches!(
        store.delete_thread(&thread).await,
        Err(StoreError::InvalidState(_))
    ));

    sqlx::query("UPDATE features SET status = 'completed' WHERE id = ?")
        .bind(&task)
        .execute(store.pool())
        .await
        .unwrap();
    assert_eq!(store.delete_thread(&thread).await.unwrap(), 1);
    assert!(matches!(
        store.get_thread(&thread).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.get_chat(&chat).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.get_feature(&task).await,
        Err(StoreError::NotFound(_))
    ));
}
