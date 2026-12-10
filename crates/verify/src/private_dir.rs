//! Private per-run directory for redacted logs.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const PRIVATE_DIR_MODE: u32 = 0o700;

pub(crate) fn prepare_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, Permissions::from_mode(PRIVATE_DIR_MODE))?;
    Ok(())
}
