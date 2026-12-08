//! Finds the running `kernd` of a data dir, or launches one and waits for it.
//!
//! Two CLIs started together may both launch `kernd`; the lock of the data
//! dir lets one win and the other exit with its documented code, so both end
//! up connected to the same one.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use protocol::{ENDPOINT_FILE_NAME, EXIT_ALREADY_RUNNING, EndpointFile};

use crate::connection::Client;
use crate::errors::CliError;

/// Overrides where the `kernd` binary is, for development and tests.
pub const KERND_PATH_ENV: &str = "KERN_KERND_PATH";
const POLL: Duration = Duration::from_millis(50);

pub struct Options {
    pub data_dir: PathBuf,
    pub worktrees_dir: Option<PathBuf>,
    pub start_timeout: Duration,
}

pub fn default_data_dir() -> Result<PathBuf, CliError> {
    let dirs = directories::BaseDirs::new().ok_or_else(|| {
        CliError::unavailable("no se pudo determinar la carpeta de datos; usá --data-dir")
    })?;
    Ok(dirs.data_dir().join("app.kern.desktop"))
}

pub fn read_endpoint(data_dir: &Path) -> Option<EndpointFile> {
    let bytes = std::fs::read(data_dir.join(ENDPOINT_FILE_NAME)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Connects to the `kernd` of the data dir, launching one when none answers.
pub async fn locate(options: &Options) -> Result<(Client, EndpointFile), CliError> {
    if let Some(found) = probe(&options.data_dir).await {
        return Ok(found);
    }
    let kernd = kernd_binary()?;
    let mut launched = Some(launch(&kernd, options)?);
    let deadline = Instant::now() + options.start_timeout;
    loop {
        if let Some(found) = probe(&options.data_dir).await {
            return Ok(found);
        }
        if let Some(child) = launched.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            match status.code() {
                // Another kernd holds the data dir: wait until it is listening.
                Some(code) if code == i32::from(EXIT_ALREADY_RUNNING) => launched = None,
                Some(code) => {
                    return Err(CliError::unavailable(format!(
                        "kernd terminó al arrancar (código {code}); revisá los logs en {}",
                        options.data_dir.join("logs").display()
                    )));
                }
                None => {
                    return Err(CliError::unavailable("kernd terminó al arrancar"));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(CliError::unavailable(format!(
                "kernd no respondió después de {} s",
                options.start_timeout.as_secs()
            )));
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn probe(data_dir: &Path) -> Option<(Client, EndpointFile)> {
    let endpoint = read_endpoint(data_dir)?;
    let client = Client::connect(&endpoint).await.ok()?;
    Some((client, endpoint))
}

/// Next to this binary with symlinks resolved, or the development override.
pub fn kernd_binary() -> Result<PathBuf, CliError> {
    if let Some(path) = std::env::var_os(KERND_PATH_ENV).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(CliError::unavailable(format!(
                "{KERND_PATH_ENV} apunta a {}, que no existe",
                path.display()
            )))
        };
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|err| {
            CliError::unavailable(format!("no se encontró el binario de kern: {err}"))
        })?;
    let sibling = exe.with_file_name("kernd");
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err(CliError::unavailable(format!(
            "no se encontró kernd junto a kern ({}); definí {KERND_PATH_ENV}",
            sibling.display()
        )))
    }
}

/// The token goes through the environment, never the command line.
fn launch(kernd: &Path, options: &Options) -> Result<Child, CliError> {
    let mut command = Command::new(kernd);
    command
        .arg("--data-dir")
        .arg(&options.data_dir)
        .arg("--exit-when-idle")
        .env("KERND_TOKEN", random_token()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(worktrees) = &options.worktrees_dir {
        command.arg("--worktrees-dir").arg(worktrees);
    }
    command
        .spawn()
        .map_err(|err| CliError::unavailable(format!("no se pudo lanzar kernd: {err}")))
}

fn random_token() -> Result<String, CliError> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|err| CliError::unavailable(format!("no se pudo generar un token: {err}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
