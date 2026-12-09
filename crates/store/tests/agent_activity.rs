#![allow(clippy::unwrap_used, clippy::expect_used)]

use store::{
    ChatPermission, NewChat, NewFeature, NewWorkspace, Store, StoreError, UpdateWorkspace,
};

fn idle_timeout(seconds: u32) -> UpdateWorkspace {
    UpdateWorkspace {
        agent_idle_timeout_seconds: Some(seconds),
        ..UpdateWorkspace::default()
    }
}

#[tokio::test]
async fn the_idle_timeout_is_kept_per_workspace_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kern.db");
    let store = Store::open(&path).await.unwrap();
    let new = |name: &str| NewWorkspace {
        name: name.to_owned(),
        root_path: None,
        repositories: vec![],
    };
    let one = store.create_workspace(new("One")).await.unwrap().workspace;
    let two = store.create_workspace(new("Two")).await.unwrap().workspace;
    assert_eq!(one.agent_idle_timeout_seconds, 600);

    store
        .update_workspace(&one.id, idle_timeout(900))
        .await
        .unwrap();
    for rejected in [0, 60, 120] {
        let result = store
            .update_workspace(&one.id, idle_timeout(rejected))
            .await;
        assert!(
            matches!(result, Err(StoreError::InvalidData(_))),
            "{rejected}"
        );
    }
    // An update that says nothing about the timeout keeps it.
    store
        .update_workspace(&one.id, UpdateWorkspace::default())
        .await
        .unwrap();
    store.close().await;

    let store = Store::open(&path).await.unwrap();
    let read = |id: String| {
        let store = store.clone();
        async move {
            store
                .get_workspace(&id)
                .await
                .unwrap()
                .workspace
                .agent_idle_timeout_seconds
        }
    };
    assert_eq!(read(one.id).await, 900);
    assert_eq!(read(two.id).await, 600);
}

fn batch(kinds: &[&str]) -> Vec<(String, String)> {
    kinds
        .iter()
        .map(|kind| ((*kind).to_owned(), "{}".to_owned()))
        .collect()
}

#[tokio::test]
async fn a_batch_of_events_is_stored_whole_in_order_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "W".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap()
        .workspace;
    let feature = store
        .create_feature(NewFeature {
            workspace_id: workspace.id,
            title: "F".to_owned(),
            description: String::new(),
            status: "draft".to_owned(),
            current_step: None,
        })
        .await
        .unwrap();
    let chat = store
        .create_chat(NewChat {
            id: None,
            workspace_id: None,
            repo_id: None,
            provider: "fake".to_owned(),
            model: None,
            effort: None,
            permission: ChatPermission::ReadOnly,
            title: "C".to_owned(),
            working_dir: dir.path().to_string_lossy().into_owned(),
            worktree_branch: None,
        })
        .await
        .unwrap();
    // Makes the second row of a batch fail.
    for table in ["chat_events", "feature_events"] {
        let trigger = format!(
            "CREATE TRIGGER reject_{table} BEFORE INSERT ON {table}
             WHEN NEW.kind = 'rejected' BEGIN SELECT RAISE(ABORT, 'rejected'); END"
        );
        sqlx::query(sqlx::AssertSqlSafe(trigger))
            .execute(store.pool())
            .await
            .unwrap();
    }
    let before = store.list_feature_events(&feature.id).await.unwrap().len();

    for kinds in [["one", "two"], ["three", "four"]] {
        store
            .append_chat_events(&chat.id, &batch(&kinds))
            .await
            .unwrap();
        store
            .append_feature_events(&feature.id, &batch(&kinds))
            .await
            .unwrap();
    }
    let broken = batch(&["five", "rejected"]);
    assert!(store.append_chat_events(&chat.id, &broken).await.is_err());
    assert!(
        store
            .append_feature_events(&feature.id, &broken)
            .await
            .is_err()
    );

    let kinds = ["one", "two", "three", "four"];
    let chat_rows = store.list_chat_events(&chat.id).await.unwrap();
    assert_eq!(
        chat_rows
            .iter()
            .map(|row| (row.seq, row.kind.as_str()))
            .collect::<Vec<_>>(),
        (1..).zip(kinds).collect::<Vec<_>>()
    );
    let feature_rows = store.list_feature_events(&feature.id).await.unwrap();
    assert_eq!(
        feature_rows[before..]
            .iter()
            .map(|row| row.kind.as_str())
            .collect::<Vec<_>>(),
        kinds
    );
    assert!(
        feature_rows
            .windows(2)
            .all(|pair| pair[1].seq == pair[0].seq + 1)
    );
}
