//! Places the cards of the overview so that related images share rows and every edge lines up.

/// Space around a card's picture, and the text area under it.
const PAD: f32 = 8.0;
const FOOT: f32 = 62.0;
const GAP: f32 = 12.0;
/// Between the two groups, and above a group for its title.
const GROUP_GAP: f32 = 30.0;
const TITLE: f32 = 32.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    pub key: String,
    pub x: f32,
    pub y: f32,
    /// Size of the picture; the card is larger by its frame and text.
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub places: Vec<Place>,
    /// Group index, x and y of its title.
    pub titles: Vec<(usize, f32, f32)>,
    pub w: f32,
    pub h: f32,
}

#[cfg(test)]
pub fn card_size(w: f32, h: f32) -> (f32, f32) {
    (w + PAD * 2.0, h + PAD + FOOT)
}

struct Group<'a> {
    items: Vec<(&'a str, f32)>,
    x: f32,
    y: f32,
    w: f32,
    out: Vec<Place>,
}

impl Group<'_> {
    fn ratio(&self, key: &str) -> Option<f32> {
        self.items.iter().find(|(k, _)| *k == key).map(|(_, r)| *r)
    }

    fn put(&mut self, key: &str, x: f32, y: f32, w: f32, h: f32) {
        self.out.push(Place { key: key.into(), x, y, w, h });
    }

    /// Cards of one height that fill the width together.
    fn row(&mut self, keys: &[&str]) {
        let found: Vec<(&str, f32)> = keys.iter().filter_map(|k| Some((*k, self.ratio(k)?))).collect();
        if found.is_empty() {
            return;
        }
        let n = found.len() as f32;
        let h = (self.w - n * PAD * 2.0 - (n - 1.0) * GAP) / found.iter().map(|(_, r)| r).sum::<f32>();
        let mut x = self.x;
        for (key, ratio) in found {
            self.put(key, x, self.y, h * ratio, h);
            x += h * ratio + PAD * 2.0 + GAP;
        }
        self.y += h + PAD + FOOT + GAP;
    }

    /// Two wide cards on top of each other next to a tall one of the same total height.
    fn beside_tall(&mut self, pair: [&str; 2], tall: &str, tall_first: bool) {
        let (Some(a), Some(b), Some(t)) = (self.ratio(pair[0]), self.ratio(pair[1]), self.ratio(tall)) else {
            return self.row(&[pair[0], pair[1], tall]);
        };
        let chrome = PAD + FOOT;
        let w = (self.w - 4.0 * PAD - GAP - (chrome + GAP) * t) / (1.0 + (1.0 / a + 1.0 / b) * t);
        let (ha, hb) = (w / a, w / b);
        let ht = ha + hb + chrome + GAP;
        let (wide, narrow) = (w + PAD * 2.0, ht * t + PAD * 2.0);
        let (xp, xt) = if tall_first { (self.x + narrow + GAP, self.x) } else { (self.x, self.x + wide + GAP) };
        self.put(pair[0], xp, self.y, w, ha);
        self.put(pair[1], xp, self.y + ha + chrome + GAP, w, hb);
        self.put(tall, xt, self.y, ht * t, ht);
        self.y += ht + chrome + GAP;
    }

    /// Any number of cards of one height, wrapped.
    fn flow(&mut self, height: f32) {
        let (mut x, start) = (self.x, self.x);
        for (key, ratio) in self.items.clone() {
            // Very long or very tall sizes still need room for their name.
            let w = (height * ratio).min(self.w - PAD * 2.0);
            let h = w / ratio;
            let step = w.max(190.0) + PAD * 2.0 + GAP;
            if x > start && x + step - GAP > start + self.w {
                x = start;
                self.y += height + PAD + FOOT + GAP;
            }
            self.put(key, x, self.y, w, h);
            x += step;
        }
        self.y += height + PAD + FOOT + GAP;
    }
}

