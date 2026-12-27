use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::t;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Depot {
    pub name: String,
    pub id: String,
    pub path: String,
    pub exclusions: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub name: String,
    pub app_id: String,
    pub description: String,
    pub branch: String,
    pub depots: Vec<Depot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub username: String,
    pub steamcmd: Option<PathBuf>,
    pub skip_update_check: bool,
    pub games: Vec<Game>,
}

pub fn parse_id(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|id| *id > 0)
}

impl Depot {
    pub fn label(&self) -> String {
        let name = self.name.trim();
        match (name.is_empty(), self.id.trim()) {
            (false, _) => name.to_string(),
            (true, "") => t!("New depot"),
            (true, id) => t!("Depot {}", id),
        }
    }

    pub fn patterns(&self) -> Vec<String> {
        self.exclusions.split(',').map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect()
    }

    fn path_problem(&self) -> Option<String> {
        let label = self.label();
        let text = self.path.trim();
        if text.is_empty() {
            return Some(t!("{}: choose a build folder.", label));
        }
        if text.contains(['"', '\n']) {
            return Some(t!("{}: SteamCMD cannot read a folder path with quotes or line breaks.", label));
        }
        let path = Path::new(text);
        if !path.is_absolute() {
            return Some(t!("{}: the build folder must be a full path.", label));
        }
        match std::fs::read_dir(path).map(|mut entries| entries.next().is_none()) {
            Err(_) => Some(t!("{}: the build folder is missing or cannot be read.", label)),
            Ok(true) => Some(t!("{}: the build folder is empty.", label)),
            Ok(false) => None,
        }
    }
}

impl Game {
    pub fn title(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() { t!("Untitled game") } else { name.to_string() }
    }

    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if parse_id(&self.app_id).is_none() {
            problems.push(t!("App ID must be a number above 0."));
        }
        if matches!(self.branch.trim().to_lowercase().as_str(), "default" | "public") {
            problems.push(t!(
                "Steam does not allow setting the default branch live from an upload. Use a beta branch or leave it empty."
            ));
        }
        if self.depots.is_empty() {
            problems.push(t!("Add at least one depot."));
        }
        let mut seen = HashSet::new();
        for depot in &self.depots {
            match parse_id(&depot.id) {
                None => problems.push(t!("{}: Depot ID must be a number above 0.", depot.label())),
                Some(id) if !seen.insert(id) => problems.push(t!("Depot ID {} is used more than once.", id)),
                Some(_) => {}
            }
            problems.extend(depot.path_problem());
        }
        problems
    }
}

impl Config {
    /// A missing file is a fresh start; an unreadable one is an error so the
    /// caller can refuse to overwrite it.
    pub fn load(path: &Path) -> Result<Config> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        serde_json::from_str(&text).with_context(|| format!("{} is not valid", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::app::write_atomic(path, &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("cannot write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(folder: &Path) -> Game {
        Game {
            name: "Örnek".into(),
            app_id: " 480 ".into(),
            depots: vec![Depot { id: "481".into(), path: folder.display().to_string(), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn saves_and_loads_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/config.json");
        let config = Config { username: "dev".into(), games: vec![game(dir.path())], ..Default::default() };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn missing_is_default_but_broken_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        std::fs::write(&path, "{ nope").unwrap();
        assert!(Config::load(&path).is_err());
        std::fs::write(&path, r#"{"games":[{"app_id":"1"}]}"#).unwrap();
        assert_eq!(Config::load(&path).unwrap().games[0].app_id, "1");
    }

    #[test]
    fn validation() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(game(dir.path()).problems().len(), 1, "empty folder");
        std::fs::write(dir.path().join("game.exe"), "x").unwrap();
        assert!(game(dir.path()).problems().is_empty());

        let mut bad = game(dir.path());
        bad.branch = " Default ".into();
        bad.app_id = "0".into();
        bad.depots.push(bad.depots[0].clone());
        assert_eq!(bad.problems().len(), 3);

        let mut relative = game(dir.path());
        relative.depots[0].path = "build".into();
        assert_eq!(relative.problems().len(), 1);
        relative.depots[0].path = "/a\"b".into();
        assert_eq!(relative.problems().len(), 1);
        relative.depots.clear();
        assert_eq!(relative.problems().len(), 1);
    }
}
