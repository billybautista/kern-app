//! `kern`: a thin command line client of `kernd`, over the same WebSocket
//! API as the app. It finds a running `kernd` or launches one.

mod approval;
mod args;
mod commands;
mod connection;
mod discovery;
mod errors;
mod lookup;
mod output_text;
mod terminal_text;

use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;

use args::{Cli, Command, FeatureCommand};
use commands::Session;
use errors::CliError;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("kern: {}", terminal_text::clean(&err.to_string()));
            ExitCode::from(err.exit_code())
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode, CliError> {
    let data_dir = match cli.data_dir {
        Some(dir) => dir,
        None => discovery::default_data_dir()?,
    };
    let options = discovery::Options {
        data_dir,
        worktrees_dir: cli.worktrees_dir,
        start_timeout: Duration::from_secs(cli.start_timeout_secs),
    };
    let (client, endpoint) = discovery::locate(&options).await?;
    if client.server_version != env!("CARGO_PKG_VERSION") {
        eprintln!(
            "kern: aviso: kernd es {} y kern es {}",
            terminal_text::clean_line(&client.server_version),
            env!("CARGO_PKG_VERSION")
        );
    }
    let mut session = Session {
        client,
        endpoint,
        json: cli.json,
    };
    match cli.command {
        Command::Status => commands::status(&mut session).await,
        Command::Inbox => commands::inbox(&mut session).await,
        Command::Feature { action } => match action {
            FeatureCommand::New { text, workspace } => {
                commands::feature_new(&mut session, &text, workspace.as_deref()).await
            }
            FeatureCommand::List { workspace } => {
                commands::feature_list(&mut session, workspace.as_deref()).await
            }
            FeatureCommand::Approve { id } => commands::feature_approve(&mut session, &id).await,
            FeatureCommand::Report { id } => commands::feature_report(&mut session, &id).await,
        },
    }
}
