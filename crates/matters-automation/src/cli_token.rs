//! The command line's token file (#200, decided there: a file, not the
//! keyring). Allowing the command line in preferences writes its token to
//! `matters/cli-token` in the app's configuration directory, readable by
//! this user only (0600), so `matters` (#69) works without `--token`;
//! revoking it removes the file.
//!
//! Where the app writes it depends on how Matters is installed:
//! - **On the host**, `$XDG_CONFIG_HOME/matters/cli-token` (usually
//!   `~/.config/matters/cli-token`).
//! - **As a Flatpak**, the sandbox's own configuration directory:
//!   `~/.var/app/io.github.thestephenromano.Matters/config/matters/cli-token`.
//!
//! The command line reads with [`find`], which looks in both, so a
//! `matters` run on the host finds the token a Flatpak install wrote, and
//! one run inside the sandbox (`flatpak run --command=matters …`) finds it
//! as its own configuration.
//!
//! Any program running as this user can read the file, as it could read an
//! unlocked keyring. That is the stated limit (#197): whatever the command
//! line is allowed, any program with shell access can do.

use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::clients::Token;

/// The token file's path under a configuration directory.
fn under(config: &Path) -> PathBuf {
    config.join("matters").join("cli-token")
}

/// Where the app keeps the command line's token: `matters/cli-token` in
/// its configuration directory, beside the settings. Inside the Flatpak
/// that is the sandbox's.
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| under(&dir))
}

/// Where the command line looks for the token, in order, for a user whose
/// configuration directory is `config` and home is `home`: its own
/// configuration (a host install, or the command line run inside the
/// Flatpak), then the Flatpak install's.
pub fn candidates(config: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let flatpak = home.map(|home| {
        under(
            &home
                .join(".var")
                .join("app")
                .join(crate::BUS_NAME)
                .join("config"),
        )
    });
    config.map(under).into_iter().chain(flatpak).collect()
}

/// The command line's token, from the first of [`candidates`] that holds
/// one, or `None` when the command line is not allowed.
pub fn find() -> io::Result<Option<String>> {
    let config = dirs::config_dir();
    let home = dirs::home_dir();
    for path in candidates(config.as_deref(), home.as_deref()) {
        if let Some(token) = read(&path)? {
            return Ok(Some(token));
        }
    }
    Ok(None)
}

/// Write `token` to `path`, readable and writable by this user only
/// (0600: the file's mode protects it, whatever its directory's). The file
/// is written beside it and renamed into place, so a reader never sees half
/// a token, and a token file already there is replaced. On any failure
/// nothing of the token is left on disk.
pub fn write(path: &Path, token: &Token) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("the token file needs a directory"))?;
    // A directory made here is this user's alone; one already there (the
    // settings') keeps its mode.
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let partial = path.with_extension("partial");
    let _ = std::fs::remove_file(&partial);
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        // The mode a file is created with is narrowed by the umask only;
        // make sure of it before the token goes in.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(token.as_str().as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        std::fs::rename(&partial, path)?;
        // The rename itself, so a crash can't lose the file while the app
        // counts the command line allowed.
        std::fs::File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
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
