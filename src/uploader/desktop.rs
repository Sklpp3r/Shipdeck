//! Linux application menu entry. Does nothing on other systems.

use anyhow::Result;
use std::path::{Path, PathBuf};

use crate::app;

const ICON: &str = include_str!("../../ui/icons/logo.svg");

fn entry(base: &Path) -> PathBuf {
    base.join(format!("applications/{}.desktop", app::ID))
}

fn icon(base: &Path) -> PathBuf {
    base.join(format!("icons/hicolor/scalable/apps/{}.svg", app::ID))
}

fn base() -> Option<PathBuf> {
    if cfg!(target_os = "linux") { dirs::data_dir() } else { None }
}

/// The real file, not the temporary mount an AppImage runs from.
fn program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

fn quote(path: &Path) -> String {
    let mut out = String::from("\"");
    for c in path.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            // Escaped once for the quoting and once for the desktop file itself.
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn contents(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=Steam artwork studio and build uploader\nExec={}\nIcon={id}\nTerminal=false\nCategories=Development;Graphics;\nStartupWMClass={id}\n",
        app::NAME,
        quote(program),
        id = app::ID
    )
}

fn add_at(base: &Path, program: &Path) -> Result<()> {
    app::write_atomic(&icon(base), ICON.as_bytes())?;
    app::write_atomic(&entry(base), contents(program).as_bytes())?;
    Ok(())
}

fn remove_at(base: &Path) {
    let _ = std::fs::remove_file(entry(base));
    let _ = std::fs::remove_file(icon(base));
}

/// Follow the program if it was moved or renamed since the entry was added.
fn refresh_at(base: &Path, program: &Path) {
    if std::fs::read_to_string(entry(base)).is_ok_and(|text| text != contents(program)) {
        let _ = add_at(base, program);
    }
}

pub fn supported() -> bool {
    base().is_some()
}

pub fn installed() -> bool {
    base().is_some_and(|base| entry(&base).is_file())
}

pub fn add() -> Result<()> {
    if let (Some(base), Some(program)) = (base(), program()) {
        add_at(&base, &program)?;
    }
    Ok(())
}

pub fn remove() {
    if let Some(base) = base() {
        remove_at(&base);
    }
}

pub fn refresh() {
    if let (Some(base), Some(program)) = (base(), program()) {
        refresh_at(&base, &program);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_follows_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        refresh_at(dir.path(), Path::new("/a"));
        assert!(!entry(dir.path()).exists(), "refresh never adds");
        add_at(dir.path(), Path::new("/my games/100%/app")).unwrap();
        let text = std::fs::read_to_string(entry(dir.path())).unwrap();
        assert!(text.contains("Exec=\"/my games/100%%/app\"\n"), "{text}");
        refresh_at(dir.path(), Path::new("/new/app"));
        assert!(std::fs::read_to_string(entry(dir.path())).unwrap().contains("Exec=\"/new/app\""));
        remove_at(dir.path());
        assert!(!entry(dir.path()).exists() && !icon(dir.path()).exists());
    }
}
