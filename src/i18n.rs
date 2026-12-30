//! Strings are written in English in the source; the Turkish text comes from the
//! same .po file that Slint bundles for the interface.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static PO: &str = include_str!("../lang/tr/LC_MESSAGES/shipdeck.po");
static TURKISH: AtomicBool = AtomicBool::new(false);

fn unquote(text: &str) -> String {
    let inner = text.trim().trim_start_matches('"');
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            (c, _) => out.push(c),
        }
    }
    out
}

fn table() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut map = HashMap::new();
        let mut id = String::new();
        for line in PO.lines() {
            if let Some(rest) = line.strip_prefix("msgid ") {
                id = unquote(rest);
            } else if let Some(rest) = line.strip_prefix("msgstr ") {
                map.insert(std::mem::take(&mut id), unquote(rest));
            }
        }
        map
    })
}

pub fn set_turkish(on: bool) {
    TURKISH.store(on, Ordering::Relaxed);
}

pub fn is_turkish() -> bool {
    TURKISH.load(Ordering::Relaxed)
}

pub fn system_is_turkish() -> bool {
    sys_locale::get_locale().is_some_and(|l| l.to_lowercase().starts_with("tr"))
}

pub fn tr(text: &str) -> String {
    if is_turkish()
        && let Some(found) = table().get(text).filter(|t| !t.is_empty())
    {
        return found.clone();
    }
    text.to_string()
}

/// Translate, then fill each `{}` in order.
pub fn fill(text: &str, args: &[&dyn std::fmt::Display]) -> String {
    let text = tr(text);
    let mut out = String::new();
    let mut parts = text.split("{}");
    out.push_str(parts.next().unwrap_or(""));
    for (i, part) in parts.enumerate() {
        if let Some(arg) = args.get(i) {
            out.push_str(&arg.to_string());
        }
        out.push_str(part);
    }
    out
}

#[macro_export]
macro_rules! t {
    ($text:literal) => { $crate::i18n::tr($text) };
    ($text:literal, $($arg:expr),+ $(,)?) => { $crate::i18n::fill($text, &[$(&$arg),+]) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_order() {
        assert_eq!(fill("{} of {}", &[&1, &"x"]), "1 of x");
        assert_eq!(unquote(r#""a \"b\"\n""#), "a \"b\"\n");
    }

    #[test]
    fn every_translation_keeps_its_gaps() {
        assert!(table().len() > 300);
        for (id, text) in table() {
            assert!(id.is_empty() || (!text.is_empty() && id.matches("{}").count() == text.matches("{}").count()), "{id}");
        }
    }

    #[test]
    fn slot_texts_are_translated() {
        for slot in &crate::studio::slots::SLOTS {
            let labels = slot.zones.iter().map(|z| z.label).chain(slot.shown.iter().map(|s| s.0));
            for text in labels.chain([slot.name, slot.rule, slot.place]) {
                assert!(table().contains_key(text), "{text}");
            }
        }
        assert_eq!(table()["Header capsule"], "Header kapsülü");
    }

    /// Every string in the source must exist in the Turkish file.
    #[test]
    fn nothing_is_left_untranslated() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("src")];
        files.extend(std::fs::read_dir(root.join("ui")).unwrap().flatten().map(|f| f.path()));
        let mut missing = Vec::new();
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().flatten().map(|f| f.path()));
                continue;
            }
            let mark = match path.extension().and_then(|e| e.to_str()) {
                Some("rs") => concat!("t", "!(\""),
                Some("slint") => "@tr(\"",
                _ => continue,
            };
            let text = std::fs::read_to_string(&path).unwrap();
            for (at, _) in text.match_indices(mark) {
                if text[..at].ends_with(|c: char| c.is_alphanumeric()) {
                    continue; // format!(, assert!(...
                }
                let part = &text[at + mark.len()..];
                let end = part.char_indices().find(|(i, c)| *c == '"' && !part[..*i].ends_with('\\')).unwrap().0;
                let id = unquote(&format!("\"{}\"", &part[..end]));
                if !table().contains_key(&id) {
                    missing.push(id);
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }
}
