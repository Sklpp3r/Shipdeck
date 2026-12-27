//! What the GUI and the CLI share: folders, the one-at-a-time lock and script preparation.

use anyhow::{Context, Result};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use super::config::{Config, Game};
use super::{steamcmd, vdf};
use crate::{app, t};

pub fn config_path() -> PathBuf {
    app::config_dir().join("config.json")
}

pub fn managed_dir() -> PathBuf {
    app::data_dir().join("steamcmd")
}

pub fn managed_exe() -> PathBuf {
    managed_dir().join(steamcmd::EXE_NAME)
}

pub fn steamcmd_exe(config: &Config) -> PathBuf {
    config.steamcmd.clone().unwrap_or_else(managed_exe)
}

pub fn builds_page(app_id: &str) -> String {
    format!("https://partner.steamgames.com/apps/builds/{}", app_id.trim())
}

/// Held while SteamCMD runs. The system releases it when the file closes, even after a crash.
pub struct Lock(#[allow(dead_code)] Option<File>);

/// `None` means another window or command is already using SteamCMD.
pub fn lock_at(dir: &Path) -> Result<Option<Lock>> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let file = File::create(dir.join("steamcmd.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Lock(Some(file)))),
        Err(TryLockError::WouldBlock) => Ok(None),
        // Some network drives have no locks; that is no reason to block an upload.
        Err(TryLockError::Error(_)) => Ok(Some(Lock(None))),
    }
}

pub fn lock() -> Result<Option<Lock>> {
    lock_at(&app::data_dir())
}

/// Everything that must be fixed before SteamCMD is worth starting.
pub fn preflight(config: &Config, game: &Game) -> Vec<String> {
    let mut problems = game.problems();
    if config.username.trim().is_empty() {
        problems.push(t!("Enter your Steam username in Settings."));
    }
    if !steamcmd_exe(config).is_file() {
        problems.push(t!("SteamCMD is not installed yet."));
    }
    problems.extend(steamcmd::missing_libraries());
    problems
}

/// Write the build script and return SteamCMD's arguments.
pub fn prepare(config: &Config, game: &Game, preview: bool) -> Result<Vec<String>> {
    let dir = app::data_dir().join("builds").join(game.app_id.trim());
    let output = dir.join("output");
    std::fs::create_dir_all(&output).with_context(|| format!("cannot create {}", output.display()))?;
    let script = dir.join("app_build.vdf");
    std::fs::write(&script, vdf::build_script(game, &output, preview))
        .with_context(|| format!("cannot write {}", script.display()))?;
    Ok(vec![
        "+login".into(),
        config.username.trim().into(),
        "+run_app_build".into(),
        script.display().to_string(),
        "+quit".into(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock_at(dir.path()).unwrap();
        assert!(first.is_some());
        assert!(lock_at(dir.path()).unwrap().is_none());
        drop(first);
        assert!(lock_at(dir.path()).unwrap().is_some());
    }
}
