#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use store::{
    ChatPermission, NewChat, NewRepository, NewWorkspace, ProjectUpdate, RepoCommands, RepoStack,
    Store, StoreError, TaskTarget, UpsertFeatureWorktree,
};

const REPOS_MIGRATION: i64 = 17;

/// A database with projects and threads from before projects had repositories.
async fn create_previous_database(db_path: &Path) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let partial = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(&source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let version: i64 = name.split('_').next().unwrap().parse().unwrap();
        if version < REPOS_MIGRATION {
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
        "INSERT INTO repositories (id, workspace_id, name, path, stack, created_at, updated_at)
         VALUES ('api', 'ws-1', 'api', '/x/api', 'rust', $now, $now),
                ('web', 'ws-1', 'web', '/x/web', 'rust', $now, $now),
                ('other', 'ws-2', 'other', '/x/other', 'rust', $now, $now)",
        "INSERT INTO projects (id, workspace_id, name, goal, is_general, created_at, updated_at)
         VALUES ('gen-1', 'ws-1', 'General', NULL, 1, $now, $now),
                ('pagos', 'ws-1', 'Pagos', 'Cobrar', 0, $now, $now),
                ('gen-2', 'ws-2', 'General', NULL, 1, $now, $now)",
        "INSERT INTO chats (id, workspace_id, repo_id, provider, permission, title, working_dir, status, created_at, updated_at)
         VALUES ('chat-1', 'ws-1', 'api', 'fake', 'read_only', 'Charla', '/x', 'idle', $now, $now),
                ('chat-2', 'ws-1', NULL, 'fake', 'read_only', 'Pregunta', '/x', 'idle', $now, $now)",
        "INSERT INTO features (id, workspace_id, readable_id, title, description, status, current_step, workflow_started_at, created_at, updated_at)
         VALUES ('feat-1', 'ws-1', 'FEAT-001', 'Cobros', 'd', 'paused', 'developer', $now, $now, $now),
                ('feat-2', 'ws-1', 'FEAT-002', 'Sola', 'd', 'completed', NULL, $now, $now, $now)",
        "INSERT INTO threads (id, project_id, chat_id, feature_id, task_context, created_at)
         VALUES ('t-1', 'pagos', 'chat-1', 'feat-1', 'User: quiero cobrar', $now),
                ('t-2', 'gen-1', NULL, 'feat-2', NULL, $now),
                ('t-3', 'pagos', 'chat-2', NULL, NULL, $now)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(
            statement.replace("$now", "'2024-01-01T00:00:00.000Z'"),
        ))
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
}

#[tokio::test]
async fn migrating_keeps_the_threads_and_gives_each_project_the_repos_of_its_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    create_previous_database(&db_path).await;
    let store = Store::open(&db_path).await.unwrap();

    for (project, repos) in [
        ("gen-1", vec!["api", "web"]),
        ("pagos", vec!["api", "web"]),
        ("gen-2", vec!["other"]),
    ] {
        assert_eq!(
            store.get_project(project).await.unwrap().repo_ids,
            repos,
            "{project}"
        );
    }
    for (id, project, chat, tasks) in [
        ("t-1", "pagos", Some("chat-1"), vec!["feat-1"]),
        ("t-2", "gen-1", None, vec!["feat-2"]),
        ("t-3", "pagos", Some("chat-2"), vec![]),
    ] {
        let thread = store.get_thread(id).await.unwrap();
        assert_eq!(thread.project_id, project);
        assert_eq!(thread.chat_id.as_deref(), chat);
        assert_eq!(thread.feature_ids, tasks);
    }
    assert_eq!(
        store.task_conversation("feat-1").await.unwrap().as_deref(),
        Some("User: quiero cobrar")
    );
    assert_eq!(store.get_feature("feat-1").await.unwrap().status, "paused");
    let broken = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(store.pool())
        .await
        .unwrap();
    assert!(broken.is_empty());

    // The rebuilt tables take new rows.
    let (second, _) = store
        .create_running_feature_in(
            TaskTarget::Thread("t-1"),
            "Otra",
            "d",
            "setter",
            1_700_000_000_000,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_thread("t-1").await.unwrap().feature_ids,
        ["feat-1", second.id.as_str()]
    );
}

fn repo(name: &str) -> NewRepository {
    NewRepository {
        name: name.to_owned(),
        path: format!("/x/{name}"),
        stack: RepoStack::Rust,
        package_manager: None,
        commands: RepoCommands::default(),
        port: None,
        env_files: vec![],
    }
}

struct Fixture {
    store: Store,
    workspace: String,
    api: String,
    web: String,
    _dir: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let created = store
        .create_workspace(NewWorkspace {
            name: "Trabajo".to_owned(),
            root_path: Some("/x".to_owned()),
            repositories: vec![repo("api"), repo("web")],
        })
        .await
        .unwrap();
    Fixture {
        store,
        workspace: created.workspace.id,
        api: created.repositories[0].id.clone(),
        web: created.repositories[1].id.clone(),
        _dir: dir,
    }
}

async fn visible_repos(store: &Store, feature_id: &str) -> Vec<String> {
    let seen = store.feature_workspace(feature_id).await.unwrap();
    seen.repositories.into_iter().map(|repo| repo.id).collect()
}

