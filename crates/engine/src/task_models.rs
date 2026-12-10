//! Which provider and model runs a task, and what a failed turn leads to.
//! Pure: no IO.

use agents::ErrorClass;

use crate::plan_schema::TaskSize;
use crate::workflow_model::AgentDef;

/// Failed turns of a task before the next attempt goes up one size.
pub const FAILURES_BEFORE_GOING_UP: u32 = 2;

/// A provider and an optional model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: Option<String>,
}

impl ModelRef {
    pub fn label(&self) -> String {
        match &self.model {
            Some(model) => format!("{}/{model}", self.provider),
            None => self.provider.clone(),
        }
    }
}

/// What decides the model of a task, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskModelState {
    pub size: TaskSize,
    /// The model the user chose for this task.
    pub chosen: Option<ModelRef>,
    /// The last attempt went up one size.
    pub escalated: bool,
}

/// The model the next attempt of a task uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub model: ModelRef,
    pub chosen: bool,
    pub escalated: bool,
}

pub fn size_up(size: TaskSize) -> Option<TaskSize> {
    match size {
        TaskSize::Small => Some(TaskSize::Normal),
        TaskSize::Normal => Some(TaskSize::Delicate),
        TaskSize::Delicate => None,
    }
}

/// The model of a size: its own entry in `models`, or the agent's.
pub fn model_for_size(agent: &AgentDef, size: TaskSize) -> ModelRef {
    match agent
        .models
        .as_ref()
        .and_then(|models| models.for_size(size))
    {
        Some(entry) => ModelRef {
            provider: entry.provider.clone(),
            model: entry.model.clone(),
        },
        None => ModelRef {
            provider: agent.provider.clone(),
            model: agent.model.clone(),
        },
    }
}

pub fn effective(agent: &AgentDef, state: &TaskModelState) -> Effective {
    if let Some(chosen) = &state.chosen {
        return Effective {
            model: chosen.clone(),
            chosen: true,
            escalated: false,
        };
    }
    let escalated_size = state.escalated.then(|| size_up(state.size)).flatten();
    Effective {
        model: model_for_size(agent, escalated_size.unwrap_or(state.size)),
        chosen: false,
        escalated: escalated_size.is_some(),
    }
}

