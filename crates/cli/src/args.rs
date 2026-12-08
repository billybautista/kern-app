use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Exit codes of `kern`, besides 2 which clap uses for a wrong command line.
pub mod exit {
    /// kernd refused the request or something unexpected failed.
    pub const FAILED: u8 = 1;
    /// kernd could not be found, started or reached.
    pub const UNAVAILABLE: u8 = 3;
    /// The workspace or feature asked for does not exist or is ambiguous.
    pub const NOT_FOUND: u8 = 4;
    /// `approve` had nothing it is allowed to approve.
    pub const NOTHING_TO_APPROVE: u8 = 5;
}

#[derive(Debug, Parser)]
#[command(name = "kern", version, about = "Cliente de línea de comandos de Kern")]
pub struct Cli {
    /// Carpeta de datos de kernd (por defecto la de la app).
    #[arg(long, global = true)]
    pub data_dir: Option<PathBuf>,

    /// Carpeta de worktrees con la que se lanza kernd si hace falta.
    #[arg(long, global = true)]
    pub worktrees_dir: Option<PathBuf>,

    /// Salida en JSON, para scripts.
    #[arg(long, global = true)]
    pub json: bool,

    /// Segundos que se espera a que kernd arranque.
    #[arg(long, global = true, default_value_t = 20, hide = true)]
    pub start_timeout_secs: u64,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Estado de kernd y de la actividad.
    Status,
    /// Trabajar con features.
    Feature {
        #[command(subcommand)]
        action: FeatureCommand,
    },
    /// Tareas que esperan una respuesta tuya.
    Inbox,
}

#[derive(Debug, Subcommand)]
pub enum FeatureCommand {
    /// Crea una feature con el texto dado.
    New {
        /// Qué querés construir.
        text: String,
        /// Workspace por nombre o id (obligatorio si hay más de uno).
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Lista las features.
    List {
        /// Solo las de este workspace (nombre o id).
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Aprueba el brief, el plan o la entrega que esperan.
    Approve {
        /// Id legible (FEAT-001) o interno.
        id: String,
    },
    /// Muestra el reporte de una feature.
    Report {
        /// Id legible (FEAT-001) o interno.
        id: String,
    },
}
