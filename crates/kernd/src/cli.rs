use std::path::PathBuf;

use clap::Parser;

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
}
