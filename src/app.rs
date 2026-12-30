//! Identity of the application. Everything that names the product lives here.

pub const NAME: &str = "Shipdeck";
pub const ID: &str = "shipdeck";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "Sklpp3r/Shipdeck";
pub const USER_AGENT: &str = concat!("Shipdeck/", env!("CARGO_PKG_VERSION"));
/// File name (without extension) of the packaged app.
pub const PACKAGE: &str = "Shipdeck";
/// Extension of studio project backups.
pub const PROJECT_EXT: &str = "capsule";

/// Set by the Windows console wrapper so the GUI binary knows it runs as a CLI.
pub const ENV_CLI: &str = "SHIPDECK_CLI";
/// Overrides the config and data folders; used by tests and portable setups.
pub const ENV_HOME: &str = "SHIPDECK_HOME";
#[cfg(debug_assertions)]
pub const ENV_UPDATE_URL: &str = "SHIPDECK_UPDATE_URL";

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Name of the folders before the app was called Shipdeck.
const OLD_ID: &str = "samovar";

fn home() -> Option<PathBuf> {
    std::env::var_os(ENV_HOME).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Our folder in `base`. A folder with the old name is taken over; while it is
/// in use and cannot be renamed, it is used as it is.
fn folder(base: &Path) -> PathBuf {
    let (new, old) = (base.join(ID), base.join(OLD_ID));
    if !new.exists() && old.is_dir() && std::fs::rename(&old, &new).is_err() {
        return old;
    }
    new
}

pub fn config_dir() -> PathBuf {
    match home() {
        Some(home) => home.join("config"),
        None => {
            static DIR: OnceLock<PathBuf> = OnceLock::new();
            DIR.get_or_init(|| folder(&dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")))).clone()
        }
    }
}

pub fn data_dir() -> PathBuf {
    match home() {
        Some(home) => home.join("data"),
        None => {
            static DIR: OnceLock<PathBuf> = OnceLock::new();
            DIR.get_or_init(|| folder(&dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")))).clone()
        }
    }
}

/// Write through a temporary sibling so a crash never leaves half a file behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_over_the_old_folder_once() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join(OLD_ID);
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("project"), "1").unwrap();
        let new = folder(base.path());
        assert_eq!(new, base.path().join(ID));
        assert_eq!(std::fs::read(new.join("project")).unwrap(), b"1");
        assert!(!old.exists());
        std::fs::create_dir(&old).unwrap();
        assert_eq!(folder(base.path()), new);
        assert!(old.exists());
    }
}
