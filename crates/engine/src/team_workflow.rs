//! The team plays the workflow: each agent of a workflow is one agent of the
//! workspace team, with its models and its rules by layer (agent, project,
//! session).

use std::collections::BTreeMap;

use protocol::{AgentAdvice, ModelRef, PlanAgentInfo, PlanSeat, TeamRole};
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

/// The seat of the Tech Lead: the one that keeps the delicate tasks.
pub(crate) const TECH_LEAD_SEAT: &str = "tech-lead";

/// How many devs a plan may ask for at once.
pub(crate) const MAX_DEV_SEATS: usize = 4;

/// Who plays a part of a task's workflow: an agent of the team, how this plan
/// names it and the models it runs with.
#[derive(Debug, Clone)]
pub(crate) struct Player<'a> {
    pub agent: &'a TeamAgentRecord,
    pub label: String,
    pub chain: Vec<ModelRef>,
}

/// Who writes a task's code and who reviews it.
#[derive(Debug, Clone)]
pub(crate) struct Cast<'a> {
    pub code: Player<'a>,
    pub review: Player<'a>,
}

fn is_dev_seat(seat: &PlanSeat) -> bool {
    seat.role == TeamRole::Dev
}

/// Names each seat after its agent, numbering the agents that sit twice.
pub(crate) fn label_seats(seats: &mut [PlanSeat], team: &Team) {
    let name = |id: &str| {
        team.agents
            .iter()
            .find(|agent| agent.id == id)
            .map_or_else(|| id.to_owned(), |agent| agent.name.clone())
    };
    let ids: Vec<String> = seats.iter().map(|seat| seat.agent_id.clone()).collect();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for seat in seats.iter_mut() {
        let total = ids.iter().filter(|id| **id == seat.agent_id).count();
        let number = seen.entry(seat.agent_id.clone()).or_insert(0);
        *number += 1;
        seat.label = if total > 1 {
            format!("{} {number}", name(&seat.agent_id))
        } else {
            name(&seat.agent_id)
        };
    }
}

