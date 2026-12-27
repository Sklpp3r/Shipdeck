//! Full-size PNG files, one by one or as a ZIP.

use anyhow::{Context, Result};
use std::io::Write;
use std::path::Path;

use super::project::{Project, State, Target};
use super::scene::Scene;
use super::store::Store;

/// Letters, digits and a few safe signs; everything else becomes a dash.
pub fn file_stem(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_alphanumeric() || matches!(c, '_' | '.' | ' ') {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches(['-', '.', ' ']).to_string();
    if out.is_empty() { "game".into() } else { out }
}

pub fn file_name(project: &Project, target: &Target) -> String {
    let name = match target.slot {
        Some(slot) => slot.name.to_lowercase().replace(' ', "_"),
        None => {
            let custom = project.custom.iter().find(|c| c.id == target.key).map(|c| c.name.trim()).unwrap_or_default();
            if custom.is_empty() { "custom".into() } else { file_stem(custom) }
        }
    };
    format!("{name}_{}x{}.png", target.w, target.h)
}

pub fn exportable(project: &Project, key: &str) -> bool {
    match project.state(key) {
        State::File | State::Layers => true,
        State::Reference => project.include_refs,
        State::Empty => false,
    }
}

pub fn png(project: &Project, store: &Store, target: &Target) -> Result<Vec<u8>> {
    let image = Scene::of(project, store, target).full();
    let logo = target.slot.is_some_and(|s| s.key == "logo");
    match image.trimmed().filter(|_| logo) {
        Some(trimmed) => trimmed.encode_png(),
        None => image.encode_png(),
    }
}

/// Returns how many images went in.
pub fn zip(project: &Project, store: &Store, to: &Path, mut progress: impl FnMut(usize, usize)) -> Result<usize> {
    let targets: Vec<Target> = project.targets().into_iter().filter(|t| exportable(project, &t.key)).collect();
    let mut out = Vec::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut used = std::collections::HashSet::new();
    for (done, target) in targets.iter().enumerate() {
        progress(done, targets.len());
        let folder = target.slot.map_or("custom", |s| s.group.folder());
        let mut name = format!("{folder}/{}", file_name(project, target));
        let mut copy = 2;
        while !used.insert(name.clone()) {
            name = format!("{folder}/{copy}_{}", file_name(project, target));
            copy += 1;
        }
        let bytes = png(project, store, target)?;
        zip.start_file(name, options)?;
        zip.write_all(&bytes)?;
    }
    zip.finish()?;
    crate::app::write_atomic(to, &out).with_context(|| format!("cannot write {}", to.display()))?;
    Ok(targets.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::project::{Custom, Kind, Layer, Node};
    use crate::studio::render::{Bitmap, Quality};
    use crate::studio::store::new_id;

    fn solid(w: u32, h: u32) -> Vec<u8> {
        let mut b = Bitmap::new(w, h);
        b.px.fill(255);
        b.encode_png().unwrap()
    }

    #[test]
    fn every_image_has_its_exact_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("p"));
        let mut p = Project { id: new_id(), quality: Quality::Low, ..Default::default() };
        for (id, kind, w, h) in [(1, Kind::Title, 300, 90), (2, Kind::Art, 800, 600)] {
            let (asset, _) = store.add_asset(&p.id, &solid(w, h)).unwrap();
            p.nodes.push(Node::Layer(Layer { id, name: String::new(), asset, w, h, kind, ..Default::default() }));
        }
        p.custom.push(Custom { id: "custom-1".into(), name: "Kapak: 1/2".into(), w: 320, h: 50 });
        let live = p.layers().next().unwrap().asset.clone();
        p.refs.insert("small".into(), live);
        let file = dir.path().join("all.zip");
        assert_eq!(zip(&p, &store, &file, |_, _| {}).unwrap(), 9, "the live small capsule is left out");
        let mut archive = ::zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
        let mut logo_seen = false;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let name = entry.name().to_string();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
            let b = Bitmap::decode(&bytes).unwrap();
            if name.contains("library_logo") {
                logo_seen = true;
                assert!(b.w > b.h * 3 && b.is_opaque(), "trimmed: {}x{}", b.w, b.h);
            } else {
                assert!(name.ends_with(&format!("_{}x{}.png", b.w, b.h)), "{name}");
                assert!(b.is_opaque(), "{name}");
            }
        }
        assert!(logo_seen);
        assert!(archive.by_name("custom/Kapak- 1-2_320x50.png").is_ok());
        p.include_refs = true;
        assert_eq!(zip(&p, &store, &file, |_, _| {}).unwrap(), 10);
    }

    #[test]
    fn stems() {
        assert_eq!(file_stem("  Dungeon: Dungeon & More?  "), "Dungeon- Dungeon - More");
        assert_eq!(file_stem("///"), "game");
        assert_eq!(file_stem("Çöl"), "Çöl");
    }
}
