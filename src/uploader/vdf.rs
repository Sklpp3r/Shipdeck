//! Reader and writer for Valve's build scripts.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use super::config::{Depot, Game};
use crate::t;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Block(Vec<(String, Value)>),
}

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Open,
    Close,
}

fn tokenize(source: &str) -> Result<Vec<Token>> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut tokens = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|c| *c == '\n');
            }
            '[' => {
                chars.by_ref().find(|c| *c == ']');
            }
            '"' => {
                // A backslash is an ordinary character: "..\content\" ends at the quote.
                let mut text = String::new();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some(c) => text.push(c),
                        None => bail!("a quote is never closed"),
                    }
                }
                tokens.push(Token::Text(text));
            }
            c => {
                let mut text = String::from(c);
                while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"')) {
                    text.push(c);
                }
                tokens.push(Token::Text(text));
            }
        }
    }
    Ok(tokens)
}

pub fn parse(source: &str) -> Result<Vec<(String, Value)>> {
    let mut stack: Vec<(String, Vec<(String, Value)>)> = vec![(String::new(), Vec::new())];
    let mut key: Option<String> = None;
    for token in tokenize(source)? {
        match (token, key.take()) {
            (Token::Text(text), None) => key = Some(text),
            (Token::Text(text), Some(name)) => {
                stack.last_mut().context("empty stack")?.1.push((name, Value::Text(text)));
            }
            (Token::Open, Some(name)) => stack.push((name, Vec::new())),
            (Token::Open, None) => bail!("a block has no name"),
            (Token::Close, None) if stack.len() > 1 => {
                let (name, items) = stack.pop().context("empty stack")?;
                stack.last_mut().context("empty stack")?.1.push((name, Value::Block(items)));
            }
            (Token::Close, None) => bail!("there is an extra closing brace"),
            (Token::Close, Some(name)) => bail!("\"{name}\" has no value"),
        }
    }
    if let Some(name) = key {
        bail!("\"{name}\" has no value");
    }
    if stack.len() != 1 {
        bail!("a block is never closed");
    }
    Ok(stack.remove(0).1)
}

fn find<'a>(items: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    items.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

fn text<'a>(items: &'a [(String, Value)], key: &str) -> Option<&'a str> {
    match find(items, key) {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

fn clean(text: &str) -> String {
    text.trim().replace('"', "'").replace(['\r', '\n'], " ")
}

fn path_text(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() }
}

pub fn build_script(game: &Game, output: &Path, preview: bool) -> String {
    let mut out = String::from("\"AppBuild\"\n{\n");
    let mut line = |depth: usize, key: &str, value: Option<&str>| {
        out.push_str(&"\t".repeat(depth));
        match value {
            Some(value) => out.push_str(&format!("\"{key}\" \"{value}\"\n")),
            None => out.push_str(&format!("{key}\n")),
        }
    };
    line(1, "AppID", Some(game.app_id.trim()));
    line(1, "Desc", Some(&clean(&game.description)));
    line(1, "Preview", Some(if preview { "1" } else { "0" }));
    let branch = clean(&game.branch);
    if !preview && !branch.is_empty() {
        line(1, "SetLive", Some(&branch));
    }
    line(1, "BuildOutput", Some(&path_text(&output.display().to_string())));
    line(1, "\"Depots\"", None);
    line(1, "{", None);
    for depot in &game.depots {
        line(2, &format!("\"{}\"", depot.id.trim()), None);
        line(2, "{", None);
        line(3, "ContentRoot", Some(&path_text(depot.path.trim())));
        line(3, "\"FileMapping\"", None);
        line(3, "{", None);
        line(4, "LocalPath", Some("*"));
        line(4, "DepotPath", Some("."));
        line(4, "Recursive", Some("1"));
        line(3, "}", None);
        for pattern in depot.patterns() {
            line(3, "FileExclusion", Some(&clean(&pattern)));
        }
        line(2, "}", None);
    }
    line(1, "}", None);
    out.push_str("}\n");
    out
}