#[tokio::test]
async fn a_task_sees_the_repos_of_its_project_and_keeps_those_it_works_on() {
    let Fixture {
        store,
        workspace,
        api,
        web,
        _dir,
    } = fixture().await;
    let project = store
        .create_project(&workspace, "Panel", None, Some(std::slice::from_ref(&web)))
        .await
        .unwrap();
    let (task, _) = store
        .create_running_feature_in(
            TaskTarget::Project(&project.id),
            "Task",
            "d",
            "setter",
            1_700_000_000_000,
        )
        .await
        .unwrap();
    let seen = store.feature_workspace(&task.id).await.unwrap();
    assert_eq!(visible_repos(&store, &task.id).await, [web.as_str()]);
    assert_eq!(
        seen.workspace.root_path, None,
        "the root holds the repositories of other projects"
    );

    store
        .upsert_feature_worktree(UpsertFeatureWorktree {
            feature_id: task.id.clone(),
            repo_id: web.clone(),
            path: "/wt/web".to_owned(),
            branch: "kern/x".to_owned(),
            base_branch: "main".to_owned(),
            base_sha: "abc".to_owned(),
            manifest_fingerprint: String::new(),
            state: store::WorktreeState::Active,
        })
        .await
        .unwrap();
    let only_api = ProjectUpdate {
        repo_ids: Some(vec![api.clone()]),
        ..ProjectUpdate::default()
    };
    store.update_project(&project.id, only_api).await.unwrap();
    assert_eq!(visible_repos(&store, &task.id).await, [api, web]);
}

#[tokio::test]
async fn a_chat_stays_in_projects_that_have_its_repo() {
    let Fixture {
        store,
        workspace,
        api,
        web,
        _dir,
    } = fixture().await;
    let with_api = store
        .create_project(&workspace, "Api", None, Some(std::slice::from_ref(&api)))
        .await
        .unwrap();
    let with_web = store
        .create_project(&workspace, "Web", None, Some(std::slice::from_ref(&web)))
        .await
        .unwrap();
    let chat = NewChat {
        id: None,
        workspace_id: Some(workspace.clone()),
        repo_id: Some(api.clone()),
        provider: "fake".to_owned(),
        model: None,
        effort: None,
        permission: ChatPermission::ReadOnly,
        title: "Charla".to_owned(),
        working_dir: "/x/api".to_owned(),
        worktree_branch: None,
    };
    assert!(matches!(
        store
            .create_chat_in_project(chat.clone(), Some(&with_web.id))
            .await,
        Err(StoreError::InvalidData(_))
    ));
    let chat = store
        .create_chat_in_project(chat, Some(&with_api.id))
        .await
        .unwrap();
    let thread = store.thread_of_chat(&chat.id).await.unwrap();
    assert!(matches!(
        store.move_thread(&thread.id, &with_web.id).await,
        Err(StoreError::InvalidData(_))
    ));

    // General dropped the repo, and it gets it back with the threads of a deleted project.
    let general = store.list_projects(&workspace).await.unwrap().remove(0);
    let empty = ProjectUpdate {
        repo_ids: Some(vec![]),
        ..ProjectUpdate::default()
    };
    store.update_project(&general.id, empty).await.unwrap();
    assert_eq!(store.delete_project(&with_api.id).await.unwrap(), 1);
    let general = store.get_project(&general.id).await.unwrap();
    assert_eq!(general.repo_ids, [api.as_str()]);
    assert_eq!(
        store.get_thread(&thread.id).await.unwrap().project_id,
        general.id
    );
    assert_eq!(store.list_repositories(&workspace).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_project_refuses_repos_of_another_workspace() {
    let Fixture {
        store,
        workspace,
        _dir,
        ..
    } = fixture().await;
    let other = store
        .create_workspace(NewWorkspace {
            name: "Personal".to_owned(),
            root_path: None,
            repositories: vec![repo("blog")],
        })
        .await
        .unwrap();
    let foreign = [other.repositories[0].id.clone()];
    assert!(matches!(
        store
            .create_project(&workspace, "Mezcla", None, Some(&foreign))
            .await,
        Err(StoreError::NotFound(_))
    ));
    assert_eq!(store.list_projects(&workspace).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_repo_outside_the_folder_of_the_workspace_leaves_the_task_without_a_root() {
    let Fixture {
        store,
        workspace,
        _dir,
        ..
    } = fixture().await;
    let project = store
        .create_project(&workspace, "Todo", None, None)
        .await
        .unwrap();
    let (task, _) = store
        .create_running_feature_in(
            TaskTarget::Project(&project.id),
            "Task",
            "d",
            "setter",
            1_700_000_000_000,
        )
        .await
        .unwrap();
    let seen = store.feature_workspace(&task.id).await.unwrap();
    assert_eq!(seen.workspace.root_path.as_deref(), Some("/x"));

    let outside = NewRepository {
        path: "/elsewhere/docs".to_owned(),
        ..repo("docs")
    };
    store
        .add_repository_in(&workspace, Some(&project.id), outside)
        .await
        .unwrap();
    let seen = store.feature_workspace(&task.id).await.unwrap();
    assert_eq!(seen.repositories.len(), 3);
    assert_eq!(seen.workspace.root_path, None);
}
