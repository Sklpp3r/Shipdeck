//! Which games, texts and picture sizes each preview page shows.

use super::project::Project;
use super::steam::Game;
use crate::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pool {
    Similar,
    MoreLike,
    Search,
    Tag,
    Random,
}

impl Pool {
    pub fn from_index(i: i32) -> Pool {
        [Pool::Similar, Pool::MoreLike, Pool::Search, Pool::Tag, Pool::Random].get(i as usize).copied().unwrap_or(Pool::Random)
    }
}

/// One list of capsules on a page.
#[derive(Debug, Clone, Copy)]
pub struct List {
    pub slot: &'static str,
    pub w: u32,
    pub h: u32,
    /// Other games shown next to the user's own.
    pub count: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Page {
    pub rows: Option<List>,
    pub suggestions: Option<List>,
    pub specials: Option<List>,
    pub recent: Option<List>,
}

const fn list(slot: &'static str, w: u32, h: u32, count: usize) -> Option<List> {
    Some(List { slot, w, h, count })
}

pub fn page(tab: &str) -> Page {
    let none = Page::default();
    match tab {
        "search" => Page { rows: list("small", 120, 45, 48), suggestions: list("small", 120, 45, 4), ..none },
        "browse" => Page { rows: list("header", 292, 136, 24), ..none },
        "featured" => Page { rows: list("main", 308, 176, 5), specials: list("vertical", 214, 256, 7), ..none },
        "morelike" => Page { rows: list("small", 184, 69, 19), ..none },
        "wishlist" => Page { rows: list("header", 292, 136, 19), ..none },
        "library" => Page {
            rows: list("icon", 16, 16, 34),
            recent: list("libraryHeader", 292, 136, 2),
            specials: list("library", 150, 225, 10),
            ..none
        },
        _ => none,
    }
}

pub fn picture<'a>(game: &'a Game, slot: &str) -> &'a str {
    let url = match slot {
        "small" => &game.small,
        "main" => &game.main,
        "vertical" => &game.vertical,
        "library" => &game.library,
        "icon" => &game.icon,
        _ => &game.header,
    };
    if url.is_empty() { &game.header } else { url }
}

/// The project's own image for a slot, in either output mode.
pub fn own_key(project: &Project, slot: &str) -> String {
    if project.is_bundle() {
        match slot {
            "library" => "b-vertical".into(),
            "icon" | "libraryHeader" => "b-header".into(),
            slot => format!("b-{slot}"),
        }
    } else if slot == "icon" {
        "library".into()
    } else {
        slot.into()
    }
}

/// "$14.99" and 20 percent give ("$11.99", "$14.99"), whatever the currency looks like.
pub fn discounted(price: &str, percent: u32) -> (String, String) {
    let price = price.trim();
    let start = price.find(|c: char| c.is_ascii_digit());
    let end = price.rfind(|c: char| c.is_ascii_digit()).map(|i| i + 1);
    let (Some(start), Some(end)) = (start, end) else { return (price.to_string(), String::new()) };
    if percent == 0 {
        return (price.to_string(), String::new());
    }
    let number = &price[start..end];
    let mark = number.rfind([',', '.']).filter(|i| number.len() - i == 3);
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    let cents = digits.parse::<u64>().unwrap_or(0) * if mark.is_some() { 1 } else { 100 };
    let cut = (cents * (100 - percent.min(99)) as u64 + 50) / 100;
    let shown = match mark {
        Some(i) => format!("{}{}{:02}", cut / 100, &number[i..i + 1], cut % 100),
        None => format!("{}", (cut + 50) / 100),
    };
    (format!("{}{shown}{}", &price[..start], &price[end..]), price.to_string())
}

fn month(index: u32) -> String {
    match index {
        1 => t!("Jan"),
        2 => t!("Feb"),
        3 => t!("Mar"),
        4 => t!("Apr"),
        5 => t!("May"),
        6 => t!("Jun"),
        7 => t!("Jul"),
        8 => t!("Aug"),
        9 => t!("Sep"),
        10 => t!("Oct"),
        11 => t!("Nov"),
        _ => t!("Dec"),
    }
}

