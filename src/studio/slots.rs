//! Every image Steam asks for, with its real display sizes and Valve's rules.

pub const LOGO_ON_HERO: &str = "logo-on-hero";
pub const RULES_URL: &str = "https://partner.steamgames.com/doc/store/assets/rules";
pub const TEMPLATES_URL: &str =
    "https://www.dropbox.com/scl/fo/cvkwbosmrimklcl9h0qko/AF5IPErKP-mQM_3YO1Dw2lA?rlkey=b3ad0izykq367g4luasrinw9z&dl=0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Store,
    Library,
    Bundle,
}

impl Group {
    pub fn folder(self) -> &'static str {
        match self {
            Group::Store => "store",
            Group::Library => "library",
            Group::Bundle => "bundle",
        }
    }
}

/// An area Steam draws over, or (`keep`) the area important details must stay in.
/// Coordinates are fractions of the image.
#[derive(Debug, Clone, Copy)]
pub struct Zone {
    pub label: &'static str,
    pub rect: [f32; 4],
    pub keep: bool,
}

#[derive(Debug)]
pub struct Slot {
    pub key: &'static str,
    pub name: &'static str,
    pub w: u32,
    pub h: u32,
    pub group: Group,
    /// Where the image shows up, and how big it is there.
    pub shown: &'static [(&'static str, u32, u32)],
    pub rule: &'static str,
    pub zones: &'static [Zone],
    /// Default box for the title: width, height and vertical centre as fractions.
    /// `None` means the image must have no text.
    pub title: Option<[f32; 3]>,
    pub optional: bool,
    /// Preview tab that shows this image best.
    pub preview: &'static str,
    /// Where players meet it, in a few words.
    pub place: &'static str,
}

const FLAG: Zone = Zone { label: "In library / wishlist flag", rect: [0.0, 0.05, 0.4, 0.13], keep: false };
const DISCOUNT: Zone = Zone { label: "Price and discount", rect: [0.0, 0.88, 1.0, 0.12], keep: false };

const RULE_CAPSULE: &str =
    "Only game art, the game's name and its official subtitle. No review scores, awards, discounts or calls to action.";
const RULE_HEADER: &str = "Only game art, the game's name and its official subtitle. No review scores, awards, discounts or calls to action. The logo must read easily against the art.";
const RULE_SMALL: &str = "The logo must be readable even at 120x45 and should nearly fill the image. It may use different art from the other capsules.";
const RULE_BACKGROUND: &str =
    "Keep it calm so it does not compete with the page. Optional: without it Steam uses your last screenshot.";
const RULE_LIBRARY: &str =
    "Must include the logo, a subtitle is fine, no other text. Keep it consistent with your main marketing art.";
const RULE_LIBRARY_HEADER: &str =
    "The logo must be readable, with no text besides the title. Optional: without it Steam uses the header capsule.";
const RULE_HERO: &str = "Art only: no text and no logo. Keep faces and key details inside the central 860x380 area.";
const RULE_LOGO: &str = "Only the title or symbol on a transparent background. Empty transparent edges are trimmed on export.";
const RULE_BUNDLE: &str = "Focus on branding. The logo must read easily.";

const HEADER_SHOWN: &[(&str, u32, u32)] = &[("Full size", 460, 215), ("Tag page, wishlist", 292, 136)];
const SMALL_SHOWN: &[(&str, u32, u32)] = &[("Full size", 231, 87), ("Lists", 184, 69), ("Search", 120, 45)];
const MAIN_SHOWN: &[(&str, u32, u32)] = &[("Home page", 616, 353), ("Half size", 308, 176)];
const VERTICAL_SHOWN: &[(&str, u32, u32)] = &[("Full size", 374, 448), ("Sale pages", 214, 256)];
const BACKGROUND_SHOWN: &[(&str, u32, u32)] = &[("Behind the store page", 719, 405)];
const BACKGROUND_ZONES: &[Zone] = &[Zone { label: "Covered by the page", rect: [0.17, 0.12, 0.66, 0.88], keep: false }];

const fn place(key: &str) -> &'static str {
    match key.as_bytes() {
        b"header" | b"b-header" => "Top of the store page",
        b"small" | b"b-small" => "Search and lists",
        b"main" | b"b-main" => "Home page showcase",
        b"vertical" | b"b-vertical" => "Seasonal sales",
        b"background" | b"b-background" => "Behind the store page",
        b"library" => "Library grid",
        b"libraryHeader" => "Recently played games",
        b"hero" => "Top of the library page",
        b"logo" => "Over the library hero",
        _ => "Top of the bundle page",
    }
}

macro_rules! slot {
    ($key:literal, $name:literal, $w:literal x $h:literal, $group:ident, $shown:expr, $rule:expr, $zones:expr, $title:expr, $optional:literal, $preview:literal) => {
        Slot {
            key: $key,
            name: $name,
            w: $w,
            h: $h,
            group: Group::$group,
            shown: $shown,
            rule: $rule,
            zones: $zones,
            title: $title,
            optional: $optional,
            preview: $preview,
            place: place($key),
        }
    };
}

