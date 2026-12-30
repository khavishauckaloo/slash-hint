//! Where Slash Hint keeps things. Every folder it creates is readable by you only.

use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nix::unistd::getuid;

use super::env::Env;

/// The number of the user we run as.
pub fn user() -> u32 {
    getuid().as_raw()
}

const NAME: &str = "slash-hint";

#[derive(Clone, Debug)]
pub struct Paths {
    pub config_file: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub runtime: PathBuf,
}

impl Paths {
    pub fn of(env: &Env) -> Paths {
        let base = env.get("XDG_RUNTIME_DIR");
        let runtime = if !base.is_empty() && Path::new(base).is_dir() {
            Path::new(base).join(NAME)
        } else {
            PathBuf::from(format!("/tmp/{NAME}-{}", user()))
        };
        Paths {
            config_file: env.folder("XDG_CONFIG_HOME", ".config").join(NAME).join("config.toml"),
            data: env.folder("XDG_DATA_HOME", ".local/share").join(NAME),
            state: env.folder("XDG_STATE_HOME", ".local/state").join(NAME),
            runtime,
        }
    }

    pub fn database(&self) -> PathBuf {
        self.state.join("slash-hint.db")
    }

    /// While this file exists nothing is learned.
    pub fn private_marker(&self) -> PathBuf {
        self.state.join("private")
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("daemon.sock")
    }

    pub fn window_socket(&self) -> PathBuf {
        self.runtime.join("popup.sock")
    }

    pub fn sessions(&self) -> PathBuf {
        self.runtime.join("sessions")
    }
}

/// True for a real folder that belongs to us and nobody else can open.
pub fn is_private(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|info| info.is_dir() && info.uid() == user() && info.mode() & 0o077 == 0)
}

/// Create a folder only the user can open, or fail if it is not safe to use.
///
/// /tmp is shared, so somebody else could have made the folder first.
pub fn make_private(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), fs::create_dir_all)?;
    match DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let info = fs::symlink_metadata(path)?;
            if !info.is_dir() || info.uid() != user() {
                let text = format!("{} belongs to somebody else", path.display());
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, text));
            }
            fs::set_permissions(path, Permissions::from_mode(0o700))
        }
        done => done,
    }
}

/// A path as people write it, with ~ for the home folder.
pub fn short(path: &Path, env: &Env) -> String {
    match path.strip_prefix(env.home()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}
