//! The team plays the workflow: each agent of a workflow is one agent of the
//! workspace team, with its models and its rules by layer (agent, project,
//! session).

use std::collections::BTreeMap;

use protocol::{AgentAdvice, ModelRef, PlanAgentInfo, TeamRole};
use store::TeamAgentRecord;
use store::team::{ROLE_DEV, ROLE_PM, ROLE_TECH_LEAD};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::workflow_model::{Deliverable, Workflow};

/// The team of a workspace and the rules one project adds to it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Team {
    pub agents: Vec<TeamAgentRecord>,
    pub project_rules: BTreeMap<String, Vec<String>>,
}

pub(crate) async fn load(
    shared: &EngineShared,
    workspace_id: &str,
    project_id: Option<&str>,
) -> Result<Team, EngineError> {
    let agents = shared.store.list_workspace_agents(workspace_id).await?;
    let project_rules = match project_id {
        Some(project_id) => shared
            .store
            .list_project_agent_rules(project_id)
            .await?
            .into_iter()
            .collect(),
        None => BTreeMap::new(),
    };
    Ok(Team {
        agents,
        project_rules,
    })
}

/// The team of the project a thread belongs to.
pub(crate) async fn load_for_project(
    shared: &EngineShared,
    project_id: &str,
) -> Result<Team, EngineError> {
    let project = shared.store.get_project(project_id).await?;
    load(shared, &project.workspace_id, Some(project_id)).await
}

/// Writes each non-empty layer of rules under its title, in order: later
/// layers are narrower and win.
pub(crate) fn write_rule_layers(out: &mut String, layers: &[(&str, &[String])]) {
    for (title, rules) in layers {
        if rules.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {title}\n"));
        for rule in *rules {
            out.push_str(&format!("- {rule}\n"));
        }
    }
}

pub(crate) const PROJECT_RULES_TITLE: &str = "Rules of this project";
pub(crate) const SESSION_RULES_TITLE: &str = "Rules of this session (they win over the ones above)";

fn model_ref(model: &store::ModelRefRecord) -> ModelRef {
    ModelRef {
        provider_id: model.provider.clone(),
        model_id: model.model.clone(),
    }
}

impl Team {
    fn first(&self, role: &str) -> Option<&TeamAgentRecord> {
        self.agents.iter().find(|agent| agent.role == role)
    }

    pub fn pm(&self) -> Option<&TeamAgentRecord> {
        self.first(ROLE_PM)
    }

    pub fn tech_lead(&self) -> Option<&TeamAgentRecord> {
        self.first(ROLE_TECH_LEAD)
    }

    pub fn devs(&self) -> impl Iterator<Item = &TeamAgentRecord> {
        self.agents.iter().filter(|agent| agent.role == ROLE_DEV)
    }

    /// The dev a task was given to; an unknown or missing one is the first dev.
    pub fn dev(&self, assignee: Option<&str>) -> Option<&TeamAgentRecord> {
        assignee
            .and_then(|id| self.devs().find(|agent| agent.id == id))
            .or_else(|| self.first(ROLE_DEV))
    }

    /// Another dev than the author, of the same specialty when there is one.
    /// A team with one dev has that dev review, in a session of its own.
    pub fn reviewer_for<'a>(&'a self, author: &'a TeamAgentRecord) -> &'a TeamAgentRecord {
        let others: Vec<&TeamAgentRecord> =
            self.devs().filter(|agent| agent.id != author.id).collect();
        let same = |agent: &&&TeamAgentRecord| {
            !author.specialty.is_empty()
                && agent.specialty.to_lowercase() == author.specialty.to_lowercase()
        };
        others
            .iter()
            .find(same)
            .or_else(|| others.first())
            .copied()
            .unwrap_or(author)
    }

    /// Who of the team does the work of a deliverable.
    pub fn player(
        &self,
        deliverable: Deliverable,
        assignee: Option<&str>,
    ) -> Option<&TeamAgentRecord> {
        match deliverable {
            Deliverable::Brief | Deliverable::Answer => self.pm(),
            Deliverable::Plan => self.tech_lead(),
            Deliverable::Code | Deliverable::Tests => self.dev(assignee),
            Deliverable::Review => self.dev(assignee).map(|author| self.reviewer_for(author)),
        }
    }

    /// The models an agent runs with in a session: the session's, else its own.
    pub fn chain(&self, agent: &TeamAgentRecord, session: &[AgentAdvice]) -> Vec<ModelRef> {
        session
            .iter()
            .find(|advice| advice.agent_id == agent.id && !advice.model_chain.is_empty())
            .map(|advice| advice.model_chain.clone())
            .unwrap_or_else(|| agent.model_chain.iter().map(model_ref).collect())
    }