pub static SLOTS: [Slot; 15] = [
    slot!("header", "Header capsule", 920 x 430, Store, HEADER_SHOWN, RULE_HEADER, &[FLAG], Some([0.74, 0.62, 0.5]), false, "browse"),
    slot!("small", "Small capsule", 462 x 174, Store, SMALL_SHOWN, RULE_SMALL, &[FLAG], Some([0.92, 0.84, 0.5]), false, "search"),
    slot!("main", "Main capsule", 1232 x 706, Store, MAIN_SHOWN, RULE_CAPSULE, &[FLAG], Some([0.6, 0.46, 0.5]), false, "featured"),
    slot!("vertical", "Vertical capsule", 748 x 896, Store, VERTICAL_SHOWN, RULE_CAPSULE, &[FLAG, DISCOUNT], Some([0.82, 0.34, 0.26]), false, "featured"),
    slot!("background", "Page background", 1438 x 810, Store, BACKGROUND_SHOWN, RULE_BACKGROUND, BACKGROUND_ZONES, None, true, "sizes"),
    slot!("library", "Library capsule", 600 x 900, Library, &[("Full size", 300, 450), ("Grid", 150, 225), ("Small", 100, 150)], RULE_LIBRARY,
        &[Zone { label: "News band", rect: [0.0, 0.0, 1.0, 0.09], keep: false }, Zone { label: "Install / play button", rect: [0.0, 0.86, 1.0, 0.14], keep: false }],
        Some([0.86, 0.3, 0.24]), false, "library"),
    slot!("libraryHeader", "Library header", 920 x 430, Library, &[("Recent games", 292, 136)], RULE_LIBRARY_HEADER,
        &[Zone { label: "Play time strip", rect: [0.0, 0.82, 1.0, 0.18], keep: false }], Some([0.74, 0.62, 0.5]), true, "library"),
    slot!("hero", "Library hero", 3840 x 1240, Library, &[("Library page", 960, 310)], RULE_HERO,
        &[Zone { label: "Keep key details inside", rect: [0.388, 0.3468, 0.224, 0.3064], keep: true }], None, false, "library"),
    slot!("logo", "Library logo", 1280 x 720, Library, &[("Library page", 320, 180)], RULE_LOGO, &[], Some([0.98, 0.96, 0.5]), false, "library"),
    slot!("b-bundle", "Bundle header", 707 x 232, Bundle, &[("Bundle page", 707, 232)], RULE_BUNDLE, &[], Some([0.62, 0.66, 0.5]), false, "sizes"),
    slot!("b-header", "Header capsule", 920 x 430, Bundle, HEADER_SHOWN, RULE_HEADER, &[FLAG], Some([0.74, 0.62, 0.5]), false, "browse"),
    slot!("b-main", "Main capsule", 1232 x 706, Bundle, MAIN_SHOWN, RULE_CAPSULE, &[FLAG], Some([0.6, 0.46, 0.5]), false, "featured"),
    slot!("b-vertical", "Vertical capsule", 748 x 896, Bundle, VERTICAL_SHOWN, RULE_CAPSULE, &[FLAG, DISCOUNT], Some([0.82, 0.34, 0.5]), false, "featured"),
    slot!("b-small", "Small capsule", 462 x 174, Bundle, SMALL_SHOWN, RULE_SMALL, &[FLAG], Some([0.92, 0.84, 0.5]), false, "search"),
    slot!("b-background", "Page background", 1438 x 810, Bundle, BACKGROUND_SHOWN, RULE_BACKGROUND, BACKGROUND_ZONES, None, true, "sizes"),
];

pub fn find(key: &str) -> Option<&'static Slot> {
    SLOTS.iter().find(|s| s.key == key)
}

/// Slots of the current output mode, in display order.
pub fn active(bundle: bool) -> impl Iterator<Item = &'static Slot> {
    SLOTS.iter().filter(move |s| (s.group == Group::Bundle) == bundle)
}

/// Which slot a finished file belongs to. Older half-size files count too.
pub fn matching(bundle: bool, w: u32, h: u32) -> Option<&'static Slot> {
    let exact = active(bundle).find(|s| s.w == w && s.h == h);
    let shown = || active(bundle).find(|s| s.shown.first().is_some_and(|(_, sw, sh)| *sw == w && *sh == h));
    let ratio = || {
        let same = |s: &&Slot| (w as f32 / h as f32 / (s.w as f32 / s.h as f32) - 1.0).abs() < 0.004;
        active(bundle).find(same)
    };
    exact.or_else(shown).or_else(ratio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_by_size() {
        assert_eq!(matching(false, 920, 430).unwrap().key, "header");
        assert_eq!(matching(false, 231, 87).unwrap().key, "small");
        assert_eq!(matching(false, 1920, 620).unwrap().key, "hero");
        assert_eq!(matching(true, 707, 232).unwrap().key, "b-bundle");
        assert_eq!(matching(true, 1232, 706).unwrap().key, "b-main");
        assert!(matching(false, 1000, 1000).is_none());
    }

    #[test]
    fn mode_counts() {
        assert_eq!(active(false).count(), 9);
        assert_eq!(active(true).count(), 6);
    }
}
