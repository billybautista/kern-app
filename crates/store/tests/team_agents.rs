#![allow(clippy::unwrap_used, clippy::expect_used)]

use store::{ModelRefRecord, NewWorkspace, RoleSettingRecord, Store, StoreError, TeamAgentInput};
use tempfile::TempDir;

async fn workspace() -> (TempDir, Store, String, String) {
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
    (dir, store, workspace.id, project.id)
}

fn model(provider: &str, model: Option<&str>) -> ModelRefRecord {
    ModelRefRecord {
        provider: provider.to_owned(),
        model: model.map(str::to_owned),
    }
}

fn dev(name: &str, specialty: &str) -> TeamAgentInput {
    TeamAgentInput {
        id: None,
        name: name.to_owned(),
        role: "dev".to_owned(),
        specialty: specialty.to_owned(),
        rules: vec!["Tests first".to_owned()],
        model_chain: vec![model("codex", Some("gpt-5")), model("claude", None)],
    }
}

#[tokio::test]
async fn a_new_workspace_gets_one_agent_per_role_on_its_old_role_models() {
    let (_dir, store, workspace, _) = workspace().await;
    store
        .replace_workspace_role_settings(
            &workspace,
            &[RoleSettingRecord {
                role_id: "architect".to_owned(),
                provider_id: "codex".to_owned(),
                model_id: Some("gpt-5".to_owned()),
                permissions: None,
            }],
        )
        .await
        .unwrap();

    let team = store.list_workspace_agents(&workspace).await.unwrap();
    let roles: Vec<_> = team.iter().map(|agent| agent.role.as_str()).collect();
    assert_eq!(roles, ["pm", "tech_lead", "dev"]);
    assert_eq!(team[0].model_chain, [model("claude", None)]);
    assert_eq!(team[1].model_chain, [model("codex", Some("gpt-5"))]);

    // Reading again does not seed twice.
    assert_eq!(
        store.list_workspace_agents(&workspace).await.unwrap().len(),
        3
    );
}

#[tokio::test]
async fn agents_are_created_changed_and_kept_in_order() {
    let (_dir, store, workspace, _) = workspace().await;
    let front = store
        .save_workspace_agent(&workspace, dev("Ana", "frontend"))
        .await
        .unwrap();
    let back = store
        .save_workspace_agent(&workspace, dev("Bruno", "backend"))
        .await
        .unwrap();
    assert!(back.position > front.position);
    assert_eq!(front.rules, ["Tests first"]);
    assert_eq!(front.model_chain.len(), 2);

    let mut changed = dev("Ana María", "frontend");
    changed.id = Some(front.id.clone());
    changed.model_chain = vec![model("claude", Some("opus"))];
    let saved = store
        .save_workspace_agent(&workspace, changed)
        .await
        .unwrap();
    assert_eq!(saved.name, "Ana María");
    assert_eq!(saved.model_chain, [model("claude", Some("opus"))]);

    let devs: Vec<_> = store
        .list_workspace_agents(&workspace)
        .await
        .unwrap()
        .into_iter()
        .filter(|agent| agent.role == "dev")
        .map(|agent| agent.name)
        .collect();
    assert_eq!(devs, ["Dev", "Ana María", "Bruno"]);
}

#[tokio::test]
async fn the_team_never_loses_its_last_agent_of_a_role() {
    let (_dir, store, workspace, _) = workspace().await;
    let team = store.list_workspace_agents(&workspace).await.unwrap();
    let pm = team.iter().find(|agent| agent.role == "pm").unwrap();

    let err = store.delete_workspace_agent(&workspace, &pm.id).await;
    assert!(matches!(err, Err(StoreError::InvalidData(_))));

    let mut to_dev = dev("PM", "");
    to_dev.id = Some(pm.id.clone());
    let err = store.save_workspace_agent(&workspace, to_dev).await;
    assert!(matches!(err, Err(StoreError::InvalidData(_))));

    let extra = store
        .save_workspace_agent(&workspace, dev("Ana", "frontend"))
        .await
        .unwrap();
    store
        .delete_workspace_agent(&workspace, &extra.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_agent_needs_a_name_a_known_role_and_a_model() {
    let (_dir, store, workspace, _) = workspace().await;
    let mut no_name = dev(" ", "");
    no_name.name = " ".to_owned();
    let mut bad_role = dev("X", "");
    bad_role.role = "qa".to_owned();
    let mut no_model = dev("X", "");
    no_model.model_chain.clear();
    for input in [no_name, bad_role, no_model] {
        let err = store.save_workspace_agent(&workspace, input).await;
        assert!(matches!(err, Err(StoreError::InvalidData(_))), "{err:?}");
    }
}

#[tokio::test]
async fn a_project_adds_and_clears_rules_per_agent() {
    let (_dir, store, workspace, project) = workspace().await;
    let team = store.list_workspace_agents(&workspace).await.unwrap();
    let dev = team.iter().find(|agent| agent.role == "dev").unwrap();

    store
        .set_project_agent_rules(&project, &dev.id, &["Use pnpm".to_owned()])
        .await
        .unwrap();
    assert_eq!(
        store.list_project_agent_rules(&project).await.unwrap(),
        [(dev.id.clone(), vec!["Use pnpm".to_owned()])]
    );

    store
        .set_project_agent_rules(&project, &dev.id, &[])
        .await
        .unwrap();
    assert!(
        store
            .list_project_agent_rules(&project)
            .await
            .unwrap()
            .is_empty()
    );
}
