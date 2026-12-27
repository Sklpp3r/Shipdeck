//! A drawable snapshot of one image. It owns everything it needs, so any thread can render it.

use std::sync::Arc;

use super::project::{Placement, Project, State, Target};
use super::render::{Bitmap, Panel, Quality, Style};
use super::slots::LOGO_ON_HERO;
use super::store::Store;

/// Stands for the finished logo inside the logo-on-hero view.
pub const LOGO_ITEM: u32 = u32::MAX;

#[derive(Clone)]
pub struct Item {
    pub id: u32,
    pub image: Arc<Bitmap>,
    pub at: Placement,
    pub style: Style,
    pub sharp: bool,
    pub locked: bool,
}

#[derive(Clone)]
pub struct Scene {
    pub w: u32,
    pub h: u32,
    pub quality: Quality,
    /// Back to front.
    pub items: Vec<Item>,
    /// A finished picture that is shown instead of layers.
    pub flat: Option<Arc<Bitmap>>,
}

impl Scene {
    pub fn of(project: &Project, store: &Store, target: &Target) -> Scene {
        let mut scene = Scene { w: target.w, h: target.h, quality: project.quality, items: Vec::new(), flat: None };
        if target.key == LOGO_ON_HERO {
            if let Some(hero) = project.target("hero") {
                let hero = Scene::of(project, store, &hero);
                scene.flat = hero.flat;
                scene.items = hero.items;
            }
            if let Some(logo) = logo_image(project, store) {
                let at = project.logo_pos.unwrap_or_else(|| default_logo(&logo));
                scene.items.push(Item { id: LOGO_ITEM, image: logo, at, style: Style::default(), sharp: false, locked: false });
            }
            return scene;
        }
        let file = match project.state(&target.key) {
            State::File => project.ready.get(&target.key),
            State::Reference => project.refs.get(&target.key),
            _ => None,
        };
        if let Some(file) = file {
            scene.flat = store.bitmap(&project.id, file);
            return scene;
        }
        for layer in project.layers().filter(|l| project.is_shown(target, l)) {
            let Some(image) = store.bitmap(&project.id, &layer.asset) else { continue };
            let panel = layer.panel.map(|index| Panel { index, count: project.games });
            let style = Style { panel, opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u32, flip: layer.flip };
            scene.items.push(Item {
                id: layer.id,
                image,
                at: project.placement(target, layer),
                style,
                sharp: layer.sharp,
                locked: layer.locked,
            });
        }
        scene.items.reverse();
        scene
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.flat.is_none()
    }

    pub fn render(&self, w: u32, h: u32, quality: Quality) -> Bitmap {
        let mut out = Bitmap::new(w, h);
        if let Some(flat) = &self.flat {
            // Logos keep their shape; everything else fills its image.
            let fits = (flat.w as f32 / flat.h as f32 / (self.w as f32 / self.h as f32) - 1.0).abs() < 0.02;
            let (kx, ky) = (w as f32 / flat.w as f32, h as f32 / flat.h as f32);
            let (sx, sy) = if fits {
                (kx, ky)
            } else if flat.is_opaque() {
                (kx.max(ky), kx.max(ky))
            } else {
                (kx.min(ky), kx.min(ky))
            };
            out.draw(flat, Placement { x: w as f32 / 2.0, y: h as f32 / 2.0, sx, sy, rot: 0.0 }, quality, Style::default());
        }
        let (kx, ky) = (w as f32 / self.w as f32, h as f32 / self.h as f32);
        for item in &self.items {
            let at =
                Placement { x: item.at.x * kx, y: item.at.y * ky, sx: item.at.sx * kx, sy: item.at.sy * ky, rot: item.at.rot };
            out.draw(&item.image, at, if item.sharp { Quality::Pixel } else { quality }, item.style);
        }
        out
    }

    pub fn full(&self) -> Bitmap {
        self.render(self.w, self.h, self.quality)
    }

    /// Topmost item with something visible at this point of the image.
    pub fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.items
            .iter()
            .rev()
            .filter(|item| !item.locked)
            .find(|item| {
                let (sin, cos) = item.at.rot.to_radians().sin_cos();
                let (dx, dy) = (x - item.at.x, y - item.at.y);
                let along = (dx * cos + dy * sin) / item.at.sx;
                let u = if item.style.flip { -along } else { along } + item.image.w as f32 / 2.0;
                let v = (-dx * sin + dy * cos) / item.at.sy + item.image.h as f32 / 2.0;
                // Thin letters are hard to hit, so look around a little.
                let reach = (6.0 / item.at.sx).max(1.0);
                [(0.0, 0.0), (reach, 0.0), (-reach, 0.0), (0.0, reach), (0.0, -reach)]
                    .iter()
                    .any(|(ox, oy)| item.image.alpha_at((u + ox).floor() as i32, (v + oy).floor() as i32) > 24)
            })
            .map(|item| item.id)
    }
}

/// The library logo as Steam gets it: trimmed.
fn logo_image(project: &Project, store: &Store) -> Option<Arc<Bitmap>> {
    let scene = Scene::of(project, store, &project.target("logo")?);
    if scene.is_empty() {
        return None;
    }
    scene.full().trimmed().map(Arc::new)
}

/// Steam pins the logo to one of four places: bottom left, top, middle or bottom centre.
pub fn pin_logo(place: usize, logo: &Bitmap, s: f32) -> Placement {
    const EDGE: f32 = 110.0;
    let (w, h) = (logo.w as f32 * s, logo.h as f32 * s);
    let (x, y) = match place {
        0 => (EDGE + w / 2.0, 1240.0 - EDGE - h / 2.0),
        1 => (1920.0, EDGE + h / 2.0),
        2 => (1920.0, 620.0),
        _ => (1920.0, 1240.0 - EDGE - h / 2.0),
    };
    Placement { x, y, sx: s, sy: s, rot: 0.0 }
}

/// The pin closest to where the logo was dropped, at the size it has there.
pub fn nearest_pin(logo: &Bitmap, at: Placement) -> Placement {
    let s = at.sx.min(at.sy).clamp(0.02, (3840.0 / logo.w as f32).min(1240.0 / logo.h as f32));
    let far = |p: &Placement| (p.x - at.x).hypot(p.y - at.y);
    (0..4).map(|i| pin_logo(i, logo, s)).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(at)
}

fn default_logo(logo: &Bitmap) -> Placement {
    pin_logo(0, logo, (3840.0 * 0.32 / logo.w as f32).min(1240.0 * 0.5 / logo.h as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logos_go_to_the_nearest_pin() {
        let logo = Bitmap::new(1000, 400);
        for place in 0..4 {
            let pin = pin_logo(place, &logo, 1.0);
            let dropped = Placement { x: pin.x + 60.0, y: pin.y - 40.0, ..pin };
            assert_eq!(nearest_pin(&logo, dropped), pin);
        }
    }
}