/// A seat id no other seat of the plan has.
pub(crate) fn next_dev_seat_id(seats: &[PlanSeat]) -> String {
    let taken = seats
        .iter()
        .filter_map(|seat| seat.id.strip_prefix("dev-")?.parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    format!("dev-{}", taken + 1)
}

/// Gives every task without a seat of the plan to the dev seat with the
/// fewest tasks. A task given to an agent goes to a seat of that agent.
pub(crate) fn assign_seats(items: &mut [protocol::BacklogItem], seats: &[PlanSeat]) {
    let devs: Vec<&PlanSeat> = seats.iter().filter(|seat| is_dev_seat(seat)).collect();
    if devs.is_empty() {
        return;
    }
    let load = |items: &[protocol::BacklogItem], id: &str| {
        items
            .iter()
            .filter(|item| item.assignee.as_deref() == Some(id))
            .count()
    };
    for index in 0..items.len() {
        let current = items[index].assignee.clone();
        if current
            .as_deref()
            .is_some_and(|id| seats.iter().any(|seat| seat.id == id))
        {
            continue;
        }
        let of_agent: Vec<&&PlanSeat> = devs
            .iter()
            .filter(|seat| Some(seat.agent_id.as_str()) == current.as_deref())
            .collect();
        let pool: Vec<&PlanSeat> = if of_agent.is_empty() {
            devs.clone()
        } else {
            of_agent.into_iter().copied().collect()
        };
        let lightest = pool
            .iter()
            .min_by_key(|seat| load(items, &seat.id))
            .map(|seat| seat.id.clone());
        items[index].assignee = lightest;
    }
}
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
            Deliverable::Code => self.dev(assignee),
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

    /// The instructions of the Coordinator or the Tech Lead when they plan:
    /// who they are in the team and their rules by layer.
    pub fn planner_instructions(
        &self,
        member: &TeamAgentRecord,
        session: &[AgentAdvice],
    ) -> String {
        let duty = if member.role == ROLE_PM {
            "the Coordinator of the team: the one the user talks to. You understand the request from the user's side (what they want, for whom and why) and explain why the team you propose fits it. The Tech Lead writes the tasks from your understanding."
        } else {
            "the Tech Lead of the team. You split the request into tasks, specify each one technically and give each task to the dev of the team that fits it best."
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

    /// The seats of a new plan: the Tech Lead, then this many devs taken from
    /// the devs of the team in turn, so two seats may hold the same dev.
    pub fn seats_for(&self, dev_seats: usize) -> Vec<PlanSeat> {
        let mut seats = Vec::new();
        if let Some(lead) = self.tech_lead() {
            seats.push(PlanSeat {
                id: TECH_LEAD_SEAT.to_owned(),
                agent_id: lead.id.clone(),
                role: TeamRole::TechLead,
                label: String::new(),
                model_chain: Vec::new(),
            });
        }
        let devs: Vec<&TeamAgentRecord> = self.devs().collect();
        if !devs.is_empty() {
            for index in 0..dev_seats.clamp(1, MAX_DEV_SEATS) {
                seats.push(PlanSeat {
                    id: format!("dev-{}", index + 1),
                    agent_id: devs[index % devs.len()].id.clone(),
                    role: TeamRole::Dev,
                    label: String::new(),
                    model_chain: Vec::new(),
                });
            }
        }
        label_seats(&mut seats, self);
        seats
    }

    /// The seats of a plan, as the Tech Lead is told about them.
    pub fn seats_text(&self, seats: &[PlanSeat]) -> String {
        let mut out = String::from(
            "\n\nSeats of this plan. Give each task to one of them with `assignee` (its id). Keep the `delicate` tasks for your own seat; give the rest to the devs by specialty and so that they can work at the same time:",
        );
        for seat in seats {
            let specialty = self
                .agents
                .iter()
                .find(|agent| agent.id == seat.agent_id)
                .map(|agent| agent.specialty.as_str())
                .filter(|specialty| !specialty.is_empty())
                .unwrap_or("any");
            let who = if seat.role == TeamRole::TechLead {
                "you, the Tech Lead"
            } else {
                "dev"
            };
            out.push_str(&format!(
                "\n- id {}: {} ({who}; specialty: {specialty})",
                seat.id, seat.label
            ));
        }
        out
    }

    fn agent(&self, id: &str) -> Option<&TeamAgentRecord> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    fn seat_player<'a>(&'a self, seat: &PlanSeat, session: &[AgentAdvice]) -> Option<Player<'a>> {
        let agent = self.agent(&seat.agent_id)?;
        let chain = if seat.model_chain.is_empty() {
            self.chain(agent, session)
        } else {
            seat.model_chain.clone()
        };
        Some(Player {
            agent,
            label: seat.label.clone(),
            chain,
        })
    }

    /// Who writes the code of a task given to `assignee` and who reviews it.
    /// The reviewer sits in another seat: a dev of the same specialty first,
    /// then any other dev, then the Tech Lead. Without seats, the dev the task
    /// was given to and another dev of the team.
    pub fn cast<'a>(
        &'a self,
        seats: &[PlanSeat],
        assignee: Option<&str>,
        session: &[AgentAdvice],
    ) -> Option<Cast<'a>> {
        let agent_player = |agent: &'a TeamAgentRecord| Player {
            agent,
            label: agent.name.clone(),
            chain: self.chain(agent, session),
        };
        if seats.is_empty() {
            let author = self.dev(assignee)?;
            return Some(Cast {
                code: agent_player(author),
                review: agent_player(self.reviewer_for(author)),
            });
        }
        let author_seat = assignee
            .and_then(|id| seats.iter().find(|seat| seat.id == id))
            .or_else(|| seats.iter().find(|seat| is_dev_seat(seat)))?;
        let code = self.seat_player(author_seat, session)?;
        let specialty = code.agent.specialty.to_lowercase();
        let others: Vec<&PlanSeat> = seats
            .iter()
            .filter(|seat| seat.id != author_seat.id && is_dev_seat(seat))
            .collect();
        let same = others.iter().find(|seat| {
            !specialty.is_empty()
                && self
                    .agent(&seat.agent_id)
                    .is_some_and(|agent| agent.specialty.to_lowercase() == specialty)
        });
        let lead = seats
            .iter()
            .find(|seat| seat.role == TeamRole::TechLead && seat.id != author_seat.id);
        let review = same
            .copied()
            .or_else(|| others.first().copied())
            .or(lead)
            .and_then(|seat| self.seat_player(seat, session))
            .unwrap_or_else(|| code.clone());
        Some(Cast { code, review })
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
        self.apply_seats(workflow, &[], assignee, session);
    }

    /// Like `apply`, with the seats of the plan: the code and the review are
    /// played by the seats `cast` chooses, under the seats' names and models.
    pub fn apply_seats(
        &self,
        workflow: &mut Workflow,
        seats: &[PlanSeat],
        assignee: Option<&str>,
        session: &[AgentAdvice],
    ) {
        let cast = self.cast(seats, assignee, session);
        for agent in &mut workflow.agents {
            let played = match (agent.deliverable, &cast) {
                (Deliverable::Code, Some(cast)) => Some(cast.code.clone()),
                (Deliverable::Review, Some(cast)) => Some(cast.review.clone()),
                (deliverable, _) => self.player(deliverable, assignee).map(|member| Player {
                    agent: member,
                    label: member.name.clone(),
                    chain: self.chain(member, session),
                }),
            };
            let Some(Player {
                agent: member,
                label,
                chain,
            }) = played
            else {
                continue;
            };
            let Some(primary) = chain.first() else {
                continue;
            };
            agent.name = label;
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

    fn seat_item(key: &str, assignee: Option<&str>) -> protocol::BacklogItem {
        protocol::BacklogItem {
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
        }
    }

    #[test]
    fn a_plan_seats_the_tech_lead_and_takes_devs_in_turn() {
        let one_dev = Team {
            agents: vec![
                agent("lead", ROLE_TECH_LEAD, "", "codex"),
                agent("dev", ROLE_DEV, "", "claude"),
            ],
            ..Team::default()
        };
        let seats = one_dev.seats_for(3);
        let shown: Vec<(&str, &str, &str)> = seats
            .iter()
            .map(|seat| {
                (
                    seat.id.as_str(),
                    seat.agent_id.as_str(),
                    seat.label.as_str(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("tech-lead", "lead", "LEAD"),
                ("dev-1", "dev", "DEV 1"),
                ("dev-2", "dev", "DEV 2"),
                ("dev-3", "dev", "DEV 3"),
            ]
        );
        // Never more than the cap, never fewer than one dev.
        assert_eq!(one_dev.seats_for(9).len(), 1 + MAX_DEV_SEATS);
        assert_eq!(one_dev.seats_for(0).len(), 2);
        // Different devs keep their own names.
        let labels: Vec<String> = team()
            .seats_for(2)
            .into_iter()
            .map(|seat| seat.label)
            .collect();
        assert_eq!(labels, ["LEAD", "ANA", "BRUNO"]);
    }

    #[test]
    fn tasks_go_to_seats_of_the_plan_and_to_the_lightest_dev() {
        let seats = team().seats_for(3);
        let mut items = vec![
            seat_item("a", Some("tech-lead")),
            seat_item("b", Some("bruno")),
            seat_item("c", None),
            seat_item("d", Some("nobody")),
        ];
        assign_seats(&mut items, &seats);
        let assignees: Vec<_> = items
            .iter()
            .map(|item| item.assignee.as_deref().unwrap())
            .collect();
        // The Tech Lead keeps its task; an agent's task goes to its seat.
        assert_eq!(assignees, ["tech-lead", "dev-2", "dev-1", "dev-3"]);
        assert_eq!(next_dev_seat_id(&seats), "dev-4");
    }

    #[test]
    fn the_tech_lead_codes_its_own_tasks_and_another_seat_reviews() {
        let team = team();
        let mut seats = team.seats_for(2);
        seats[0].model_chain = vec![ModelRef {
            provider_id: "claude".to_owned(),
            model_id: Some("strong".to_owned()),
        }];
        let cast = team.cast(&seats, Some("tech-lead"), &[]).unwrap();
        assert_eq!(cast.code.agent.id, "lead");
        assert_eq!(cast.code.chain[0].model_id.as_deref(), Some("strong"));
        assert_eq!(cast.review.agent.id, "ana");

        // A dev alone is reviewed by the Tech Lead, in its seat.
        let alone = team.seats_for(1);
        let cast = team.cast(&alone, Some("dev-1"), &[]).unwrap();
        assert_eq!(cast.code.label, "ANA");
        assert_eq!(cast.review.agent.id, "lead");

        // Two seats of the same dev review each other.
        let twins = Team {
            agents: vec![
                agent("lead", ROLE_TECH_LEAD, "", "codex"),
                agent("dev", ROLE_DEV, "", "claude"),
            ],
            ..Team::default()
        };
        let seats = twins.seats_for(2);
        let cast = twins.cast(&seats, Some("dev-2"), &[]).unwrap();
        assert_eq!(cast.code.label, "DEV 2");
        assert_eq!(cast.review.label, "DEV 1");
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
