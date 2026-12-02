use clap::Parser;
use kernd::cli::Cli;
use kernd::config::resolve_config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // clap handles `--version` and exits before any token is required.
    let cli = Cli::parse();
    let env_token = std::env::var("KERND_TOKEN").ok();
    // Fail on a missing token before touching the disk.
    let config = resolve_config(cli, env_token)?;
    std::fs::create_dir_all(&config.data_dir)?;
    let _guard = kernd::logging::init(&config.data_dir.join("logs"))?;
    kernd::run(config).await?;
    Ok(())
}
