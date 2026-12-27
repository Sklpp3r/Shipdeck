//! Identity of the application. Everything that names the product lives here.

pub const NAME: &str = "Samovar";
pub const ID: &str = "samovar";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "Sklpp3r/Samovar";
pub const USER_AGENT: &str = concat!("Samovar/", env!("CARGO_PKG_VERSION"));
/// File name (without extension) of the packaged app.
pub const PACKAGE: &str = "Samovar";
/// Extension of studio project backups.
pub const PROJECT_EXT: &str = "capsule";

/// Set by the Windows console wrapper so the GUI binary knows it runs as a CLI.
pub const ENV_CLI: &str = "SAMOVAR_CLI";
/// Overrides the config and data folders; used by tests and portable setups.
pub const ENV_HOME: &str = "SAMOVAR_HOME";
#[cfg(debug_assertions)]
pub const ENV_UPDATE_URL: &str = "SAMOVAR_UPDATE_URL";

use std::path::PathBuf;

fn home() -> Option<PathBuf> {
    std::env::var_os(ENV_HOME).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    match home() {
        Some(home) => home.join("config"),
        None => dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(ID),
    }
}

pub fn data_dir() -> PathBuf {
    match home() {
        Some(home) => home.join("data"),
        None => dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(ID),
    }
}

/// Write through a temporary sibling so a crash never leaves half a file behind.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}