/// Failures that a new attempt can fix. `RateLimit` is a wait, not a failure,
/// and the other classes would fail the same way again.
pub const fn is_retryable(class: ErrorClass) -> bool {
    matches!(class, ErrorClass::Transient | ErrorClass::Agent)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterFailure {
    /// Same model, new session.
    Retry,
    /// The next attempt uses the model of the size above.
    GoUp {
        from: ModelRef,
        to: ModelRef,
        size: TaskSize,
    },
    /// The step fails.
    Fail,
}

/// What to do after a retryable failure. `attempts` counts the failed turns of
/// the run, this one included.
pub fn after_failure(agent: &AgentDef, state: &TaskModelState, attempts: u32) -> AfterFailure {
    if attempts < FAILURES_BEFORE_GOING_UP {
        return AfterFailure::Retry;
    }
    if attempts > FAILURES_BEFORE_GOING_UP || state.chosen.is_some() || state.escalated {
        return AfterFailure::Fail;
    }
    let Some(size) = size_up(state.size) else {
        return AfterFailure::Fail;
    };
    let from = model_for_size(agent, state.size);
    let to = model_for_size(agent, size);
    if from == to {
        return AfterFailure::Fail;
    }
    AfterFailure::GoUp { from, to, size }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::workflow_model::{AgentModels, AgentPermission, Deliverable, SizeModel};

    fn agent(models: Option<AgentModels>) -> AgentDef {
        AgentDef {
            id: "developer".to_owned(),
            name: "developer".to_owned(),
            provider: "base".to_owned(),
            model: Some("base-model".to_owned()),
            models,
            permissions: AgentPermission::Write,
            repos: None,
            responsibility: "Code".to_owned(),
            rules: Vec::new(),
            deliverable: Deliverable::Code,
            team_agent_id: None,
            project_rules: Vec::new(),
            session_rules: Vec::new(),
            fallbacks: Vec::new(),
        }
    }

    fn entry(provider: &str, model: Option<&str>) -> Option<SizeModel> {
        Some(SizeModel {
            provider: provider.to_owned(),
            model: model.map(str::to_owned),
        })
    }

    fn state(size: TaskSize) -> TaskModelState {
        TaskModelState {
            size,
            chosen: None,
            escalated: false,
        }
    }

    #[test]
    fn ac_1_a_size_uses_its_entry_and_a_missing_one_uses_the_agent() {
        let agent = agent(Some(AgentModels {
            small: entry("cheap", Some("mini")),
            normal: None,
            delicate: entry("top", None),
        }));
        let small = effective(&agent, &state(TaskSize::Small));
        assert_eq!(small.model.label(), "cheap/mini");
        let normal = effective(&agent, &state(TaskSize::Normal));
        assert_eq!(normal.model.label(), "base/base-model");
        let delicate = effective(&agent, &state(TaskSize::Delicate));
        assert_eq!(delicate.model.label(), "top");
        assert!(!small.chosen && !small.escalated);
    }

    #[test]
    fn an_agent_without_models_always_uses_its_own() {
        let agent = agent(None);
        for size in [TaskSize::Small, TaskSize::Normal, TaskSize::Delicate] {
            assert_eq!(
                effective(&agent, &state(size)).model.label(),
                "base/base-model"
            );
        }
    }

    #[test]
    fn the_choice_of_the_user_beats_the_size_and_the_escalation() {
        let agent = agent(Some(AgentModels {
            small: entry("cheap", None),
            normal: entry("mid", None),
            delicate: None,
        }));
        let mut task = state(TaskSize::Small);
        task.escalated = true;
        assert_eq!(effective(&agent, &task).model.provider, "mid");
        task.chosen = Some(ModelRef {
            provider: "mine".to_owned(),
            model: Some("m".to_owned()),
        });
        let result = effective(&agent, &task);
        assert_eq!(result.model.label(), "mine/m");
        assert!(result.chosen && !result.escalated);
    }

    #[test]
    fn ac_3_two_failures_go_up_one_size_once() {
        let agent = agent(Some(AgentModels {
            small: entry("cheap", None),
            normal: entry("mid", None),
            delicate: entry("top", None),
        }));
        let mut task = state(TaskSize::Small);
        assert_eq!(after_failure(&agent, &task, 1), AfterFailure::Retry);
        let AfterFailure::GoUp { from, to, size } = after_failure(&agent, &task, 2) else {
            panic!("expected to go up");
        };
        assert_eq!(
            (from.provider.as_str(), to.provider.as_str()),
            ("cheap", "mid")
        );
        assert_eq!(size, TaskSize::Normal);

        task.escalated = true;
        assert_eq!(effective(&agent, &task).model.provider, "mid");
        assert_eq!(after_failure(&agent, &task, 3), AfterFailure::Fail);
    }

    #[test]
    fn going_up_needs_a_size_above_and_a_different_model() {
        let agent_all_same = agent(None);
        assert_eq!(
            after_failure(&agent_all_same, &state(TaskSize::Small), 2),
            AfterFailure::Fail,
            "the size above resolves to the same model"
        );
        let agent = agent(Some(AgentModels {
            small: None,
            normal: None,
            delicate: entry("top", None),
        }));
        assert_eq!(
            after_failure(&agent, &state(TaskSize::Delicate), 2),
            AfterFailure::Fail,
            "nothing above delicate"
        );
    }

    #[test]
    fn a_model_chosen_by_the_user_is_not_left_after_two_failures() {
        let agent = agent(Some(AgentModels {
            small: entry("cheap", None),
            normal: entry("mid", None),
            delicate: None,
        }));
        let mut task = state(TaskSize::Small);
        task.chosen = Some(ModelRef {
            provider: "mine".to_owned(),
            model: None,
        });
        assert_eq!(after_failure(&agent, &task, 1), AfterFailure::Retry);
        assert_eq!(after_failure(&agent, &task, 2), AfterFailure::Fail);
    }

    #[test]
    fn only_ordinary_failures_are_retried() {
        assert!(is_retryable(ErrorClass::Agent));
        assert!(is_retryable(ErrorClass::Transient));
        for class in [
            ErrorClass::Auth,
            ErrorClass::Environment,
            ErrorClass::Fatal,
            ErrorClass::RateLimit,
        ] {
            assert!(!is_retryable(class), "{class:?}");
        }
    }
}
