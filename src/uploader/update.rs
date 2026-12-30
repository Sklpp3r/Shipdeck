//! Checks GitHub Releases and replaces the running app after a SHA-256 check.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::{app, net, t};

const ASSET: &str = if cfg!(windows) {
    "Shipdeck-windows-x86_64.zip"
} else if cfg!(target_os = "macos") {
    "Shipdeck-macos-universal.zip"
} else {
    "Shipdeck-linux-x86_64.AppImage"
};

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    asset: Option<(String, Option<String>)>,
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.').map(|p| p.parse().ok());
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate), version(current)), (Some(a), Some(b)) if a > b)
}

fn url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var(app::ENV_UPDATE_URL) {
        return url;
    }
    format!("https://api.github.com/repos/{}/releases/latest", app::REPO)
}

fn read_release(body: &[u8]) -> Result<Release> {
    let json: serde_json::Value = serde_json::from_slice(body)?;
    let tag = json["tag_name"].as_str().context("the release has no version")?;
    let asset = json["assets"].as_array().into_iter().flatten().find(|a| a["name"] == ASSET).and_then(|a| {
        let digest = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(String::from);
        Some((a["browser_download_url"].as_str()?.to_string(), digest))
    });
    Ok(Release {
        version: tag.trim_start_matches('v').to_string(),
        page: json["html_url"].as_str().unwrap_or_default().to_string(),
        asset,
    })
}

/// The newer release, if there is one.
pub fn check() -> Result<Option<Release>> {
    let body = net::get(&url(), 20, 4 << 20).map_err(|e| match e.root_cause().downcast_ref() {
        Some(ureq::Error::StatusCode(404)) => anyhow::anyhow!(t!("No version has been published yet.")),
        _ => e,
    })?;
    let release = read_release(&body)?;
    // A fresh release has no files until they are built; it counts once ours is there.
    Ok((release.asset.is_some() && is_newer(&release.version, app::VERSION)).then_some(release))
}

fn verify(bytes: &[u8], expected: Option<&str>) -> Result<()> {
    let expected = expected.context(t!("The release has no checksum, so it cannot be trusted."))?;
    let actual: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected) {
        bail!(t!("The downloaded file does not match its checksum."));
    }
    Ok(())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn replace(target: &Path, bytes: &[u8]) -> Result<()> {
    let (new, old) = (sibling(target, ".new"), sibling(target, ".old"));
    std::fs::write(&new, bytes).with_context(|| format!("cannot write {}", new.display()))?;
    #[cfg(unix)]
    std::fs::set_permissions(&new, std::fs::metadata(target)?.permissions())?;
    if cfg!(windows) {
        // A running .exe cannot be overwritten, but it can be renamed.
        let _ = std::fs::remove_file(&old);
        std::fs::rename(target, &old)?;
        if let Err(e) = std::fs::rename(&new, target) {
            let _ = std::fs::rename(&old, target);
            return Err(e.into());
        }
    } else {
        std::fs::rename(&new, target)?;
    }
    Ok(())
}

/// Also true for copies the browser renamed, such as "Shipdeck (1).exe".
fn is_app(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with(app::ID) && !name.starts_with(&format!("{}-cli", app::ID)) && name.ends_with(".exe")
}

/// The file an update may overwrite. Builds made from source are left alone.
pub fn replaceable() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file());
    }
    if cfg!(windows) {
        let exe = std::env::current_exe().ok()?;
        return is_app(&exe.file_name()?.to_string_lossy()).then_some(exe);
    }
    None
}

pub fn clean_up() {
    if let Some(target) = replaceable() {
        let _ = std::fs::remove_file(sibling(&target, ".old"));
    }
}

pub fn install(release: &Release) -> Result<PathBuf> {
    let target = replaceable().context("this copy cannot replace itself")?;
    let (url, digest) = release.asset.as_ref().context(t!("The release has no file for this system."))?;
    let bytes = net::get(url, 600, 300 << 20)?;
    verify(&bytes, digest.as_deref())?;
    let program = if ASSET.ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        let mut file = archive.by_name(&format!("{}.exe", app::PACKAGE))?;
        let mut program = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut program)?;
        program
    } else {
        bytes
    };
    replace(&target, &program)?;
    Ok(target)
}

pub fn restart(target: &Path) -> Result<()> {
    std::process::Command::new(target).env_remove("APPIMAGE").env_remove("APPDIR").env_remove("ARGV0").spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        for not_newer in ["0.1.0", "0.0.9", "0.2.0-beta", "0.2", "1.2.3.4", "x"] {
            assert!(!is_newer(not_newer, "0.1.0"), "{not_newer}");
        }
    }

    #[test]
    fn knows_its_own_program() {
        assert!(is_app("Shipdeck.exe") && is_app("shipdeck.exe") && is_app("Shipdeck (1).exe"));
        assert!(!is_app("shipdeck-cli.exe") && !is_app("other.exe"));
    }

    #[test]
    fn checksum_is_required() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(b"abc", Some(abc)).is_ok());
        assert!(verify(b"abd", Some(abc)).is_err());
        assert!(verify(b"abc", None).is_err());
    }

    #[test]
    fn replaces_and_keeps_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app");
        std::fs::write(&target, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            replace(&target, b"new").unwrap();
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        }
        #[cfg(windows)]
        replace(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!dir.path().join("app.new").exists());
    }

    #[test]
    fn reads_the_matching_asset() {
        let body = format!(
            r#"{{"tag_name":"v1.2.3","html_url":"p","assets":[{{"name":"{ASSET}","browser_download_url":"u","digest":"sha256:ab"}}]}}"#
        );
        let release = read_release(body.as_bytes()).unwrap();
        assert_eq!(release.version, "1.2.3");
        assert_eq!(release.asset, Some(("u".into(), Some("ab".into()))));
    }
}