    fn session_rules(agent: &TeamAgentRecord, session: &[AgentAdvice]) -> Vec<String> {
        session
            .iter()
            .find(|advice| advice.agent_id == agent.id)
            .map(|advice| advice.rules.clone())
            .unwrap_or_default()
    }

    fn project_rules_of(&self, agent: &TeamAgentRecord) -> Vec<String> {
        self.project_rules
            .get(&agent.id)
            .cloned()
            .unwrap_or_default()
    }

    /// The instructions of the PM or the Tech Lead when they plan: who they
    /// are in the team and their rules by layer.
    pub fn planner_instructions(
        &self,
        member: &TeamAgentRecord,
        session: &[AgentAdvice],
    ) -> String {
        let duty = if member.role == ROLE_PM {
            "the PM of the team. You understand the request from the user's side: what they want, for whom and why. You write the Features Plan; then the Tech Lead splits it into tasks with you."
        } else {
            "the Tech Lead of the team. You split the request into tasks with the PM, specify each one technically and give each task to the dev of the team that fits it best."
        };
        let mut out = format!("\n\n# You are {}, {duty}\n", member.name);
        let project = self.project_rules_of(member);
        let session_rules = Self::session_rules(member, session);
        write_rule_layers(
            &mut out,
            &[
                ("Rules", &member.rules),
                (PROJECT_RULES_TITLE, &project),
                (SESSION_RULES_TITLE, &session_rules),
            ],
        );
        out
    }

    /// The devs of the team, as the Tech Lead is told about them.
    pub fn devs_text(&self) -> String {
        let mut out = String::from(
            "\n\nDevs of the team. Give each task to one of them with `assignee` (its id), by specialty and balancing the work:",
        );
        for dev in self.devs() {
            let specialty = if dev.specialty.is_empty() {
                "any"
            } else {
                dev.specialty.as_str()
            };
            out.push_str(&format!(
                "\n- id {}: {} (specialty: {specialty})",
                dev.id, dev.name
            ));
        }
        out
    }

    /// Keeps the assignees that are devs of the team and gives every other
    /// task to the dev with the fewest tasks.
    pub fn assign(&self, items: &mut [protocol::BacklogItem]) {
        let devs: Vec<&str> = self.devs().map(|dev| dev.id.as_str()).collect();
        if devs.is_empty() {
            return;
        }
        for item in items.iter_mut() {
            if item
                .assignee
                .as_deref()
                .is_some_and(|id| !devs.contains(&id))
            {
                item.assignee = None;
            }
        }
        for index in 0..items.len() {
            if items[index].assignee.is_some() {
                continue;
            }
            let load = |id: &str| {
                items
                    .iter()
                    .filter(|item| item.assignee.as_deref() == Some(id))
                    .count()
            };
            let lightest = devs
                .iter()
                .min_by_key(|id| load(id))
                .map(|id| (*id).to_owned());
            items[index].assignee = lightest;
        }
    }

    /// Puts the team on every agent of the workflow: name, primary model and
    /// the rules of each layer. A role with nobody in the team keeps the
    /// workflow's agent as it is.
    pub fn apply(&self, workflow: &mut Workflow, assignee: Option<&str>, session: &[AgentAdvice]) {
        for agent in &mut workflow.agents {
            let Some(member) = self.player(agent.deliverable, assignee) else {
                continue;
            };
            let chain = self.chain(member, session);
            let Some(primary) = chain.first() else {
                continue;
            };
            agent.name.clone_from(&member.name);
            agent.provider.clone_from(&primary.provider_id);
            agent.model.clone_from(&primary.model_id);
            // The team picks the model, not the size of the task.
            agent.models = None;
            agent.rules.clone_from(&member.rules);
            agent.project_rules = self.project_rules_of(member);
            agent.session_rules = Self::session_rules(member, session);
            agent.team_agent_id = Some(member.id.clone());
            agent.fallbacks = chain
                .iter()
                .skip(1)
                .map(|model| crate::workflow_model::SizeModel {
                    provider: model.provider_id.clone(),
                    model: model.model_id.clone(),
                })
                .collect();
        }
    }

