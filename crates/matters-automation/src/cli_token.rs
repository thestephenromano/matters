//! The command line's token file (#200, decided there: a file, not the
//! keyring). Allowing the command line in preferences writes its token to
//! `$XDG_CONFIG_HOME/matters/cli-token`, readable by this user only, so
//! `matters` (#69) works without `--token`; revoking it removes the file.
//!
//! Any program running as this user can read the file, as it could read an
//! unlocked keyring. That is the stated limit (#197): whatever the command
//! line is allowed, any program with shell access can do.

use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::clients::Token;

/// Where the command line's token is kept: `matters/cli-token` in the
/// user's configuration directory, beside the settings.
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("matters").join("cli-token"))
}

/// Write `token` to `path`, readable and writable by this user only. The
/// file is written beside it and renamed into place, so a reader never sees
/// half a token, and a token file already there is replaced.
pub fn write(path: &Path, token: &Token) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("the token file needs a directory"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let partial = path.with_extension("partial");
    let _ = std::fs::remove_file(&partial);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)?;
    file.write_all(token.as_str().as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    // The mode the file was created with is narrowed by the umask only;
    // make sure of it.
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&partial, path)
}

/// Remove the token file at `path`; one that is not there is already gone.
pub fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The token in the file at `path`, as the command line reads it, or
/// `None` when the command line is not allowed (no file).
pub fn read(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
