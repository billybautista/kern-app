//! What `kern feature approve` is allowed to answer.
//!
//! It approves the brief, a pending plan approval or a pending delivery
//! approval and nothing else. Permission requests, questions, missing setup,
//! manual verification and technical blocks are for the person in the app.

use protocol::{HumanTaskItem, HumanTaskKind, HumanTaskStatus};

/// Id of the option that approves, in plan and delivery approval tasks.
pub const APPROVE_OPTION: &str = "approve";
const BRIEF_STEP: &str = "brief";

#[derive(Debug)]
pub enum Approvable<'a> {
    Brief(&'a HumanTaskItem),
    Plan(&'a HumanTaskItem),
    Delivery(&'a HumanTaskItem),
}

#[derive(Debug, Default)]
pub struct Pending<'a> {
    pub approvable: Option<Approvable<'a>>,
    /// Pending tasks that only the app may answer, in the order given.
    pub for_the_app: Vec<&'a HumanTaskItem>,
}

fn offers_approve(task: &HumanTaskItem) -> bool {
    task.options
        .iter()
        .any(|option| option.id == APPROVE_OPTION)
}

pub fn classify(tasks: &[HumanTaskItem]) -> Pending<'_> {
    let mut pending = Pending::default();
    let mut brief = None;
    let mut plan = None;
    let mut delivery = None;
    for task in tasks
        .iter()
        .filter(|task| task.status == HumanTaskStatus::Pending)
    {
        match task.kind {
            HumanTaskKind::Approval if task.step == BRIEF_STEP => {
                brief.get_or_insert(task);
            }
            HumanTaskKind::Approval if offers_approve(task) => {
                plan.get_or_insert(task);
            }
            HumanTaskKind::DeliveryApproval if offers_approve(task) => {
                delivery.get_or_insert(task);
            }
            _ => pending.for_the_app.push(task),
        }
    }
    pending.approvable = brief
        .map(Approvable::Brief)
        .or_else(|| plan.map(Approvable::Plan))
        .or_else(|| delivery.map(Approvable::Delivery));
    pending
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::HumanTaskOption;

    fn task(id: &str, kind: HumanTaskKind, step: &str, options: &[&str]) -> HumanTaskItem {
        HumanTaskItem {
            id: id.to_owned(),
            feature_id: "f".to_owned(),
            step: step.to_owned(),
            kind,
            title: id.to_owned(),
            instructions_md: String::new(),
            options: options
                .iter()
                .map(|option| HumanTaskOption {
                    id: (*option).to_owned(),
                    label: (*option).to_owned(),
                    description: None,
                })
                .collect(),
            expected_response: String::new(),
            status: HumanTaskStatus::Pending,
            response: None,
            created_at: String::new(),
            resolved_at: None,
        }
    }

    #[test]
    fn permissions_questions_and_blocks_are_never_approvable() {
        for kind in [
            HumanTaskKind::Permission,
            HumanTaskKind::Question,
            HumanTaskKind::MissingSetup,
            HumanTaskKind::ManualVerification,
            HumanTaskKind::TechnicalBlock,
        ] {
            // Even when the task offers an option called `approve`.
            let tasks = vec![task("t", kind, "step", &["approve", "reject"])];
            let pending = classify(&tasks);
            assert!(pending.approvable.is_none(), "{kind:?}");
            assert_eq!(pending.for_the_app.len(), 1);
        }
    }

    #[test]
    fn brief_plan_and_delivery_are_recognized() {
        let tasks = vec![task("b", HumanTaskKind::Approval, "brief", &["approve"])];
        assert!(matches!(
            classify(&tasks).approvable,
            Some(Approvable::Brief(_))
        ));
        let tasks = vec![task(
            "p",
            HumanTaskKind::Approval,
            "plan",
            &["approve", "reject"],
        )];
        assert!(matches!(
            classify(&tasks).approvable,
            Some(Approvable::Plan(_))
        ));
        let tasks = vec![task(
            "d",
            HumanTaskKind::DeliveryApproval,
            "delivery",
            &["approve"],
        )];
        assert!(matches!(
            classify(&tasks).approvable,
            Some(Approvable::Delivery(_))
        ));
    }

    #[test]
    fn an_approval_without_an_approve_option_is_left_to_the_app() {
        let tasks = vec![task("p", HumanTaskKind::Approval, "plan", &["yes"])];
        let pending = classify(&tasks);
        assert!(pending.approvable.is_none());
        assert_eq!(pending.for_the_app.len(), 1);
    }

    #[test]
    fn resolved_tasks_are_ignored_and_the_rest_is_reported() {
        let mut done = task("done", HumanTaskKind::Approval, "plan", &["approve"]);
        done.status = HumanTaskStatus::Resolved;
        let tasks = vec![
            done,
            task("perm", HumanTaskKind::Permission, "dev", &["allow"]),
            task(
                "d",
                HumanTaskKind::DeliveryApproval,
                "delivery",
                &["approve"],
            ),
        ];
        let pending = classify(&tasks);
        assert!(matches!(pending.approvable, Some(Approvable::Delivery(t)) if t.id == "d"));
        assert_eq!(pending.for_the_app.len(), 1);
        assert_eq!(pending.for_the_app[0].id, "perm");
    }
}