pub struct Imported {
    pub game: Game,
    pub notes: Vec<String>,
}

fn read(path: &Path) -> Result<Vec<(String, Value)>> {
    let bytes = std::fs::read(path).with_context(|| t!("Cannot read {}", path.display()))?;
    parse(&String::from_utf8_lossy(&bytes)).with_context(|| t!("{} is not a valid script", path.display()))
}

/// Resolve a script path the way SteamCMD does, relative to the script's folder.
fn resolve(base: &Path, relative: &str) -> PathBuf {
    let relative = if cfg!(windows) { relative.to_string() } else { relative.replace('\\', "/") };
    let joined = base.join(relative);
    let full = joined.canonicalize().unwrap_or(joined);
    // Windows returns \\?\C:\..., which SteamCMD does not understand.
    let shown = full.to_string_lossy();
    match shown.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => full,
    }
}

fn guess_name(path: &str) -> String {
    let lower = path.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    // "darwin" contains "win", so macOS is checked first.
    if has(&["macos", "osx", "darwin"]) {
        "macOS"
    } else if has(&["windows", "win64", "win32"]) {
        "Windows"
    } else if has(&["linux"]) {
        "Linux"
    } else {
        ""
    }
    .to_string()
}

pub fn import(path: &Path) -> Result<Imported> {
    let root = read(path)?;
    let Some(Value::Block(app)) = find(&root, "AppBuild") else {
        bail!(t!("This is not an app build script. Choose the app_<id>.vdf file."));
    };
    let mut notes = Vec::new();
    let folder = path.parent().unwrap_or(Path::new("."));
    let content_root = text(app, "ContentRoot").map(|r| resolve(folder, r)).unwrap_or_else(|| folder.to_path_buf());

    for (key, _) in app {
        let known = ["appid", "desc", "setlive", "contentroot", "buildoutput", "depots", "preview", "verbose"];
        if !known.contains(&key.to_lowercase().as_str()) {
            notes.push(t!("\"{}\" is not supported and was skipped.", key));
        }
    }

    let mut game = Game {
        app_id: text(app, "AppID").unwrap_or_default().trim().to_string(),
        description: text(app, "Desc").unwrap_or_default().to_string(),
        branch: text(app, "SetLive").unwrap_or_default().to_string(),
        ..Default::default()
    };

    let depots = match find(app, "Depots") {
        Some(Value::Block(items)) => items.as_slice(),
        _ => &[],
    };
    for (id, value) in depots {
        let external;
        let (items, base) = match value {
            Value::Block(items) => (items.as_slice(), folder.to_path_buf()),
            Value::Text(file) => {
                let file = resolve(folder, file);
                let parsed = read(&file)?;
                let Some(Value::Block(items)) = find(&parsed, "DepotBuild").or(find(&parsed, "DepotBuildConfig")).cloned() else {
                    bail!(t!("{} is not a depot script.", file.display()));
                };
                external = items;
                let base = file.parent().unwrap_or(folder).to_path_buf();
                (external.as_slice(), base)
            }
        };
        // A depot's own ContentRoot is relative to its script and wins over the app's.
        let mut root = match text(items, "ContentRoot") {
            Some(own) => resolve(&base, own),
            None if text(app, "ContentRoot").is_some() => content_root.clone(),
            None => base,
        };
        let label = t!("Depot {}", id);
        let mut exclusions = Vec::new();
        let mut mappings = 0;
        for (key, value) in items {
            match (key.to_lowercase().as_str(), value) {
                ("depotid" | "contentroot", _) => {}
                ("fileexclusion", Value::Text(pattern)) => exclusions.push(pattern.clone()),
                ("filemapping", Value::Block(map)) => {
                    mappings += 1;
                    let local = text(map, "LocalPath").unwrap_or("*").replace('\\', "/");
                    let target = text(map, "DepotPath").unwrap_or(".");
                    let recursive = text(map, "Recursive").unwrap_or("0") == "1";
                    let sub = local.strip_suffix('*').map(|s| s.trim_start_matches("./").trim_end_matches('/'));
                    match sub {
                        Some(sub) if mappings == 1 && recursive && matches!(target, "." | "" | "./") => {
                            if !sub.is_empty() {
                                root = resolve(&root, sub);
                            }
                        }
                        _ => notes.push(t!(
                            "{}: a FileMapping covers only part of the folder. The whole folder will be uploaded instead.",
                            label
                        )),
                    }
                }
                _ => notes.push(t!("{}: \"{}\" is not supported and was skipped.", label, key)),
            }
        }
        if mappings == 0 {
            notes.push(t!("{}: there is no FileMapping. The whole folder will be uploaded.", label));
        }
        let path = root.display().to_string();
        game.depots.push(Depot { name: guess_name(&path), id: id.trim().to_string(), path, exclusions: exclusions.join(", ") });
    }
    if game.depots.is_empty() {
        notes.push(t!("The script has no depots."));
    }
    Ok(Imported { game, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backslashes_comments_and_conditions() {
        let source = "\u{feff}// note\n\"AppBuild\" [$WIN32]\n{\n AppID 480 // id\n \"ContentRoot\" \"..\\content\\\"\n}";
        let parsed = parse(source).unwrap();
        let Some(Value::Block(app)) = find(&parsed, "appbuild") else { panic!() };
        assert_eq!(text(app, "appid"), Some("480"));
        assert_eq!(text(app, "contentroot"), Some("..\\content\\"));
    }

    #[test]
    fn broken_scripts_are_errors() {
        for bad in ["\"a\" {", "\"a\"", "}", "{ }", "\"a", "\"a\" { \"b\" }"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let content = dir.path().join("windows");
        std::fs::create_dir(&content).unwrap();
        let game = Game {
            app_id: "480".into(),
            description: "a \"quoted\"\nnote".into(),
            branch: "beta".into(),
            depots: vec![Depot {
                id: "481".into(),
                path: content.canonicalize().unwrap().display().to_string(),
                exclusions: "*.pdb, , debug/*".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let file = dir.path().join("app_480.vdf");
        std::fs::write(&file, build_script(&game, dir.path(), false)).unwrap();
        let back = import(&file).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert_eq!(back.game.description, "a 'quoted' note");
        assert_eq!(back.game.branch, "beta");
        assert_eq!(back.game.depots[0].name, "Windows");
        assert_eq!(back.game.depots[0].patterns(), ["*.pdb", "debug/*"]);
    }

    #[test]
    fn preview_never_sets_a_branch_live() {
        let game = Game { branch: "beta".into(), ..Default::default() };
        assert!(!build_script(&game, Path::new("/o"), true).contains("SetLive"));
        assert!(build_script(&game, Path::new("/o"), false).contains("SetLive"));
        assert!(!build_script(&Game::default(), Path::new("/o"), false).contains("SetLive"));
    }

    #[test]
    fn split_scripts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("content/linux")).unwrap();
        std::fs::create_dir(dir.path().join("scripts")).unwrap();
        let app = dir.path().join("scripts/app_1000.vdf");
        std::fs::write(
            &app,
            r#""AppBuild" { "AppID" "1000" "ContentRoot" "..\content\" "Local" "x" "Depots" { "1001" "depot_1001.vdf" } }"#,
        )
        .unwrap();
        let depot = dir.path().join("scripts/depot_1001.vdf");
        std::fs::write(&depot, r#""DepotBuild" { "DepotID" "1001" "FileMapping" { "LocalPath" "linux\*" "DepotPath" "." "Recursive" "1" } "FileExclusion" "*.pdb" "InstallScript" "x" }"#).unwrap();
        let got = import(&app).unwrap();
        assert_eq!(got.game.depots[0].name, "Linux");
        assert!(Path::new(&got.game.depots[0].path).ends_with("content/linux"));
        assert_eq!(got.notes.len(), 2, "{:?}", got.notes);
        assert!(import(&depot).is_err());
    }
}
