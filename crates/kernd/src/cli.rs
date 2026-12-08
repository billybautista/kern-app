use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Kern daemon command line.
///
/// The token is deliberately not read through clap's `env` feature so that
/// `--help` never shows the value of `KERND_TOKEN`.
#[derive(Debug, Parser)]
#[command(name = "kernd", version, about)]
pub struct Cli {
    /// Port to listen on at 127.0.0.1 (0 lets the OS pick one).
    #[arg(long, default_value_t = 0)]
    pub port: u16,

    /// Data directory (default: the platform data dir plus `app.kern.desktop`).
    #[arg(long)]
    pub data_dir: Option<PathBuf>,

    /// Authentication token (falls back to the KERND_TOKEN environment variable).
    #[arg(long)]
    pub token: Option<String>,

    /// Root directory for isolated git worktrees (default: `~/.kern/worktrees`).
    #[arg(long)]
    pub worktrees_dir: Option<PathBuf>,

    /// Path to the GitHub CLI binary (`gh` by default).
    #[arg(long)]
    pub gh_path: Option<PathBuf>,

    /// Exit after 10 minutes with no connected client and no feature running or queued.
    #[arg(long)]
    pub exit_when_idle: bool,

    /// Idle time in seconds for `--exit-when-idle` (a test hook).
    #[arg(long, hide = true, default_value_t = 600)]
    pub idle_timeout_secs: u64,

    /// Optional one-shot utility subcommand (runs without starting the WebSocket daemon).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Utility subcommands exposed by the `kernd` binary.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Execute a single agent turn and stream redacted normalized events as JSON lines to stdout.
    DebugAgent(DebugAgentArgs),
}

/// Permission mode flag for `kernd debug-agent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DebugPermissionMode {
    Read,
    Write,
}

/// Arguments for `kernd debug-agent <provider> "<prompt>"`.
#[derive(Debug, Args)]
pub struct DebugAgentArgs {
    /// Agent provider identifier (`claude`, `codex`, `cursor`, or `fake`).
    pub provider: String,

    /// Prompt text to send to the agent.
    pub prompt: String,

    /// Working directory for the agent turn (defaults to current working directory).
    #[arg(long)]
    pub cwd: Option<PathBuf>,

    /// Permission mode granted to the agent (`read` by default to avoid unintended writes).
    #[arg(long, value_enum, default_value_t = DebugPermissionMode::Read)]
    pub permission: DebugPermissionMode,

    /// Optional model identifier passed to the provider.
    #[arg(long)]
    pub model: Option<String>,

    /// Turn timeout in seconds.
    #[arg(long, default_value_t = 300)]
    pub timeout_secs: u64,

    /// Custom binary path for CLI-backed providers (`claude`, `codex`, `cursor`).
    #[arg(long)]
    pub binary: Option<PathBuf>,

    /// Path to a `.jsonl` recording file (required when provider is `fake`).
    #[arg(long)]
    pub fixture: Option<PathBuf>,
}
