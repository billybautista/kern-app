//! What the agent of a session decided about a message, read from its marker.

/// The instruction every provider gets, so the same request is classified the same way.
pub const INTAKE_INSTRUCTIONS: &str = include_str!("../../../prompts/intake.md");

/// How to hand a request to the board. Whether a request goes there is decided
/// in the intake instructions, which every provider reads whole; the skill is
/// only the how, so a provider that loads skills on demand decides the same.
pub fn board_skill() -> agents::AgentSkill {
    agents::AgentSkill {
        name: "plan-on-board".to_owned(),
        description: "How to hand a request to the Kern board once your instructions send it there, or the user picks a plan: what to ask first, how to send it, and how to change a plan Kern shows.".to_owned(),
        body: include_str!("../../../prompts/skills/plan-on-board.md").to_owned(),
    }
}

/// Kern's side of the agent's decision on a request for work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntakeDecision {
    /// A single task.
    Task,
    /// A plan of tasks, with how much of the team it needs when the agent
    /// said so.
    Tasks(Option<protocol::PlanLevel>),
}

const TASK_MARKER: &str = "[[kern:task]]";
const TASKS_MARKER: &str = "[[kern:tasks]]";
const MEDIUM_MARKER: &str = "[[kern:tasks:medium]]";
const LARGE_MARKER: &str = "[[kern:tasks:large]]";

/// The last line that is exactly a marker decides. A marker that is misspelled
/// or sits inside a line is not one, so the message stays a conversation.
pub fn intake_decision(reply: &str) -> Option<IntakeDecision> {
    reply.lines().rev().find_map(|line| match line.trim() {
        TASK_MARKER => Some(IntakeDecision::Task),
        TASKS_MARKER => Some(IntakeDecision::Tasks(None)),
        MEDIUM_MARKER => Some(IntakeDecision::Tasks(Some(protocol::PlanLevel::Medium))),
        LARGE_MARKER => Some(IntakeDecision::Tasks(Some(protocol::PlanLevel::Large))),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_marker_alone_on_a_line() {
        assert_eq!(
            intake_decision("Entendí.\n[[kern:task]]"),
            Some(IntakeDecision::Task)
        );
        assert_eq!(
            intake_decision("Entendí.\n\n  [[kern:tasks]]  \n"),
            Some(IntakeDecision::Tasks(None))
        );
    }

    #[test]
    fn reads_the_level_of_a_plan() {
        assert_eq!(
            intake_decision("Lo armamos con el equipo.\n[[kern:tasks:large]]"),
            Some(IntakeDecision::Tasks(Some(protocol::PlanLevel::Large)))
        );
        assert_eq!(
            intake_decision("[[kern:tasks:medium]]"),
            Some(IntakeDecision::Tasks(Some(protocol::PlanLevel::Medium)))
        );
        assert_eq!(intake_decision("[[kern:tasks:huge]]"), None);
    }

    #[test]
    fn a_question_has_no_decision() {
        assert_eq!(intake_decision("Es una app de viajes."), None);
    }

    #[test]
    fn a_misspelled_or_embedded_marker_is_ignored() {
        assert_eq!(intake_decision("[[kern:taks]]"), None);
        assert_eq!(intake_decision("escribí [[kern:task]] al final"), None);
        assert_eq!(intake_decision("[kern:task]"), None);
    }

    #[test]
    fn a_question_with_options_decides_nothing() {
        assert_eq!(
            intake_decision("¿Cómo agrupo?\n[[kern:options: Por día | Por semana]]"),
            None
        );
    }

    #[test]
    fn the_last_marker_wins() {
        assert_eq!(
            intake_decision("[[kern:task]]\nmejor:\n[[kern:tasks]]"),
            Some(IntakeDecision::Tasks(None))
        );
    }
}
