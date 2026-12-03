use std::process::ExitCode;

use clap::Parser;
use kernd::cli::{Cli, Command};
use kernd::config::resolve_config;
use kernd::events::EventBus;
use kernd::secrets::SecretRegistry;

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    // clap handles `--version` and exits before any token is required.
    let cli = Cli::parse();

    if let Some(Command::DebugAgent(args)) = cli.command {
        let code = kernd::debug_agent::run_debug_agent(args).await?;
        return Ok(code);
    }

    let env_token = std::env::var("KERND_TOKEN").ok();
    // Fail on a missing token before touching the disk.
    let config = resolve_config(cli, env_token)?;
    std::fs::create_dir_all(&config.data_dir)?;

    let secrets = SecretRegistry::new();
    secrets.register_auth_token(&config.token);
    let events = EventBus::new();
    let _guard =
        kernd::logging::init_with_sinks(&config.logs_dir(), secrets.clone(), events.clone())?;
    kernd::run_with_runtime(config, secrets, events).await?;
    Ok(ExitCode::SUCCESS)
}
