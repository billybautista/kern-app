#![allow(clippy::unwrap_used, clippy::expect_used)]

use store::{MemoryStatus, NewWorkspace, Store};
use tempfile::TempDir;

async fn store_with_project() -> (TempDir, Store, String) {
    let dir = TempDir::new().expect("tempdir");
    let store = Store::open(&dir.path().join("kern.db"))
        .await
        .expect("store");
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "W".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .expect("workspace")
        .workspace;
    let project = store
        .list_projects(&workspace.id)
        .await
        .expect("projects")
        .remove(0);
    (dir, store, project.id)
}

#[tokio::test]
async fn context_is_saved_trimmed_and_cleared_when_empty() {
    let (_dir, store, project) = store_with_project().await;
    store
        .set_project_context(&project, "  usa Dexie  ")
        .await
        .expect("set");
    assert_eq!(
        store.project_context(&project).await.expect("get"),
        "usa Dexie"
    );
    store
        .set_project_context(&project, " ")
        .await
        .expect("clear");
    assert_eq!(store.project_context(&project).await.expect("get"), "");
}

#[tokio::test]
async fn a_proposal_waits_and_a_duplicate_is_ignored() {
    let (_dir, store, project) = store_with_project().await;
    let first = store
        .add_project_memory(&project, "Usa pnpm", MemoryStatus::Proposed, None)
        .await
        .expect("add");
    let id = first.expect("stored").id;
    let again = store
        .add_project_memory(&project, "usa PNPM", MemoryStatus::Proposed, None)
        .await
        .expect("add");
    assert!(again.is_none());
    store
        .decide_project_memory(&id, true)
        .await
        .expect("accept");
    let memories = store.list_project_memories(&project).await.expect("list");
    assert_eq!(memories[0].status, MemoryStatus::Accepted);
    store
        .decide_project_memory(&id, false)
        .await
        .expect("remove");
    assert!(
        store
            .list_project_memories(&project)
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn notes_are_created_updated_and_deleted() {
    let (_dir, store, project) = store_with_project().await;
    let note = store
        .save_project_note(&project, None, "Deploy", "vercel", false)
        .await
        .expect("create");
    let updated = store
        .save_project_note(&project, Some(&note.id), "Deploy", "netlify", true)
        .await
        .expect("update");
    assert!(updated.shared);
    assert_eq!(updated.body, "netlify");
    store.delete_project_note(&note.id).await.expect("delete");
    assert!(
        store
            .list_project_notes(&project)
            .await
            .expect("list")
            .is_empty()
    );
}