fn arrange(width: f32, side: bool, bundle: bool, items: &[(&str, f32)], custom: &[(&str, f32)]) -> Page {
    let mut page = Page { w: width, ..Default::default() };
    let first = if side { (width - GROUP_GAP) * 0.545 } else { width };
    let second = if side { width - GROUP_GAP - first } else { width };
    let mut group = Group { items: items.to_vec(), x: 0.0, y: TITLE, w: first, out: Vec::new() };
    page.titles.push((0, 0.0, 0.0));
    if bundle {
        group.beside_tall(["b-header", "b-main"], "b-vertical", false);
        group.row(&["b-small", "b-background"]);
    } else {
        group.beside_tall(["header", "main"], "vertical", false);
        group.row(&["small", "background"]);
    }
    let end = group.y;
    let (x, y) = if side { (first + GROUP_GAP, 0.0) } else { (0.0, end + GROUP_GAP - GAP) };
    page.titles.push((1, x, y));
    (group.x, group.y, group.w) = (x, y + TITLE, second);
    if bundle {
        group.row(&["b-bundle"]);
    } else {
        group.beside_tall(["libraryHeader", "logo"], "library", true);
        group.row(&["hero"]);
    }
    let mut bottom = end.max(group.y);
    page.places = group.out;
    if !custom.is_empty() {
        let y = bottom + GROUP_GAP - GAP;
        page.titles.push((2, 0.0, y));
        let mut extra = Group { items: custom.to_vec(), x: 0.0, y: y + TITLE, w: width, out: Vec::new() };
        extra.flow(150.0);
        bottom = extra.y;
        page.places.extend(extra.out);
    }
    page.h = bottom - GAP;
    page
}

/// `zoom` 1 fits the window; `items` and `custom` are keys with their width to height ratio.
pub fn overview(area: (f32, f32), zoom: f32, bundle: bool, items: &[(&str, f32)], custom: &[(&str, f32)]) -> Page {
    let side = area.0 >= 880.0;
    let widest = area.0.max(420.0);
    let narrowest = if side { 880.0_f32.min(widest) } else { 420.0 };
    let (mut low, mut high) = (narrowest, widest);
    // Custom sizes may scroll; the Steam images should be on screen together.
    let fits = |w: f32| arrange(w, side, bundle, items, &[]).h <= area.1;
    let base = if fits(widest) {
        widest
    } else if !fits(narrowest) {
        // Too low a window to fit at a readable size, so it scrolls.
        if side { narrowest } else { widest }
    } else {
        for _ in 0..14 {
            let middle = (low + high) / 2.0;
            if fits(middle) { low = middle } else { high = middle }
        }
        low
    };
    arrange((base * zoom).max(420.0), side, bundle, items, custom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::slots;

    fn items(bundle: bool) -> Vec<(&'static str, f32)> {
        slots::active(bundle).map(|s| (s.key, s.w as f32 / s.h as f32)).collect()
    }

    #[test]
    fn every_card_is_placed_once_and_none_overlap() {
        for bundle in [false, true] {
            for area in [(1500.0, 760.0), (960.0, 600.0), (640.0, 500.0)] {
                for zoom in [0.6, 1.0, 1.8] {
                    let items = items(bundle);
                    let custom = [("custom-a", 6.0), ("custom-b", 0.4), ("custom-c", 1.0)];
                    let page = overview(area, zoom, bundle, &items, &custom);
                    assert_eq!(page.places.len(), items.len() + custom.len());
                    for (i, a) in page.places.iter().enumerate() {
                        assert!(a.w > 10.0 && a.h > 10.0, "{a:?}");
                        let (aw, ah) = card_size(a.w, a.h);
                        assert!(a.y + ah <= page.h + 1.0 && a.x + aw <= page.w + 1.0, "{a:?} {} {}", page.w, page.h);
                        for b in &page.places[i + 1..] {
                            let (bw, bh) = card_size(b.w, b.h);
                            let beside = a.x + aw <= b.x + 0.5 || b.x + bw <= a.x + 0.5;
                            let above = a.y + ah <= b.y + 0.5 || b.y + bh <= a.y + 0.5;
                            assert!(beside || above, "{a:?} {b:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_large_window_shows_everything() {
        let page = overview((1500.0, 760.0), 1.0, false, &items(false), &[]);
        assert!(page.h <= 760.0 && page.w <= 1500.0, "{} x {}", page.w, page.h);
    }
}
