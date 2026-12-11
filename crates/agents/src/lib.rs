//! Agent provider contract, process supervisor, stdio transports, fake replay
//! provider and Cursor adapter.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod contract;
pub mod cursor;
pub mod error;
pub mod events;
pub mod fake;
pub mod filesystem_sandbox;
pub mod git_access;
mod model_discovery;
pub mod model_tiers;
pub mod process_ledger;
pub mod provider_status_check;
pub mod registry;
pub mod repo_context;
pub mod schema;
pub mod supervisor;
pub mod transport;
pub mod turn_supervision;
pub mod usage_warning;

pub use antigravity::{AntigravityProvider, DEFAULT_ANTIGRAVITY_BINARY};
pub use claude::{
    ClaudeLaunchPlan, ClaudeProvider, DEFAULT_CLAUDE_BINARY, build_claude_launch_plan,
};
pub use codex::{
    CodexProvider, CodexThreadConfig, DEFAULT_CODEX_BINARY, build_codex_thread_config,
};
pub use contract::{
    AgentProvider, AgentRequestDecision, AgentRequestResponse, AgentSkill, AuthState, BoxFuture,
    DEFAULT_TURN_TIMEOUT, PermissionMode, ProviderCapabilities, ProviderModel, ProviderStatus,
    ProviderStatusNote, SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
pub use cursor::{
    CURSOR_CONFIG_DIR_ENV, CursorProvider, CursorTurnLaunchPlan, DEFAULT_CURSOR_BINARY,
    build_cursor_turn_plan, classify_cursor_error,
};
pub use error::{AgentError, ErrorClass};
pub use events::{
    AgentEvent, AgentRequestKind, FileChangeKind, MessageRole, PlanEntry, PlanStatus,
    RedactedEventSender, redact_agent_event,
};
pub use fake::{FakeProvider, RecordingSource};
pub use process_ledger::{LedgerEntry, ProcessIdentity, ProcessLedger, ReapOutcome, ReapReport};
pub use provider_status_check::{
    DEFAULT_STATUS_CHECK_TIMEOUT, classify_login_output, classify_provider_error,
    extract_iso_timestamp, normalize_version, resolve_binary_path, resolve_binary_path_in,
    run_passive_status,
};
pub use registry::{
    DEFAULT_PROVIDER_CACHE_TTL, ProviderEntry, ProviderListSnapshot, ProviderRefreshSnapshot,
    ProviderRegistry, SystemClock,
};
pub use repo_context::{RepoBrief, repo_context};
pub use schema::{
    drop_optional_nulls, extract_and_validate, extract_json_value, extract_strict_and_validate,
    strict_output_schema, validate_json_schema,
};
pub use supervisor::{
    CancelHandle, DEFAULT_CANCEL_GRACE, ProcessOutput, ProcessRegistry, ProcessSupervisor,
    SpawnObserver, SpawnSpec, StdioConfig, SupervisedChild,
};
pub use transport::{
    DEFAULT_MAX_LINE_BYTES, IncomingNotification, IncomingRequest, IncomingRequestResponder,
    JsonRpcChannels, JsonRpcId, StdioJsonRpc, StdioJsonl, StdioJsonlReader, StdioJsonlWriter,
};
pub use turn_supervision::{
    DEFAULT_IDLE_TIMEOUT, IDLE_WARN_AFTER, IdlePolicy, SupervisedTurn, Supervision, TurnClock,
    TurnMonitor, TurnState,
};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::AgentProvider;

    #[test]
    fn agent_provider_trait_is_dyn_compatible() {
        fn _assert_dyn(_: Arc<dyn AgentProvider>) {}
    }
}
