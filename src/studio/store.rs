//! Projects on disk: one folder each, images stored once by content, plus .capsule backups.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use super::project::Project;
use super::render::Bitmap;
use crate::{app, t};

const MAX_ASSET: u64 = 256 << 20;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn new_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    hex(&Sha256::digest(format!("{nanos}-{count}-{}", std::process::id())))[..12].to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn safe_name(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    !name.is_empty() && name.len() < 100 && !name.starts_with('.') && !name.contains("..") && name.chars().all(ok)
}

fn extension(bytes: &[u8]) -> Result<&'static str> {
    Ok(match image::guess_format(bytes).context("not a supported image")? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::WebP => "webp",
        image::ImageFormat::Bmp => "bmp",
        _ => bail!("not a supported image"),
    })
}

type Cache = Arc<Mutex<HashMap<String, Arc<Bitmap>>>>;

/// Handle to the projects folder. Clones share the decoded-image cache.
#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    cache: Cache,
}

pub struct Entry {
    pub id: String,
    pub name: String,
    pub modified: u64,
    pub thumb: PathBuf,
    pub bundle: bool,
}

impl Store {
    pub fn open(root: PathBuf) -> Self {
        Store { root, cache: Cache::default() }
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    fn asset_path(&self, id: &str, asset: &str) -> PathBuf {
        self.dir(id).join("assets").join(asset)
    }

    pub fn thumb_path(&self, id: &str) -> PathBuf {
        self.dir(id).join("thumb.png")
    }

    pub fn add_asset(&self, id: &str, bytes: &[u8]) -> Result<(String, Arc<Bitmap>)> {
        let bitmap = Arc::new(Bitmap::decode(bytes)?);
        let name = format!("{}.{}", &hex(&Sha256::digest(bytes))[..32], extension(bytes)?);
        let path = self.asset_path(id, &name);
        if !path.is_file() {
            app::write_atomic(&path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
        }
        self.cache.lock().unwrap().insert(name.clone(), bitmap.clone());
        Ok((name, bitmap))
    }

    pub fn bitmap(&self, id: &str, asset: &str) -> Option<Arc<Bitmap>> {
        if let Some(found) = self.cache.lock().unwrap().get(asset) {
            return Some(found.clone());
        }
        let bytes = std::fs::read(self.asset_path(id, asset)).ok()?;
        let bitmap = Arc::new(Bitmap::decode(&bytes).ok()?);
        self.cache.lock().unwrap().insert(asset.to_string(), bitmap.clone());
        Some(bitmap)
    }

    pub fn forget_images(&self) {
        self.cache.lock().unwrap().clear();
    }

    pub fn save(&self, project: &Project) -> Result<()> {
        let path = self.dir(&project.id).join("project.json");
        app::write_atomic(&path, &serde_json::to_vec(project)?).with_context(|| format!("cannot write {}", path.display()))
    }

    pub fn load(&self, id: &str) -> Result<Project> {
        let bytes = std::fs::read(self.dir(id).join("project.json")).context(t!("The project could not be read."))?;
        let mut project: Project = serde_json::from_slice(&bytes).context(t!("The project could not be read."))?;
        project.id = id.to_string();
        project.repair();
        Ok(project)
    }

    /// Newest first.
    pub fn list(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|dir| self.load(&dir.file_name().to_string_lossy()).ok())
            .map(|p| Entry {
                thumb: self.thumb_path(&p.id),
                name: p.name.clone(),
                modified: p.modified,
                bundle: p.is_bundle(),
                id: p.id,
            })
            .collect();
        entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
        entries
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        if !safe_name(id) || !self.dir(id).join("project.json").is_file() {
            bail!("not a project");
        }
        std::fs::remove_dir_all(self.dir(id)).context("cannot delete the project")
    }

    pub fn duplicate(&self, id: &str) -> Result<String> {
        let mut project = self.load(id)?;
        project.id = new_id();
        project.name = t!("{} (copy)", project.name);
        project.modified = now();
        for asset in project.assets() {
            let to = self.asset_path(&project.id, &asset);
            std::fs::create_dir_all(to.parent().unwrap_or(&self.root))?;
            std::fs::copy(self.asset_path(id, &asset), to)?;
        }
        let _ = std::fs::copy(self.thumb_path(id), self.thumb_path(&project.id));
        self.save(&project)?;
        Ok(project.id)
    }

    /// Drop images nothing refers to any more. Only safe when undo history is gone.
    pub fn sweep(&self, project: &Project) {
        let used = project.assets();
        for file in std::fs::read_dir(self.dir(&project.id).join("assets")).into_iter().flatten().flatten() {
            if !used.contains(file.file_name().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }

    pub fn backup(&self, project: &Project, to: &Path) -> Result<()> {
        let mut out = Vec::new();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
        let plain = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("project.json", plain.compression_method(zip::CompressionMethod::Deflated))?;
        zip.write_all(&serde_json::to_vec_pretty(project)?)?;
        for asset in project.assets() {
            // Pictures are compressed already.
            zip.start_file(format!("assets/{asset}"), plain)?;
            zip.write_all(&std::fs::read(self.asset_path(&project.id, &asset)).context("a project image is missing")?)?;
        }
        if let Ok(thumb) = std::fs::read(self.thumb_path(&project.id)) {
            zip.start_file("thumb.png", plain)?;
            zip.write_all(&thumb)?;
        }
        zip.finish()?;
        app::write_atomic(to, &out).with_context(|| format!("cannot write {}", to.display()))
    }

    /// Open a backup as a new project. Returns its id.
    pub fn restore(&self, from: &Path) -> Result<String> {
        let file = std::fs::File::open(from).with_context(|| format!("cannot open {}", from.display()))?;
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).context(t!("This is not a project file."))?;
        let mut read = |name: &str, limit: u64| -> Result<Vec<u8>> {
            let mut bytes = Vec::new();
            zip.by_name(name)?.take(limit + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > limit {
                bail!("{name} is too large");
            }
            Ok(bytes)
        };
        let mut project: Project = read("project.json", 32 << 20)
            .and_then(|bytes| Ok(serde_json::from_slice(&bytes)?))
            .context(t!("This is not a project file."))?;
        project.id = new_id();
        project.modified = now();
        project.repair();
        let result = (|| {
            for asset in project.assets() {
                if !safe_name(&asset) {
                    bail!(t!("This is not a project file."));
                }
                let bytes = read(&format!("assets/{asset}"), MAX_ASSET).context("a project image is missing")?;
                app::write_atomic(&self.asset_path(&project.id, &asset), &bytes)?;
            }
            if let Ok(thumb) = read("thumb.png", 16 << 20) {
                app::write_atomic(&self.thumb_path(&project.id), &thumb)?;
            }
            self.save(&project)
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_dir_all(self.dir(&project.id));
            return Err(e);
        }
        Ok(project.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::project::{Kind, Layer, Node};

    fn sample(store: &Store) -> Project {
        let mut p = Project { id: new_id(), name: "Örnek".into(), modified: 5, ..Default::default() };
        let (asset, _) = store.add_asset(&p.id, &Bitmap::new(8, 4).encode_png().unwrap()).unwrap();
        p.nodes.push(Node::Layer(Layer { id: 7, name: "art".into(), asset, w: 8, h: 4, kind: Kind::Art, ..Default::default() }));
        store.save(&p).unwrap();
        p
    }

    #[test]
    fn backup_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("projects"));
        let p = sample(&store);
        let file = dir.path().join("b.capsule");
        store.backup(&p, &file).unwrap();
        let id = store.restore(&file).unwrap();
        assert_ne!(id, p.id);
        let back = store.load(&id).unwrap();
        assert_eq!((back.name.as_str(), &back.nodes), ("Örnek", &p.nodes));
        store.forget_images();
        assert_eq!(store.bitmap(&id, &p.layers().next().unwrap().asset).unwrap().w, 8);
        assert_eq!(store.list().len(), 2);
        store.delete(&id).unwrap();
        assert_eq!(store.list().len(), 1);
        std::fs::write(&file, "junk").unwrap();
        assert!(store.restore(&file).is_err());
    }

    #[test]
    fn a_backup_cannot_write_outside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("projects"));
        let mut p = sample(&store);
        p.ready.insert("header".into(), "../../evil.png".into());
        let mut out = Vec::new();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
        zip.start_file("project.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&serde_json::to_vec(&p).unwrap()).unwrap();
        zip.finish().unwrap();
        let file = dir.path().join("evil.capsule");
        std::fs::write(&file, out).unwrap();
        assert!(store.restore(&file).is_err());
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn copies_and_sweeps() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf());
        let p = sample(&store);
        let copy = store.load(&store.duplicate(&p.id).unwrap()).unwrap();
        store.add_asset(&copy.id, &Bitmap::new(3, 3).encode_png().unwrap()).unwrap();
        let count = || std::fs::read_dir(dir.path().join(&copy.id).join("assets")).unwrap().count();
        assert_eq!(count(), 2);
        store.sweep(&copy);
        assert_eq!(count(), 1);
    }
}
