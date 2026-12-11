use std::process::ExitCode;

use clap::Parser;
use kernd::cli::{Cli, Command};
use kernd::config::resolve_config;
use kernd::events::EventBus;
use kernd::instance::{InstanceError, InstanceLock};
use kernd::secrets::SecretRegistry;

fn main() -> anyhow::Result<ExitCode> {
    // clap handles `--version` and exits before any token is required.
    let cli = Cli::parse();
    // Before any thread starts: may re-execute the daemon with the user's
    // login-shell PATH, so the CLIs installed outside launchd's PATH are found.
    kernd::login_path::adopt_login_path();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(cli))
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    if let Some(Command::DebugAgent(args)) = cli.command {
        let code = kernd::debug_agent::run_debug_agent(args).await?;
        return Ok(code);
    }

    let env_token = std::env::var("KERND_TOKEN").ok();
    // Fail on a missing token before touching the disk.
    let config = resolve_config(cli, env_token)?;

    // Nothing else in the data dir is touched before this lock is held.
    let _lock = match InstanceLock::acquire(&config.data_dir) {
        Ok(lock) => lock,
        Err(InstanceError::AlreadyRunning) => {
            println!(
                "{}",
                kernd::instance::already_running_line(&config.data_dir)
            );
            return Ok(ExitCode::from(protocol::EXIT_ALREADY_RUNNING));
        }
        Err(err) => return Err(err.into()),
    };

    let secrets = SecretRegistry::new();
    secrets.register_auth_token(&config.token);
    let events = EventBus::new();
    let _guard =
        kernd::logging::init_with_sinks(&config.logs_dir(), secrets.clone(), events.clone())?;
    tracing::info!(
        source = kernd::login_path::adopted_source()
            .as_deref()
            .unwrap_or("none"),
        "login shell PATH"
    );
    kernd::run_with_runtime(config, secrets, events).await?;
    Ok(ExitCode::SUCCESS)
}