/// Day, month and year of a Unix time.
fn civil(seconds: i64) -> (i64, u32, u32) {
    let days = seconds.div_euclid(86400) + 719468;
    let era = days.div_euclid(146097);
    let day = days.rem_euclid(146097);
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (year + era * 400 + i64::from(month <= 2), month as u32, (of_year - (153 * m + 2) / 5 + 1) as u32)
}

pub fn date(seconds: i64) -> String {
    let (y, m, d) = civil(seconds);
    format!("{d} {} {y}", month(m))
}

pub fn game_date(game: &Game) -> String {
    if !game.release_text.is_empty() {
        game.release_text.clone()
    } else if game.released > 0 {
        date(game.released)
    } else {
        t!("Coming soon")
    }
}

/// Greyscale and blur for the squint test. Pixels are opaque RGBA.
pub fn filter(px: &[u8], w: usize, h: usize, blur: usize, grey: bool) -> (Vec<u8>, usize, usize) {
    let mut out = px.to_vec();
    if grey {
        for p in out.chunks_exact_mut(4) {
            let y = (p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) >> 8;
            p[..3].fill(y as u8);
        }
    }
    if blur == 0 || w < 8 || h < 8 {
        return (out, w, h);
    }
    // Quarter size first: a wide blur hides the difference and costs a sixteenth.
    let (sw, sh) = (w / 4, h / 4);
    let mut small = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        for x in 0..sw {
            for c in 0..4 {
                let mut sum = 0u32;
                for dy in 0..4 {
                    for dx in 0..4 {
                        sum += out[((y * 4 + dy) * w + x * 4 + dx) * 4 + c] as u32;
                    }
                }
                small[(y * sw + x) * 4 + c] = (sum / 16) as u8;
            }
        }
    }
    for _ in 0..2 {
        small = pass(&small, sw, sh, blur, 4, sw * 4, sw, sh);
        small = pass(&small, sw, sh, blur, sw * 4, 4, sh, sw);
    }
    (small, sw, sh)
}

/// One running-sum box blur along `step`, repeated for every `other` line.
#[allow(clippy::too_many_arguments)]
fn pass(px: &[u8], w: usize, h: usize, radius: usize, step: usize, other: usize, length: usize, lines: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    let r = radius.min(length - 1) as isize;
    let count = (2 * r + 1) as u32;
    for line in 0..lines {
        for c in 0..4 {
            let at = |i: isize| px[line * other + i.clamp(0, length as isize - 1) as usize * step + c] as u32;
            let mut sum: u32 = (-r..=r).map(at).sum();
            for i in 0..length as isize {
                out[line * other + i as usize * step + c] = (sum / count) as u8;
                sum = sum + at(i + r + 1) - at(i - r);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices() {
        let cut = |p, d| discounted(p, d).0;
        assert_eq!(discounted("$14.99", 20), ("$11.99".into(), "$14.99".into()));
        assert_eq!(cut("14,99€", 50), "7,50€");
        assert_eq!(cut("₺1.299,00", 10), "₺1169,10");
        assert_eq!(cut("¥ 1200", 25), "¥ 900");
        assert_eq!(discounted("$14.99", 0), ("$14.99".into(), String::new()));
        assert_eq!(cut("Free", 50), "Free");
    }

    #[test]
    fn dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(1506693600), (2017, 9, 29));
        assert_eq!(civil(1709164800), (2024, 2, 29));
        assert_eq!(date(1456509578), "26 Feb 2016");
    }

    #[test]
    fn filters_keep_a_flat_picture_flat() {
        let px = [90, 90, 90, 255].repeat(64 * 40);
        let (out, w, h) = filter(&px, 64, 40, 3, true);
        assert_eq!((w, h), (16, 10));
        assert!(out.chunks_exact(4).all(|p| p[0] >= 88 && p[0] <= 91 && p[3] == 255));
        let (grey, w, _) = filter(&[255, 0, 0, 255].repeat(100), 10, 10, 0, true);
        assert!(w == 10 && grey[0] == grey[1] && grey[1] == grey[2]);
    }
}
