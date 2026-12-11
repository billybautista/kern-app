//! Kern domain model.
//!
//! Pure code only: no filesystem, network or process access. Everything here
//! must be testable without side effects (see `AGENTS.md`).

pub mod backlog;
pub mod board;
pub mod clock;
pub mod env_policy;
pub mod human_task;
pub mod integration_rules;
pub mod model_catalog;
pub mod plan_approval;
pub mod quota;
pub mod redactor;
pub mod scheduler;
pub mod state_machine;
pub mod task_traits;
pub mod waves;

pub use backlog::{BacklogEntry, BacklogError, WorkState, Zone, validate_backlog};
pub use board::{
    BoardColumn, BoardPlacement, BoardStage, BoardWait, QueueWait, place_delivered, place_task,
};
pub use clock::{
    Clock, ClockError, ClockInterval, FakeClock, FeatureDurations, IntervalKind,
    OrphanRecoveryPlan, compute_durations, format_rfc3339_ms, parse_rfc3339_ms,
    plan_orphan_recovery, validate_intervals,
};
pub use env_policy::{DEFAULT_MINIMAL_VARS, EnvPolicy};
pub use human_task::{
    HumanTask, HumanTaskError, HumanTaskKind, HumanTaskOption, HumanTaskResponse, HumanTaskStatus,
    resolve_human_task, validate_human_task_response, validate_new_human_task,
};
pub use redactor::{
    MIN_LITERAL_SECRET_LEN, REDACTED, Redactor, RedactorBuilder, StreamRedactor,
    parse_dotenv_values,
};
pub use state_machine::{
    FeatureCommand, FeatureDomainEvent, FeatureState, FeatureStatus, IntervalAction,
    TransitionError, TransitionOutcome, transition,
};

pub use integration_rules::{files_outside_zone, renumber_migrations};
/// Version of the Kern core crate.
pub use model_catalog::{
    ModelCapabilities, ModelCatalog, ModelEntry, ModelTier, ProviderAvailability,
};
pub use plan_approval::is_plan_approval;
pub use quota::{DEFAULT_WINDOW_MS, ProviderQuota, QuotaStatus};
pub use scheduler::{
    MAX_PENDING_DECISIONS, QueueReason, Schedule, ScheduledTask, blocked_dependencies, schedule,
    without_skipped,
};
pub use task_traits::{TaskKind, TaskRisk, TaskTraitError};
pub use waves::{WavePlan, plan_waves};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