    /// The team as a plan shows it, with the session's changes applied.
    pub fn plan_agents(&self, session: &[AgentAdvice]) -> Vec<PlanAgentInfo> {
        self.agents
            .iter()
            .filter_map(|agent| {
                let role = TeamRole::parse(&agent.role)?;
                Some(PlanAgentInfo {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    role,
                    specialty: agent.specialty.clone(),
                    model_chain: self.chain(agent, session),
                    models_changed: session.iter().any(|advice| {
                        advice.agent_id == agent.id && !advice.model_chain.is_empty()
                    }),
                    agent_rules: agent.rules.clone(),
                    project_rules: self.project_rules_of(agent),
                    session_rules: Self::session_rules(agent, session),
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::builtin_templates::TEMPLATE_COMPLETO_YAML;
    use crate::workflow_validate::parse_and_validate_workflow;
    use store::ModelRefRecord;

    fn agent(id: &str, role: &str, specialty: &str, provider: &str) -> TeamAgentRecord {
        TeamAgentRecord {
            id: id.to_owned(),
            workspace_id: "w".to_owned(),
            name: id.to_uppercase(),
            role: role.to_owned(),
            specialty: specialty.to_owned(),
            rules: vec![format!("{id} rule")],
            model_chain: vec![ModelRefRecord {
                provider: provider.to_owned(),
                model: Some(format!("{provider}-model")),
            }],
            position: 0,
            created_at: String::new(),
        }
    }

    fn team() -> Team {
        Team {
            agents: vec![
                agent("pm", ROLE_PM, "", "claude"),
                agent("lead", ROLE_TECH_LEAD, "", "codex"),
                agent("ana", ROLE_DEV, "frontend", "claude"),
                agent("bruno", ROLE_DEV, "backend", "codex"),
                agent("carla", ROLE_DEV, "Frontend", "cursor"),
            ],
            project_rules: BTreeMap::from([("ana".to_owned(), vec!["Use pnpm".to_owned()])]),
        }
    }

    #[test]
    fn a_reviewer_is_another_dev_of_the_same_specialty_when_there_is_one() {
        let team = team();
        let ana = team.dev(Some("ana")).unwrap();
        assert_eq!(team.reviewer_for(ana).id, "carla");
        let bruno = team.dev(Some("bruno")).unwrap();
        assert_eq!(team.reviewer_for(bruno).id, "ana");

        let alone = Team {
            agents: vec![agent("ana", ROLE_DEV, "", "claude")],
            ..Team::default()
        };
        let ana = alone.dev(None).unwrap();
        assert_eq!(alone.reviewer_for(ana).id, "ana");
    }

    #[test]
    fn tasks_without_a_known_dev_go_to_the_one_with_fewest_tasks() {
        let item = |key: &str, assignee: Option<&str>| protocol::BacklogItem {
            key: key.to_owned(),
            title: key.to_owned(),
            summary: String::new(),
            criteria: Vec::new(),
            zones: Vec::new(),
            depends_on: Vec::new(),
            size: protocol::TaskSizeInfo::Normal,
            stage: None,
            feature_id: None,
            developer_plan: Vec::new(),
            assignee: assignee.map(str::to_owned),
        };
        let mut items = vec![
            item("a", Some("ana")),
            item("b", Some("pm")),
            item("c", None),
            item("d", Some("ana")),
        ];
        team().assign(&mut items);
        let assignees: Vec<_> = items
            .iter()
            .map(|item| item.assignee.as_deref().unwrap())
            .collect();
        assert_eq!(assignees, ["ana", "bruno", "carla", "ana"]);
    }

    #[test]
    fn an_unknown_assignee_falls_back_to_the_first_dev() {
        assert_eq!(team().dev(Some("nobody")).unwrap().id, "ana");
        assert_eq!(team().dev(Some("pm")).unwrap().id, "ana");
    }

    #[test]
    fn the_team_plays_every_agent_of_the_workflow_with_its_layers() {
        let mut workflow = parse_and_validate_workflow(TEMPLATE_COMPLETO_YAML, None).unwrap();
        let session = vec![AgentAdvice {
            agent_id: "ana".to_owned(),
            model_chain: vec![
                ModelRef {
                    provider_id: "cursor".to_owned(),
                    model_id: None,
                },
                ModelRef {
                    provider_id: "codex".to_owned(),
                    model_id: Some("fast".to_owned()),
                },
            ],
            rules: vec!["No new dependencies".to_owned()],
        }];
        team().apply(&mut workflow, Some("ana"), &session);

        let by_id = |id: &str| workflow.agents.iter().find(|agent| agent.id == id).unwrap();
        assert_eq!(by_id("setter").team_agent_id.as_deref(), Some("pm"));
        assert_eq!(by_id("architect").provider, "codex");
        assert_eq!(by_id("architect").rules, ["lead rule"]);

        let developer = by_id("developer");
        assert_eq!(developer.name, "ANA");
        assert_eq!(developer.provider, "cursor");
        assert_eq!(developer.model, None);
        assert_eq!(developer.project_rules, ["Use pnpm"]);
        assert_eq!(developer.session_rules, ["No new dependencies"]);
        assert_eq!(developer.fallbacks.len(), 1, "the rest of the chain");
        assert_eq!(developer.fallbacks[0].provider, "codex");
        assert_eq!(developer.fallbacks[0].model.as_deref(), Some("fast"));
        assert!(by_id("architect").fallbacks.is_empty());

        let reviewer = by_id("reviewer");
        assert_eq!(reviewer.team_agent_id.as_deref(), Some("carla"));
        assert_eq!(reviewer.provider, "cursor");
        assert_eq!(reviewer.model.as_deref(), Some("cursor-model"));
    }
}
