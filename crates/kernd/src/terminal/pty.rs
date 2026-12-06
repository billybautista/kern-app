//! Opens a PTY with the minimal environment allowed for child processes.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kern_core::EnvPolicy;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use crate::terminal::TerminalError;

pub struct OpenedPty {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub master: Box<dyn portable_pty::MasterPty + Send>,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
}

pub fn spawn_shell(cwd: &Path, cols: u16, rows: u16) -> Result<OpenedPty, TerminalError> {
    let system = native_pty_system();
    let pair = system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| TerminalError::Io(err.to_string()))?;
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|err| TerminalError::Io(err.to_string()))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|err| TerminalError::Io(err.to_string()))?;

    let mut command = CommandBuilder::new(shell_program());
    command.cwd(cwd);
    command.env_clear();
    for (key, value) in minimal_env() {
        command.env(key, value);
    }

    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|err| TerminalError::Io(err.to_string()))?;

    Ok(OpenedPty {
        reader,
        writer,
        master: pair.master,
        child,
    })
}

pub fn resize_master(
    master: &dyn portable_pty::MasterPty,
    cols: u16,
    rows: u16,
) -> Result<(), TerminalError> {
    master
        .resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| TerminalError::Io(err.to_string()))
}

fn shell_program() -> PathBuf {
    let fallback = PathBuf::from("/bin/sh");
    if fallback.is_file() {
        return fallback;
    }
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or(fallback)
}

fn minimal_env() -> BTreeMap<String, String> {
    let host = std::env::vars().collect::<BTreeMap<_, _>>();
    let mut overrides = BTreeMap::new();
    overrides.insert("TERM".to_owned(), "xterm-256color".to_owned());
    EnvPolicy::minimal().resolve(&host, &overrides)
}
