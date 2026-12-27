//! Connects the studio screens to the document, the renderer and Steam's data.

use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel, Weak,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::export;
use super::layout;
use super::preview::{self, List, Pool};
use super::project::{Custom, Folder, Kind, Layer, Node, Placement, Project, State, Target};
use super::render::{Bitmap, Quality};
use super::scene::{LOGO_ITEM, Scene, nearest_pin, pin_logo};
use super::slots::{self, LOGO_ON_HERO};
use super::steam::{self, Game};
use super::store::{self, Store};
use crate::{
    AppWindow, BoardTitle, BundleSlot, CardItem, GameRow, GroupItem, Handle, LayerDetail, LayerItem, ProjectItem, Shell,
    ShownItem, SizeRow, St, TagItem, Tip, ToggleItem, ZoneItem, app, shell, t,
};

const IMAGE_TYPES: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp"];
const HANDLE_REACH: f32 = 10.0;
const SNAP: f32 = 6.0;
const THUMB_H: f32 = 190.0;

/// A selection's box: centre, half size and rotation, in image pixels.
#[derive(Debug, Clone, Copy)]
struct Frame {
    x: f32,
    y: f32,
    hw: f32,
    hh: f32,
    rot: f32,
}

impl Frame {
    fn point(&self, u: f32, v: f32) -> (f32, f32) {
        let (sin, cos) = self.rot.to_radians().sin_cos();
        let (dx, dy) = (u * self.hw, v * self.hh);
        (self.x + dx * cos - dy * sin, self.y + dx * sin + dy * cos)
    }

    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = self.rot.to_radians().sin_cos();
        let (dx, dy) = (x - self.x, y - self.y);
        (dx * cos + dy * sin, -dx * sin + dy * cos)
    }

    /// Half size of the upright box around it.
    fn extent(&self) -> (f32, f32) {
        let (sin, cos) = self.rot.to_radians().sin_cos();
        (self.hw * cos.abs() + self.hh * sin.abs(), self.hw * sin.abs() + self.hh * cos.abs())
    }
}

/// Corners and edges, clockwise from the top left.
const HANDLES: [(f32, f32); 8] =
    [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (-1.0, 1.0), (-1.0, 0.0)];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Grab {
    Move,
    Size(usize),
    Turn,
}

struct Drag {
    grab: Grab,
    from: (f32, f32),
    frame: Frame,
    origin: Vec<(u32, Placement)>,
    before: Box<Project>,
    moved: bool,
}

type ImageKey = (String, u32, u32);

struct Core {
    ui: Weak<AppWindow>,
    store: Store,
    project: Project,
    undo: Vec<Project>,
    redo: Vec<Project>,
    last_edit: Option<(&'static str, Instant)>,
    dirty: bool,
    selected: Option<u32>,
    slot: String,
    area: (f32, f32),
    drag: Option<Drag>,
    scene: Option<Scene>,
    thumbs: HashMap<String, (Image, bool)>,
    /// Room for the overview, and where each card went.
    board: (f32, f32),
    places: HashMap<String, layout::Place>,
    /// One background pass at a time; a change during it asks for another.
    drawing: bool,
    draw_again: bool,
    layer_thumbs: HashMap<String, Image>,
    own: HashMap<ImageKey, Image>,
    remote: HashMap<ImageKey, Image>,
    /// Bumped with every change of the document or preview; late results are dropped.
    drawn: Arc<AtomicU64>,
    listed: Arc<AtomicU64>,
    tags: Vec<(u32, String)>,
    tag_purpose: i32,
    pool: Pool,
    pool_tag: Option<u32>,
    pool_games: Vec<Game>,
    pool_for: Option<String>,
    random_page: u32,
}

#[derive(Clone)]
pub struct Studio {
    core: Rc<RefCell<Core>>,
    timers: Rc<Timers>,
    area: Rc<Cell<(f32, f32)>>,
    board: Rc<Cell<(f32, f32)>>,
}

#[derive(Default)]
struct Timers {
    save: Timer,
    settle: Timer,
    filter: Timer,
    area: Timer,
    board: Timer,
}

fn to_image(bitmap: &Bitmap) -> Image {
    Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&bitmap.px, bitmap.w, bitmap.h))
}

fn rows<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Write changed rows into `model`; false when the list itself is different.
/// Rows that stay keep their elements, so double clicks and open menus survive.
fn update<T: Clone + PartialEq + 'static>(model: &ModelRc<T>, items: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    if model.row_count() != items.len() || model.iter().zip(items).any(|(a, b)| !same(&a, b)) {
        return false;
    }
    for (i, item) in items.iter().enumerate() {
        if model.row_data(i).as_ref() != Some(item) {
            model.set_row_data(i, item.clone());
        }
    }
    true
}

fn update_cards(model: &ModelRc<CardItem>, items: &[CardItem]) -> bool {
    update(model, items, |a, b| a.key == b.key)
}

fn zones(target: &Target) -> ModelRc<ZoneItem> {
    let zones = target.slot.map(|s| s.zones).unwrap_or_default().iter().map(|z| ZoneItem {
        label: crate::i18n::tr(z.label).into(),
        x: z.rect[0],
        y: z.rect[1],
        w: z.rect[2],
        h: z.rect[3],
        keep: z.keep,
    });
    rows(zones.collect())
}

fn kind_index(kind: Kind) -> i32 {
    match kind {
        Kind::Art => 0,
        Kind::Title => 1,
        Kind::Character => 2,
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A decoded and stored file, ready to become a layer.
struct Loaded {
    asset: String,
    name: String,
    w: u32,
    h: u32,
    kind: Kind,
    clear: bool,
}

fn load_file(store: &Store, id: &str, path: &Path, hint: Option<Kind>, trim: bool) -> anyhow::Result<Loaded> {
    let bytes = std::fs::read(path)?;
    let (mut asset, mut image) = store.add_asset(id, &bytes)?;
    let name = stem(path);
    let clear = image.clear_share() > 0.05;
    let lower = name.to_lowercase();
    let named = ["logo", "title", "baslik", "başlık", "wordmark"].iter().any(|w| lower.contains(w));
    let kind = hint.unwrap_or(if clear && (trim || named) { Kind::Title } else { Kind::Art });
    // Empty margins would make a title sit too small and off centre.
    if trim
        && kind == Kind::Title
        && let Some(cut) = image.trimmed()
        && (cut.w * 100 < image.w * 97 || cut.h * 100 < image.h * 97)
    {
        (asset, image) = store.add_asset(id, &cut.encode_png()?)?;
    }
    Ok(Loaded { asset, name, w: image.w, h: image.h, kind, clear })
}

fn load_files(store: &Store, id: &str, paths: &[PathBuf], hint: Option<Kind>) -> (Vec<Loaded>, Vec<String>) {
    let size = |p: &PathBuf| image::image_dimensions(p).ok();
    // Several files of one size are layers cut from the same canvas.
    let aligned =
        hint.is_none() && paths.len() > 1 && size(&paths[0]).is_some_and(|first| paths.iter().all(|p| size(p) == Some(first)));
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for path in paths {
        match load_file(store, id, path, hint, !aligned) {
            Ok(file) => good.push(file),
            Err(_) => bad.push(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        }
    }
    (good, bad)
}

impl Core {
    fn ui(&self) -> AppWindow {
        self.ui.unwrap()
    }

    fn view(&self) -> i32 {
        self.ui().global::<St>().get_view()
    }

    // ---- editing -------------------------------------------------------

    fn remember(&mut self, before: Project) {
        self.undo.push(before);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Change the document. Quick repeats with the same `tag` undo as one step.
    fn edit(&mut self, tag: &'static str, change: impl FnOnce(&mut Project)) {
        let before = self.project.clone();
        change(&mut self.project);
        if self.project == before {
            return;
        }
        let repeat =
            !tag.is_empty() && self.last_edit.is_some_and(|(last, at)| last == tag && at.elapsed() < Duration::from_millis(900));
        if !repeat {
            self.remember(before);
        }
        self.last_edit = Some((tag, Instant::now()));
        self.changed();
    }

    fn changed(&mut self) {
        self.project.modified = store::now();
        self.dirty = true;
        self.own.clear();
        self.drawn.fetch_add(1, Ordering::SeqCst);
        if self.selected.is_some_and(|id| self.project.members(id).is_empty() && self.project.folder(id).is_none()) {
            self.selected = None;
        }
    }

    fn step(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(mut project) = from.pop() {
            project.name = self.project.name.clone();
            to.push(std::mem::replace(&mut self.project, project));
            self.last_edit = None;
            self.drag = None;
            self.changed();
        }
    }

    fn save(&mut self) {
        if !std::mem::take(&mut self.dirty) || (self.project.is_blank() && self.project.name.is_empty()) {
            return;
        }
        if let Err(e) = self.store.save(&self.project) {
            shell::toast(&self.ui(), format!("{e:#}"), true);
        }
    }

    // ---- selection and geometry -----------------------------------------

    fn target(&self) -> Option<Target> {
        self.project.target(&self.slot)
    }

    fn members(&self) -> Vec<(u32, Placement)> {
        let Some(scene) = &self.scene else { return Vec::new() };
        let ids = if self.slot == LOGO_ON_HERO {
            vec![LOGO_ITEM]
        } else {
            self.selected.map(|id| self.project.members(id)).unwrap_or_default()
        };
        scene.items.iter().filter(|i| ids.contains(&i.id) && !i.locked).map(|i| (i.id, i.at)).collect()
    }

    fn frame(&self) -> Option<Frame> {
        let scene = self.scene.as_ref()?;
        let boxes: Vec<Frame> = self
            .members()
            .iter()
            .filter_map(|(id, at)| {
                let item = scene.items.iter().find(|i| i.id == *id)?;
                Some(Frame {
                    x: at.x,
                    y: at.y,
                    hw: item.image.w as f32 * at.sx / 2.0,
                    hh: item.image.h as f32 * at.sy / 2.0,
                    rot: at.rot,
                })
            })
            .collect();
        if boxes.len() < 2 {
            return boxes.first().copied();
        }
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for f in &boxes {
            let (ex, ey) = f.extent();
            (l, t, r, b) = (l.min(f.x - ex), t.min(f.y - ey), r.max(f.x + ex), b.max(f.y + ey));
        }
        Some(Frame { x: (l + r) / 2.0, y: (t + b) / 2.0, hw: (r - l) / 2.0, hh: (b - t) / 2.0, rot: 0.0 })
    }

    /// Image pixels per screen pixel.
    fn ratio(&self) -> f32 {
        self.target().map_or(1.0, |t| t.w as f32 / self.area.0.max(1.0))
    }

    fn set_placement(&mut self, id: u32, at: Placement) {
        if id == LOGO_ITEM {
            self.project.logo_pos = Some(at);
        } else {
            self.project.placements.entry(self.slot.clone()).or_default().insert(id, at);
        }
        if let Some(item) = self.scene.as_mut().and_then(|s| s.items.iter_mut().find(|i| i.id == id)) {
            item.at = at;
        }
    }

    fn turn_handle(&self, frame: &Frame) -> (f32, f32) {
        let (x, y) = frame.point(0.0, -1.0);
        let (sin, cos) = frame.rot.to_radians().sin_cos();
        let reach = 24.0 * self.ratio();
        (x + sin * reach, y - cos * reach)
    }

    fn grab_at(&self, x: f32, y: f32) -> Option<Grab> {
        let frame = self.frame()?;
        if !self.ui().global::<St>().get_show_handles() {
            return None;
        }
        let reach = HANDLE_REACH * self.ratio();
        let near = |(px, py): (f32, f32)| (px - x).hypot(py - y) <= reach;
        if near(self.turn_handle(&frame)) {
            return Some(Grab::Turn);
        }
        HANDLES.iter().position(|(u, v)| near(frame.point(*u, *v))).map(Grab::Size)
    }

    fn cursor(&self, grab: Option<Grab>, over: bool) -> i32 {
        match grab {
            Some(Grab::Turn) => 2,
            Some(Grab::Size(i)) => {
                let (u, v) = HANDLES[i];
                let rot = self.frame().map_or(0.0, |f| f.rot);
                let angle = (v.atan2(u).to_degrees() + rot).rem_euclid(180.0);
                match angle {
                    a if !(22.5..157.5).contains(&a) => 3,
                    a if a < 67.5 => 5,
                    a if a < 112.5 => 4,
                    _ => 6,
                }
            }
            Some(Grab::Move) => 1,
            None if over => 1,
            None => 0,
        }
    }

    fn pointer(&mut self, kind: i32, sx: f32, sy: f32, ctrl: bool, alt: bool, shift: bool) {
        let Some(target) = self.target() else { return };
        let k = self.ratio();
        let (x, y) = (sx * k, sy * k);
        let ui = self.ui();
        let st = ui.global::<St>();
        match kind {
            0 => {
                let mut grab = self.grab_at(x, y).filter(|_| !ctrl);
                if grab.is_none() && !(ctrl && !self.members().is_empty()) {
                    let hit = self.scene.as_ref().and_then(|s| s.hit(x, y));
                    if self.slot != LOGO_ON_HERO {
                        // A click on part of the selected folder keeps the folder.
                        let keep = hit.is_some_and(|id| self.selected.is_some_and(|s| self.project.members(s).contains(&id)));
                        if !keep {
                            self.selected = hit;
                            self.show_layers();
                        }
                    }
                    grab = hit.filter(|id| self.slot != LOGO_ON_HERO || *id == LOGO_ITEM).map(|_| Grab::Move);
                } else if grab.is_none() {
                    grab = Some(Grab::Move);
                }
                if let (Some(grab), Some(frame)) = (grab, self.frame()) {
                    self.drag = Some(Drag {
                        grab,
                        from: (x, y),
                        frame,
                        origin: self.members(),
                        before: Box::new(self.project.clone()),
                        moved: false,
                    });
                }
                self.show_selection();
            }
            1 => {
                if self.drag.is_none() {
                    let grab = self.grab_at(x, y);
                    let over = grab.is_none()
                        && self
                            .scene
                            .as_ref()
                            .and_then(|s| s.hit(x, y))
                            .is_some_and(|id| self.slot != LOGO_ON_HERO || id == LOGO_ITEM);
                    st.set_cursor(self.cursor(grab, over));
                    return;
                }
                self.drag_to(&target, x, y, alt, shift);
            }
            _ => {
                st.set_guide_x(-1.0);
                st.set_guide_y(-1.0);
                st.set_readout("".into());
                if let Some(drag) = self.drag.take()
                    && drag.moved
                {
                    self.settle_logo();
                    self.remember(*drag.before);
                    self.last_edit = None;
                    self.changed();
                }
                self.show_canvas(false);
            }
        }
    }

    fn drag_to(&mut self, target: &Target, x: f32, y: f32, alt: bool, shift: bool) {
        let k = self.ratio();
        let Some(drag) = &mut self.drag else { return };
        let (mut dx, mut dy) = (x - drag.from.0, y - drag.from.1);
        if !drag.moved && dx.hypot(dy) < 2.0 * k {
            return;
        }
        drag.moved = true;
        let (frame, grab, origin) = (drag.frame, drag.grab, drag.origin.clone());
        let (mut guide_x, mut guide_y) = (-1.0, -1.0);
        let mut readout = String::new();
        let mut next = Vec::new();
        match grab {
            Grab::Move => {
                if !alt {
                    let (ex, ey) = frame.extent();
                    let snap = |centre: f32, extent: f32, size: f32| {
                        let lines = [0.0, size / 2.0, size];
                        let edges = [centre - extent, centre, centre + extent];
                        lines
                            .iter()
                            .flat_map(|line| edges.iter().map(move |edge| (line - edge, *line)))
                            .filter(|(gap, _)| gap.abs() < SNAP * k)
                            .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
                    };
                    if let Some((gap, line)) = snap(frame.x + dx, ex, target.w as f32) {
                        dx += gap;
                        guide_x = (line / k).min(target.w as f32 / k - 1.0);
                    }
                    if let Some((gap, line)) = snap(frame.y + dy, ey, target.h as f32) {
                        dy += gap;
                        guide_y = (line / k).min(target.h as f32 / k - 1.0);
                    }
                }
                next.extend(origin.iter().map(|(id, at)| (*id, Placement { x: at.x + dx, y: at.y + dy, ..*at })));
                readout = format!("x {:.0}  y {:.0}", frame.x + dx, frame.y + dy);
            }
            Grab::Size(i) => {
                let (u, v) = HANDLES[i];
                let (px, py) = frame.local(x, y);
                // The opposite side stays put, or the centre with Alt.
                let (ax, ay) = if alt { (0.0, 0.0) } else { (-u * frame.hw, -v * frame.hh) };
                let grow = |p: f32, a: f32, u: f32, half: f32| (p - a) * u / (half * if alt { 1.0 } else { 2.0 }).max(0.01);
                let (gx, gy) = (grow(px, ax, u, frame.hw), grow(py, ay, v, frame.hh));
                let free = shift && origin.len() == 1;
                let (fx, fy) = match (u != 0.0, v != 0.0) {
                    (true, true) if free => (gx, gy),
                    (true, true) => {
                        let (a, b) = (frame.hw * frame.hw, frame.hh * frame.hh);
                        let f = (gx * a + gy * b) / (a + b);
                        (f, f)
                    }
                    (true, false) => (gx, if free { 1.0 } else { gx }),
                    _ => (if free { 1.0 } else { gy }, gy),
                };
                let low = 4.0 * k / (frame.hw.max(frame.hh) * 2.0).max(0.01);
                let (fx, fy) = (fx.max(low), fy.max(low));
                let (sin, cos) = frame.rot.to_radians().sin_cos();
                for (id, at) in &origin {
                    let (lx, ly) = frame.local(at.x, at.y);
                    let (nx, ny) = (ax + (lx - ax) * fx, ay + (ly - ay) * fy);
                    let (x, y) = (frame.x + nx * cos - ny * sin, frame.y + nx * sin + ny * cos);
                    next.push((*id, Placement { x, y, sx: at.sx * fx, sy: at.sy * fy, rot: at.rot }));
                }
                readout = format!("{:.0} x {:.0}", frame.hw * 2.0 * fx, frame.hh * 2.0 * fy);
            }
            Grab::Turn => {
                let angle = |px: f32, py: f32| (py - frame.y).atan2(px - frame.x).to_degrees();
                let mut turn = angle(x, y) - angle(drag.from.0, drag.from.1);
                if !alt && origin.len() == 1 {
                    let full = frame.rot + turn;
                    let straight = (full / 90.0).round() * 90.0;
                    if (full - straight).abs() < 3.0 {
                        turn = straight - frame.rot;
                    }
                }
                let (sin, cos) = turn.to_radians().sin_cos();
                for (id, at) in &origin {
                    let (dx, dy) = (at.x - frame.x, at.y - frame.y);
                    let (x, y) = (frame.x + dx * cos - dy * sin, frame.y + dx * sin + dy * cos);
                    let rot = (at.rot + turn + 180.0).rem_euclid(360.0) - 180.0;
                    readout = format!("{rot:.0}°");
                    next.push((*id, Placement { x, y, rot, ..*at }));
                }
            }
        }
        for (id, at) in next {
            self.set_placement(id, at);
        }
        let ui = self.ui();
        let st = ui.global::<St>();
        st.set_guide_x(guide_x);
        st.set_guide_y(guide_y);
        st.set_readout(readout.into());
        self.show_canvas(true);
    }

    /// Steam has no free placement for the logo, so it moves to the closest pin.
    fn settle_logo(&mut self) {
        let logo =
            self.scene.as_ref().filter(|_| self.slot == LOGO_ON_HERO).and_then(|s| s.items.iter().find(|i| i.id == LOGO_ITEM));
        if let Some(at) = logo.map(|item| nearest_pin(&item.image, item.at)) {
            self.set_placement(LOGO_ITEM, at);
        }
    }

    fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.project = *drag.before;
        let ui = self.ui();
        let st = ui.global::<St>();
        st.set_guide_x(-1.0);
        st.set_guide_y(-1.0);
        st.set_readout("".into());
        true
    }

    /// Change the selected layers' placements as one coalesced edit.
    fn adjust(&mut self, tag: &'static str, change: impl Fn(&Frame, &Placement) -> Placement) {
        let (Some(frame), members) = (self.frame(), self.members()) else { return };
        let before = self.project.clone();
        for (id, at) in members {
            self.set_placement(id, change(&frame, &at));
        }
        self.settle_logo();
        let after = std::mem::replace(&mut self.project, before);
        self.edit(tag, move |p| *p = after);
        self.show_canvas(false);
    }

    // ---- screens --------------------------------------------------------

    fn show_projects(&self) {
        let items = self.store.list().into_iter().map(|e| ProjectItem {
            name: if e.name.trim().is_empty() { t!("Untitled game") } else { e.name }.into(),
            when: preview::date(e.modified as i64).into(),
            thumb: std::fs::read(&e.thumb).ok().and_then(|b| Bitmap::decode(&b).ok()).map(|b| to_image(&b)).unwrap_or_default(),
            bundle: e.bundle,
            id: e.id.into(),
        });
        self.ui().global::<St>().set_projects(rows(items.collect()));
    }

    fn layer_thumb(&mut self, asset: &str) -> Image {
        if let Some(found) = self.layer_thumbs.get(asset) {
            return found.clone();
        }
        let Some(bitmap) = self.store.bitmap(&self.project.id, asset) else { return Image::default() };
        let s = (80.0 / bitmap.w as f32).min(60.0 / bitmap.h as f32).min(1.0);
        let small = bitmap.scaled((bitmap.w as f32 * s) as u32, (bitmap.h as f32 * s) as u32, Quality::Medium);
        let image = to_image(&small);
        self.layer_thumbs.insert(asset.into(), image.clone());
        image
    }

    fn show_layers(&mut self) {
        let mut items = Vec::new();
        for node in self.project.nodes.clone() {
            match node {
                Node::Folder(f) => items.push(LayerItem {
                    id: f.id as i32,
                    name: f.name.into(),
                    is_folder: true,
                    closed: f.closed,
                    hidden: f.hidden,
                    selected: self.selected == Some(f.id),
                    panel: -1,
                    ..Default::default()
                }),
                Node::Layer(l) => items.push(LayerItem {
                    id: l.id as i32,
                    thumb: self.layer_thumb(&l.asset),
                    name: l.name.into(),
                    inside: l.folder.is_some(),
                    hidden: l.hidden,
                    selected: self.selected == Some(l.id),
                    kind: kind_index(l.kind),
                    locked: l.locked,
                    panel: l.panel.map_or(-1, i32::from),
                    ..Default::default()
                }),
            }
        }
        // Layers of a closed folder are left out; rows then map back through their ids.
        let mut closed = false;
        items.retain(|i| {
            if i.is_folder {
                closed = i.closed;
            }
            i.is_folder || !i.inside || !closed
        });
        let ui = self.ui();
        let st = ui.global::<St>();
        if !update(&st.get_layers(), &items, |a, b| a.id == b.id && a.is_folder == b.is_folder) {
            st.set_layers(rows(items));
        }
        st.set_has_title(self.project.layers().any(|l| l.kind == Kind::Title));
        st.set_has_art(self.project.layers().any(|l| l.kind == Kind::Art));
        let slots = (0..if self.project.is_bundle() { self.project.games } else { 0 }).map(|i| {
            let layer = self.project.layers().find(|l| l.panel == Some(i)).cloned();
            (i, layer)
        });
        let slots: Vec<BundleSlot> = slots
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(i, layer)| BundleSlot {
                label: t!("Game {}: add its art", i + 1).into(),
                filled: layer.is_some(),
                name: layer.as_ref().map(|l| l.name.clone()).unwrap_or_default().into(),
                thumb: layer.map(|l| self.layer_thumb(&l.asset)).unwrap_or_default(),
            })
            .collect();
        st.set_bundle_slots(rows(slots));
        self.show_layer();
    }

    /// Images the left panel acts on: the open one, or every image that shows the layer.
    fn scope(&self, layer: &Layer) -> Vec<Target> {
        if self.view() == 3 {
            self.target().filter(|t| t.key != LOGO_ON_HERO).into_iter().collect()
        } else {
            self.project.targets().into_iter().filter(|t| self.project.is_shown(t, layer)).collect()
        }
    }

    /// Size compared to how large the layer starts out in this image.
    fn relative_size(&self, target: &Target, layer: &Layer) -> f32 {
        let base = self.project.default_placement(target, layer).sx / layer.size;
        self.project.placement(target, layer).sx / base.max(1e-6)
    }

    /// The selected layer, unless it is locked.
    fn movable(&self) -> Option<Layer> {
        self.selected.and_then(|id| self.project.layer(id)).filter(|l| !l.locked).cloned()
    }

    /// Fill the panels for the selected layer.
    fn show_layer(&mut self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        let folder = self.selected.and_then(|id| self.project.folder(id)).cloned();
        let layer = self.selected.and_then(|id| self.project.layer(id)).cloned();
        st.set_has_layer(folder.is_some() || layer.is_some());
        st.set_copy_from("".into());
        let name = match (&folder, &layer) {
            (Some(f), _) => f.name.clone(),
            (_, Some(l)) => l.name.clone(),
            _ => return,
        };
        // Leave the text alone while it is being typed.
        if st.get_layer_name().trim() != name {
            st.set_layer_name(name.into());
        }
        if let Some(f) = folder {
            st.set_layer(LayerDetail { id: f.id as i32, is_folder: true, hidden: f.hidden, ..Default::default() });
            return;
        }
        let Some(l) = layer else { return };
        let scope = self.scope(&l);
        let (size, turn) = match (self.view(), scope.first()) {
            (3, Some(target)) => (self.relative_size(target, &l), self.project.placement(target, &l).rot),
            _ => (l.size, l.turn),
        };
        st.set_size_knob((size.max(0.01).ln() / 4f32.ln()).clamp(-1.0, 1.0));
        st.set_turn_knob(turn);
        st.set_opacity_knob(l.opacity);
        let by_hand = self.project.placements.get(&self.slot).is_some_and(|m| m.contains_key(&l.id));
        if by_hand && self.target().is_some() {
            st.set_copy_from(self.slot_name(&self.slot).into());
        }
        st.set_layer(LayerDetail {
            id: l.id as i32,
            is_folder: false,
            kind: kind_index(l.kind),
            locked: l.locked,
            hidden: l.hidden,
            flip: l.flip,
            sharp: l.sharp,
            image: self.layer_picture(&l.asset),
            ratio: l.w as f32 / l.h.max(1) as f32,
            focus_x: l.focus[0],
            focus_y: l.focus[1],
            images: self.project.targets().iter().filter(|t| self.project.is_shown(t, &l)).count() as i32,
            size_text: format!("{:.0}%", size * 100.0).into(),
            turn_text: format!("{turn:.0}°").into(),
            can_place: !l.locked && !scope.is_empty(),
        });
    }

    /// The layer large enough to aim at in the focus picker.
    fn layer_picture(&mut self, asset: &str) -> Image {
        let key = format!("large {asset}");
        if let Some(found) = self.layer_thumbs.get(&key) {
            return found.clone();
        }
        let Some(bitmap) = self.store.bitmap(&self.project.id, asset) else { return Image::default() };
        let s = (540.0 / bitmap.w as f32).min(270.0 / bitmap.h as f32).min(1.0);
        let (w, h) = ((bitmap.w as f32 * s) as u32, (bitmap.h as f32 * s) as u32);
        let image = to_image(&bitmap.scaled(w.max(1), h.max(1), Quality::Medium));
        self.layer_thumbs.insert(key, image.clone());
        image
    }

    /// Move the selected layer in every image of the scope, as one edit.
    fn place(&mut self, tag: &'static str, change: impl Fn(&Project, &Target, &Layer, Placement) -> Placement) {
        let Some(layer) = self.movable() else { return };
        let scope = self.scope(&layer);
        self.edit(tag, |p| {
            for target in &scope {
                let at = change(p, target, &layer, p.placement(target, &layer));
                p.placements.entry(target.key.clone()).or_default().insert(layer.id, at);
            }
        });
    }

    /// Change the selected layer itself, and with it every image it was not arranged in by hand.
    fn change_layer(&mut self, tag: &'static str, change: impl FnOnce(&mut Layer)) {
        let Some(id) = self.selected else { return };
        self.edit(tag, |p| {
            if let Some(l) = p.layer_mut(id) {
                change(l);
            }
        });
    }

    fn set_size(&mut self, size: f32) {
        let size = size.clamp(0.05, 16.0);
        if self.view() == 3 {
            return self.place("size", |p, target, layer, at| {
                let base = p.default_placement(target, layer).sx / layer.size;
                let grow = base * size / at.sx.max(1e-6);
                Placement { sx: at.sx * grow, sy: at.sy * grow, ..at }
            });
        }
        let Some(layer) = self.movable() else { return };
        let grow = size / layer.size.max(1e-6);
        self.edit("size", |p| {
            if let Some(l) = p.layer_mut(layer.id) {
                l.size = size;
            }
            for at in p.placements.values_mut().filter_map(|m| m.get_mut(&layer.id)) {
                at.sx *= grow;
                at.sy *= grow;
            }
        });
    }

    fn set_turn(&mut self, turn: f32) {
        // Straight is what people aim for, so it is easy to hit.
        let turn = if turn.abs() < 3.0 { 0.0 } else { turn.round() };
        if self.view() == 3 {
            return self.place("turn", |_, _, _, at| Placement { rot: turn, ..at });
        }
        let Some(layer) = self.movable() else { return };
        let by = turn - layer.turn;
        self.edit("turn", |p| {
            if let Some(l) = p.layer_mut(layer.id) {
                l.turn = turn;
            }
            for at in p.placements.values_mut().filter_map(|m| m.get_mut(&layer.id)) {
                at.rot = (at.rot + by + 180.0).rem_euclid(360.0) - 180.0;
            }
        });
    }

    fn set_focus(&mut self, x: f32, y: f32) {
        let Some(id) = self.selected else { return };
        self.edit("focus", |p| {
            if let Some(l) = p.layer_mut(id) {
                l.focus = [x, y];
            }
            // Images arranged by hand keep their size and follow the new focus.
            let Some(layer) = p.layer(id).cloned() else { return };
            for target in p.targets() {
                let Some(mut at) = p.placements.get(&target.key).and_then(|m| m.get(&id)).copied() else { continue };
                (at.x, at.y) = p.focused(&target, &layer, at.sx, at.sy);
                p.placements.entry(target.key).or_default().insert(id, at);
            }
        });
    }

    fn place_layer(&mut self, how: i32) {
        let Some(layer) = self.movable() else { return };
        if how == 1 && self.view() != 3 && layer.kind == Kind::Art {
            // Filling is how art starts out, so forget the changes instead of storing new ones.
            return self.edit("", |p| {
                if let Some(l) = p.layer_mut(layer.id) {
                    (l.size, l.turn) = (1.0, 0.0);
                }
                p.forget(layer.id, None);
            });
        }
        self.place("", |p, target, layer, at| {
            if how == 2 {
                let centre = Layer { focus: [0.5, 0.5], ..layer.clone() };
                let (x, y) = p.focused(target, &centre, at.sx, at.sy);
                return Placement { x, y, ..at };
            }
            let s = p.fit_scale(target, layer, how == 1);
            let (x, y) = p.focused(target, layer, s, s);
            Placement { x, y, sx: s, sy: s, rot: 0.0 }
        });
    }

    /// Give every image the arrangement of the last one that was changed by hand.
    fn copy_to_all(&mut self) {
        let (Some(layer), Some(from)) = (self.movable(), self.target()) else { return };
        let (at, start) = (self.project.placement(&from, &layer), self.project.default_placement(&from, &layer));
        let (gx, gy) = (at.sx / start.sx.max(1e-6), at.sy / start.sy.max(1e-6));
        let (dx, dy) = ((at.x - start.x) / from.w as f32, (at.y - start.y) / from.h as f32);
        self.edit("", |p| {
            for target in p.targets().into_iter().filter(|t| t.key != from.key) {
                if p.is_shown(&target, &layer) {
                    let d = p.default_placement(&target, &layer);
                    let (x, y) = (d.x + dx * target.w as f32, d.y + dy * target.h as f32);
                    let copy = Placement { x, y, sx: d.sx * gx, sy: d.sy * gy, rot: at.rot };
                    p.placements.entry(target.key).or_default().insert(layer.id, copy);
                }
            }
        });
    }

    fn reset_layer(&mut self) {
        let Some(id) = self.selected else { return };
        let only = (self.view() == 3).then(|| self.slot.clone());
        self.edit("", |p| {
            if only.is_none()
                && let Some(l) = p.layer_mut(id)
            {
                (l.size, l.turn, l.focus) = (1.0, 0.0, [0.5, 0.5]);
            }
            p.forget(id, only.as_deref());
        });
    }

    fn slot_name(&self, key: &str) -> String {
        if key == LOGO_ON_HERO {
            return t!("Logo position");
        }
        match slots::find(key) {
            Some(slot) => crate::i18n::tr(slot.name),
            None => {
                let custom = self.project.custom.iter().find(|c| c.id == key);
                custom.map(|c| if c.name.trim().is_empty() { t!("Custom") } else { c.name.clone() }).unwrap_or_default()
            }
        }
    }

    fn warning(&self, target: &Target, gaps: bool) -> String {
        let state = self.project.state(&target.key);
        if !matches!(state, State::Layers | State::File) {
            return String::new();
        }
        let logo = target.slot.is_some_and(|s| s.key == "logo");
        if gaps && !logo && target.slot.is_some() {
            return t!("Has empty areas");
        }
        let soft = match state {
            State::File => self
                .project
                .ready
                .get(&target.key)
                .and_then(|a| self.store.bitmap(&self.project.id, a))
                .is_some_and(|b| b.w * 10 < target.w * 7),
            _ => self
                .project
                .layers()
                .filter(|l| l.kind == Kind::Art && self.project.is_shown(target, l))
                .any(|l| self.project.placement(target, l).sx > 1.6),
        };
        if soft && self.project.quality != Quality::Pixel { t!("Art will look soft") } else { String::new() }
    }

    fn card(&self, key: &str) -> CardItem {
        let Some(target) = self.project.target(key) else { return CardItem::default() };
        let (image, gaps) = self.thumbs.get(key).cloned().unwrap_or_default();
        let at = self.places.get(key).cloned().unwrap_or_default();
        CardItem {
            key: key.into(),
            name: self.slot_name(key).into(),
            dims: format!("{} × {}", target.w, target.h).into(),
            size: format!("{} × {}", target.w, target.h).into(),
            image,
            ratio: target.w as f32 / target.h as f32,
            state: match self.project.state(key) {
                State::Empty => 0,
                State::Reference => 1,
                State::Layers => 2,
                State::File => 3,
            },
            group: match target.slot.map(|s| s.group) {
                Some(slots::Group::Store) => 0,
                Some(slots::Group::Library) => 1,
                Some(slots::Group::Bundle) => 2,
                None if key == LOGO_ON_HERO => 4,
                None => 3,
            },
            warning: self.warning(&target, gaps).into(),
            place: match target.slot {
                Some(slot) if slot.optional && self.project.state(key) == State::Empty => {
                    t!("{}, optional", crate::i18n::tr(slot.place))
                }
                Some(slot) => crate::i18n::tr(slot.place),
                None => t!("Your own size"),
            }
            .into(),
            x: at.x,
            y: at.y,
            w: at.w,
            h: at.h,
            zones: if self.view() == 2 && self.ui().global::<St>().get_show_zones() {
                zones(&target)
            } else {
                ModelRc::default()
            },
        }
    }

    fn card_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.project.targets().into_iter().map(|t| t.key).collect();
        if !self.project.is_bundle() && self.project.state("logo") != State::Empty {
            keys.push(LOGO_ON_HERO.into());
        }
        keys
    }

    /// Lay the overview out for the current window size and zoom.
    fn arrange(&mut self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        let targets = self.project.targets();
        let part = |steam: bool| -> Vec<(&str, f32)> {
            let mine = targets.iter().filter(|t| t.slot.is_some() == steam);
            mine.map(|t| (t.key.as_str(), t.w as f32 / t.h as f32)).collect()
        };
        let bundle = self.project.is_bundle();
        let zoom = (st.get_zoom() / 100.0).clamp(0.4, 3.0);
        let page = layout::overview(self.board, zoom, bundle, &part(true), &part(false));
        let names = match bundle {
            true => [t!("Bundle"), t!("Bundle page"), t!("Custom sizes")],
            false => [t!("Store"), t!("Library"), t!("Custom sizes")],
        };
        let titles = page.titles.iter().map(|(i, x, y)| BoardTitle { text: names[*i].as_str().into(), x: *x, y: *y });
        st.set_titles(rows(titles.collect()));
        st.set_board_w(page.w);
        st.set_board_h(page.h);
        self.places = page.places.into_iter().map(|p| (p.key.clone(), p)).collect();
        if let Some(place) = self.places.get(&self.slot).filter(|_| self.view() == 2) {
            self.area = (place.w, place.h);
        }
    }

    fn show_cards(&mut self) {
        self.arrange();
        let ui = self.ui();
        let st = ui.global::<St>();
        let keys = self.card_keys();
        let ready = self.project.targets().iter().filter(|t| export::exportable(&self.project, &t.key)).count();
        st.set_ready_count(ready as i32);
        st.set_total_count(self.project.targets().len() as i32);
        let items: Vec<CardItem> = keys.iter().map(|k| self.card(k)).collect();
        let usable = |c: &&CardItem| c.group != 4 && (c.state > 1 || (c.state == 1 && self.project.include_refs));
        st.set_problem_count(items.iter().filter(usable).filter(|c| !c.warning.is_empty()).count() as i32);
        let wants_title = |t: &&Target| t.slot.is_some_and(|s| s.title.is_some()) && self.project.state(&t.key) == State::Layers;
        let titled = self.project.layers().any(|l| l.kind == Kind::Title);
        st.set_untitled(if titled { 0 } else { self.project.targets().iter().filter(wants_title).count() as i32 });
        st.set_touched(self.project.touched().len() as i32);
        // Update in place when possible, so an open menu or scroll position survives.
        let sections: Vec<(String, Vec<CardItem>)> = [t!("Store"), t!("Library"), t!("Bundle"), t!("Custom sizes")]
            .into_iter()
            .enumerate()
            .map(|(i, title)| (title, items.iter().filter(|c| c.group == i as i32).cloned().collect::<Vec<_>>()))
            .filter(|(_, cards)| !cards.is_empty())
            .collect();
        let groups = st.get_groups();
        let same =
            groups.row_count() == sections.len() && groups.iter().zip(&sections).all(|(g, (title, _))| g.title == title.as_str());
        if !(same && groups.iter().zip(&sections).all(|(g, (_, cards))| update_cards(&g.cards, cards))) {
            st.set_groups(rows(
                sections.into_iter().map(|(title, cards)| GroupItem { title: title.into(), cards: rows(cards) }).collect(),
            ));
        }
        if !update_cards(&st.get_cards(), &items) {
            st.set_cards(rows(items));
        }
        st.set_has_live(self.project.targets().iter().any(|t| self.project.state(&t.key) == State::Reference));
        st.set_include_live(self.project.include_refs);
    }

    fn show_toolbar(&self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        st.set_can_undo(!self.undo.is_empty());
        st.set_can_redo(!self.redo.is_empty());
        st.set_games(self.project.games as i32);
        st.set_quality(Quality::ALL.iter().position(|q| *q == self.project.quality).unwrap_or(0) as i32);
    }

    fn show_slot(&mut self) {
        let Some(target) = self.target() else { return };
        self.scene = Some(Scene::of(&self.project, &self.store, &target));
        let ui = self.ui();
        let st = ui.global::<St>();
        let state = if self.slot == LOGO_ON_HERO { 2 } else { self.card(&self.slot).state };
        st.set_slot(self.slot.as_str().into());
        st.set_slot_name(self.slot_name(&self.slot).into());
        st.set_slot_dims(format!("{} x {}", target.w, target.h).into());
        st.set_slot_ratio(target.w as f32 / target.h as f32);
        st.set_slot_state(state);
        st.set_slot_rule(target.slot.map(|s| crate::i18n::tr(s.rule)).unwrap_or_default().into());
        st.set_slot_tab(target.slot.map_or("", |s| s.preview).into());
        st.set_slot_custom(target.slot.is_none() && self.slot != LOGO_ON_HERO);
        st.set_slot_has_live(self.project.refs.contains_key(&self.slot));
        st.set_slot_exportable(export::exportable(&self.project, &self.slot));
        st.set_slot_warning(self.card(&self.slot).warning);
        st.set_zones(zones(&target));
        let layers = self.project.layers().filter(|l| {
            self.slot != LOGO_ON_HERO && !l.hidden && l.panel.is_none_or(|p| self.project.is_bundle() && p < self.project.games)
        });
        let layers =
            layers.map(|l| ToggleItem { id: l.id as i32, name: l.name.as_str().into(), on: self.project.is_shown(&target, l) });
        let layers: Vec<ToggleItem> = layers.collect();
        if !update(&st.get_slot_layers(), &layers, |a, b| a.id == b.id) {
            st.set_slot_layers(rows(layers));
        }
        self.show_canvas(false);
    }

    fn scale(&self) -> f32 {
        self.ui().window().scale_factor()
    }

    fn show_canvas(&mut self, quick: bool) {
        let Some(scene) = &self.scene else { return };
        let k = self.scale();
        let (w, h) = ((self.area.0 * k).round().clamp(1.0, 4096.0) as u32, (self.area.1 * k).round().clamp(1.0, 4096.0) as u32);
        let quality = if quick && self.project.quality == Quality::High { Quality::Medium } else { self.project.quality };
        let picture = scene.render(w, h, quality);
        let ui = self.ui();
        let st = ui.global::<St>();
        if self.view() == 2 {
            self.thumbs.insert(self.slot.clone(), (to_image(&picture), !picture.is_opaque()));
            let cards = st.get_cards();
            if let Some(i) = cards.iter().position(|c| c.key == self.slot.as_str()) {
                cards.set_row_data(i, self.card(&self.slot));
            }
        } else {
            st.set_canvas(to_image(&picture));
        }
        self.show_selection();
    }

    /// Start arranging a card in place. False when there is nothing to arrange.
    fn activate(&mut self, key: &str, w: f32, h: f32) -> bool {
        let ui = self.ui();
        let st = ui.global::<St>();
        if self.project.state(key) != State::Layers {
            self.scene = None;
            st.set_active("".into());
            st.set_has_selection(false);
            return false;
        }
        self.area = (w, h);
        if st.get_active() != key || self.scene.is_none() {
            self.slot = key.into();
            self.scene = self.target().map(|t| Scene::of(&self.project, &self.store, &t));
            st.set_active(key.into());
        }
        true
    }

    fn show_selection(&self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        let Some(frame) = self.frame() else {
            st.set_has_selection(false);
            return;
        };
        let k = self.ratio();
        let on_screen = |(x, y): (f32, f32)| (x / k, y / k);
        let corners = [0, 2, 4, 6].map(|i| on_screen(frame.point(HANDLES[i].0, HANDLES[i].1)));
        let (top, turn) = (on_screen(frame.point(0.0, -1.0)), on_screen(self.turn_handle(&frame)));
        let mut path = String::new();
        for (i, (x, y)) in corners.iter().enumerate() {
            path += &format!("{} {x:.1} {y:.1} ", if i == 0 { "M" } else { "L" });
        }
        path += &format!("Z M {:.1} {:.1} L {:.1} {:.1}", top.0, top.1, turn.0, turn.1);
        st.set_outline(path.into());
        let mut handles: Vec<Handle> =
            HANDLES.iter().map(|(u, v)| on_screen(frame.point(*u, *v))).map(|(x, y)| Handle { x, y }).collect();
        handles.push(Handle { x: turn.0, y: turn.1 });
        st.set_handles(rows(handles));
        st.set_has_selection(true);
    }

    /// The same image at its real sizes, for the side panel.
    fn show_real_sizes(&mut self) {
        let shown = match self.target().and_then(|t| t.slot) {
            Some(slot) if self.project.state(slot.key) != State::Empty => slot.shown,
            _ => &[],
        };
        let key = self.slot.clone();
        let items: Vec<ShownItem> = shown
            .iter()
            .filter(|(_, w, _)| *w <= 308)
            .map(|(label, w, h)| ShownItem {
                label: crate::i18n::tr(label).into(),
                dims: format!("{w} x {h}").into(),
                w: *w as f32,
                h: *h as f32,
                image: self.own_image(&key, *w, *h),
            })
            .collect();
        self.ui().global::<St>().set_shown(rows(items));
    }

    /// One of the project's images at screen size, kept until the next change.
    fn own_image(&mut self, key: &str, w: u32, h: u32) -> Image {
        let id = (key.to_string(), w, h);
        if let Some(found) = self.own.get(&id) {
            return found.clone();
        }
        let k = self.scale();
        let image = match self.project.target(key) {
            Some(target) if key == LOGO_ON_HERO || self.project.state(key) != State::Empty => {
                let scene = Scene::of(&self.project, &self.store, &target);
                let (w, h) = ((w as f32 * k).round() as u32, (h as f32 * k).round() as u32);
                if scene.is_empty() { Image::default() } else { to_image(&scene.render(w, h, self.project.quality)) }
            }
            _ => Image::default(),
        };
        self.own.insert(id, image.clone());
        image
    }

    fn tag_name(&self, id: u32) -> String {
        self.tags.iter().find(|(t, _)| *t == id).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("#{id}"))
    }

    fn show_store(&self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        let info = &self.project.store;
        st.set_price(info.price.as_str().into());
        st.set_discount(info.discount as f32);
        st.set_release(info.release.as_str().into());
        st.set_description(info.description.as_str().into());
        self.show_details();
    }

    fn show_details(&self) {
        let ui = self.ui();
        let st = ui.global::<St>();
        let info = &self.project.store;
        st.set_linked(info.app_id.map(|id| id.to_string()).unwrap_or_default().into());
        st.set_windows(info.windows);
        st.set_mac(info.mac);
        st.set_linux(info.linux);
        st.set_tags(rows(info.tags.iter().map(|id| TagItem { id: *id as i32, name: self.tag_name(*id).into() }).collect()));
        let own = self.own_row();
        st.set_own_name(own.name);
        st.set_own_tags(own.tags);
        st.set_own_price(own.price);
        st.set_own_old_price(own.old_price);
        st.set_own_discount(own.discount);
        st.set_own_review(own.review);
        st.set_own_date(own.date);
        st.set_pool(self.pool as i32);
        st.set_pool_tag(self.pool_tag.map(|id| self.tag_name(id)).unwrap_or_default().into());
    }

    fn own_row(&self) -> GameRow {
        let info = &self.project.store;
        let (price, old_price) = preview::discounted(&info.price, info.discount);
        GameRow {
            name: if self.project.name.trim().is_empty() { t!("Your game") } else { self.project.name.clone() }.into(),
            price: price.into(),
            old_price: old_price.into(),
            discount: info.discount as i32,
            tags: rows(info.tags.iter().take(6).map(|id| self.tag_name(*id).into()).collect()),
            review: info.review.as_str().into(),
            review_score: info.review_score as i32,
            date: if info.release.trim().is_empty() { t!("Coming soon") } else { info.release.clone() }.into(),
            own: true,
            windows: info.windows,
            mac: info.mac,
            linux: info.linux,
            image: Image::default(),
        }
    }

    fn game_row(&self, game: &Game) -> GameRow {
        GameRow {
            name: game.name.as_str().into(),
            price: game.price.as_str().into(),
            old_price: game.old_price.as_str().into(),
            discount: game.discount as i32,
            tags: rows(game.tags.iter().take(6).map(|id| self.tag_name(*id).into()).collect()),
            review: game.review.as_str().into(),
            review_score: game.review_score as i32,
            date: preview::game_date(game).into(),
            own: false,
            windows: game.windows,
            mac: game.mac,
            linux: game.linux,
            image: Image::default(),
        }
    }
}

impl Studio {
    pub fn new(ui: &AppWindow) -> Self {
        let store = Store::open(app::data_dir().join("studio").join("projects"));
        let core = Core {
            ui: ui.as_weak(),
            store,
            project: Project { id: store::new_id(), ..Default::default() },
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            dirty: false,
            selected: None,
            slot: "header".into(),
            area: (640.0, 300.0),
            drag: None,
            scene: None,
            thumbs: HashMap::new(),
            board: (1200.0, 700.0),
            places: HashMap::new(),
            drawing: false,
            draw_again: false,
            layer_thumbs: HashMap::new(),
            own: HashMap::new(),
            remote: HashMap::new(),
            drawn: Arc::default(),
            listed: Arc::default(),
            tags: Vec::new(),
            tag_purpose: 0,
            pool: Pool::Similar,
            pool_tag: None,
            pool_games: Vec::new(),
            pool_for: None,
            random_page: 0,
        };
        let studio = Studio {
            core: Rc::new(RefCell::new(core)),
            timers: Rc::default(),
            area: Rc::new(Cell::new((640.0, 300.0))),
            board: Rc::default(),
        };
        studio.connect(ui);
        studio.core.borrow().show_projects();
        let st = ui.global::<St>();
        st.set_view(if st.get_projects().row_count() == 0 { 1 } else { 0 });
        studio.refresh();
        studio.timers.save.start(TimerMode::Repeated, Duration::from_secs(1), {
            let core = Rc::downgrade(&studio.core);
            move || {
                if let Some(core) = core.upgrade() {
                    core.borrow_mut().save();
                }
            }
        });
        std::thread::spawn(steam::trim_cache);
        studio
    }

    pub fn close(&self) {
        self.core.borrow_mut().save();
    }

    pub fn relabel(&self) {
        self.core.borrow_mut().tags.clear();
        self.core.borrow().show_projects();
        self.core.borrow_mut().pool_for = None;
        self.refresh();
        self.load_tags();
        if self.core.borrow().view() == 4 {
            self.load_pool();
        }
    }

    /// Show the document as it is now; slower parts follow when things settle.
    fn refresh(&self) {
        {
            let mut c = self.core.borrow_mut();
            c.show_toolbar();
            c.show_layers();
            c.show_cards();
            match c.view() {
                3 => c.show_slot(),
                2 if c.scene.is_some() => {
                    let (key, (w, h)) = (c.slot.clone(), c.area);
                    c.scene = None;
                    if c.activate(&key, w, h) {
                        c.show_canvas(false);
                    }
                }
                _ => {}
            }
        }
        self.settle();
    }

    fn settle(&self) {
        // Keep an earlier appointment: a moving slider must not push the drawing back forever.
        if self.timers.settle.running() {
            return;
        }
        let studio = self.clone();
        self.timers.settle.start(TimerMode::SingleShot, Duration::from_millis(40), move || {
            studio.draw_thumbs();
            let view = studio.core.borrow().view();
            if view == 3 {
                studio.core.borrow_mut().show_real_sizes();
            }
            if view == 4 {
                studio.fill_page();
            }
        });
    }

    fn draw_thumbs(&self) {
        let mut c = self.core.borrow_mut();
        if std::mem::replace(&mut c.drawing, true) {
            c.draw_again = true;
            return;
        }
        c.draw_again = false;
        let now = c.drawn.load(Ordering::SeqCst);
        let k = c.scale();
        let scenes: Vec<(String, Scene, u32, u32)> = c
            .card_keys()
            .into_iter()
            .filter_map(|key| {
                let target = c.project.target(&key)?;
                let scene = Scene::of(&c.project, &c.store, &target);
                let h = (c.places.get(&key).map_or(0.0, |p| p.h).max(THUMB_H) * k).min(scene.h as f32);
                let w = h * scene.w as f32 / scene.h as f32;
                (!scene.is_empty()).then_some((key, scene, (w.round() as u32).max(1), (h.round() as u32).max(1)))
            })
            .collect();
        let (store, id, blank) = (c.store.clone(), c.project.id.clone(), c.project.is_blank());
        drop(c);
        let studio = self.clone();
        shell::background(
            move || {
                let next = AtomicUsize::new(0);
                let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
                let work = || {
                    let mut done = Vec::new();
                    while let Some((key, scene, w, h)) = scenes.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let image = scene.render(*w, *h, scene.quality);
                        let gaps = !image.is_opaque();
                        done.push((key.clone(), image, gaps));
                    }
                    done
                };
                let out: Vec<(String, Bitmap, bool)> = std::thread::scope(|scope| {
                    let jobs: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
                    // A failed picture is left out; the pass itself must always report back.
                    jobs.into_iter().filter_map(|job| job.join().ok()).flatten().collect()
                });
                let best =
                    ["header", "b-header", "main", "b-main", "library"].iter().find_map(|k| out.iter().find(|o| o.0 == *k));
                if let Some((_, image, _)) = best.or(out.first())
                    && !blank
                    && let Ok(png) = image.encode_png()
                {
                    let _ = app::write_atomic(&store.thumb_path(&id), &png);
                }
                (id, out)
            },
            move |(id, out)| {
                let mut c = studio.core.borrow_mut();
                c.drawing = false;
                if c.project.id == id {
                    // The card under the pointer is drawn directly and may be newer than this pass.
                    let stale = c.drag.is_some() || c.drawn.load(Ordering::SeqCst) != now;
                    let live = if stale && c.view() == 2 { c.thumbs.get(&c.slot).cloned() } else { None };
                    c.thumbs = out.iter().map(|(key, image, gaps)| (key.clone(), (to_image(image), *gaps))).collect();
                    if let Some(live) = live {
                        let key = c.slot.clone();
                        c.thumbs.insert(key, live);
                    }
                    c.show_cards();
                    if c.view() == 3 {
                        let warning = c.card(&c.slot).warning;
                        c.ui().global::<St>().set_slot_warning(warning);
                    }
                }
                let again = c.draw_again;
                drop(c);
                if again {
                    studio.draw_thumbs();
                }
            },
        );
    }

    fn edit(&self, tag: &'static str, change: impl FnOnce(&mut Project)) {
        self.core.borrow_mut().edit(tag, change);
        self.refresh();
    }

    // ---- projects ---------------------------------------------------------

    fn load(&self, project: Project) {
        {
            let mut c = self.core.borrow_mut();
            c.save();
            c.store.forget_images();
            c.store.sweep(&project);
            c.project = project;
            c.undo.clear();
            c.redo.clear();
            c.selected = None;
            c.drag = None;
            c.scene = None;
            c.ui().global::<St>().set_active("".into());
            c.thumbs.clear();
            c.layer_thumbs.clear();
            c.own.clear();
            c.pool_for = None;
            c.drawn.fetch_add(1, Ordering::SeqCst);
            let ui = c.ui();
            let st = ui.global::<St>();
            st.set_name(c.project.name.as_str().into());
            st.set_link("".into());
            c.show_store();
        }
        self.refresh();
    }

    fn open(&self, id: &str, view: i32) {
        let loaded = self.core.borrow().store.load(id);
        match loaded {
            Ok(project) => {
                self.load(project);
                self.go(view);
            }
            Err(e) => shell::toast(&self.core.borrow().ui(), format!("{e:#}"), true),
        }
    }

    fn fresh(&self) {
        self.load(Project { id: store::new_id(), ..Default::default() });
    }

    fn go(&self, view: i32) {
        let ui = self.core.borrow().ui();
        let st = ui.global::<St>();
        let blank = { self.core.borrow().project.is_blank() && !self.core.borrow().project.is_bundle() };
        let view = if view == 2 && blank { 1 } else { view };
        if view == 0 {
            self.core.borrow_mut().save();
            self.core.borrow().show_projects();
        }
        self.core.borrow_mut().cancel_drag();
        if view != 3 {
            self.core.borrow_mut().scene = None;
            st.set_active("".into());
            st.set_has_selection(false);
        }
        st.set_view(view);
        self.refresh();
        if view == 4 {
            self.load_tags();
            self.load_pool();
        }
        self.filter_soon();
    }

    fn restore(&self, path: &Path) {
        let (store, path) = (self.core.borrow().store.clone(), path.to_path_buf());
        let studio = self.clone();
        shell::background(
            move || store.restore(&path),
            move |done| match done {
                Ok(id) => studio.open(&id, 2),
                Err(e) => shell::toast(&studio.core.borrow().ui(), format!("{e:#}"), true),
            },
        );
    }

    // ---- bringing files in --------------------------------------------------

    pub fn dropped(&self, files: Vec<PathBuf>) {
        let backup = files.iter().find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(app::PROJECT_EXT)));
        if let Some(backup) = backup {
            return self.restore(backup);
        }
        let images: Vec<PathBuf> = files
            .into_iter()
            .filter(|f| f.extension().is_some_and(|e| IMAGE_TYPES.contains(&e.to_string_lossy().to_lowercase().as_str())))
            .collect();
        if images.is_empty() {
            return shell::toast(&self.core.borrow().ui(), t!("Drop PNG, JPG, WebP or BMP pictures, or a project backup."), true);
        }
        if self.core.borrow().view() == 0 {
            self.fresh();
        }
        self.add_files(images, None);
    }

    fn working(&self, text: impl Into<SharedString>) {
        self.core.borrow().ui().global::<St>().set_working(text.into());
    }

    fn add_files(&self, paths: Vec<PathBuf>, hint: Option<Kind>) {
        let (store, id) = { (self.core.borrow().store.clone(), self.core.borrow().project.id.clone()) };
        self.working(t!("Opening..."));
        let studio = self.clone();
        let count = paths.len();
        shell::background(
            move || (load_files(&store, &id, &paths, hint), id),
            move |((files, bad), id)| {
                studio.working("");
                if studio.core.borrow().project.id != id {
                    return;
                }
                let ui = studio.core.borrow().ui();
                if !bad.is_empty() {
                    shell::toast(&ui, t!("These files could not be opened: {}", bad.join(", ")), true);
                }
                if files.is_empty() {
                    return;
                }
                let aligned = hint.is_none()
                    && count > 1
                    && files.iter().all(|f| (f.w, f.h) == (files[0].w, files[0].h))
                    && files.iter().any(|f| f.clear);
                studio.edit("", |p| place_files(p, files, aligned));
                {
                    // Something is always ready to adjust after adding files.
                    let mut c = studio.core.borrow_mut();
                    if c.selected.is_none() {
                        let first = c.project.layers().next().map(|l| l.id);
                        c.selected = first;
                        c.show_layers();
                    }
                }
                let view = ui.global::<St>().get_view();
                if view < 2 {
                    studio.go(2);
                }
            },
        );
    }

    fn import_ready(&self, paths: Vec<PathBuf>) {
        let (store, id, bundle) = {
            let c = self.core.borrow();
            (c.store.clone(), c.project.id.clone(), c.project.is_bundle())
        };
        self.working(t!("Opening..."));
        let studio = self.clone();
        shell::background(
            move || {
                let mut found: Vec<(String, String)> = Vec::new();
                let mut left = Vec::new();
                for path in &paths {
                    let file = std::fs::read(path).map_err(anyhow::Error::from).and_then(|b| store.add_asset(&id, &b));
                    let name = stem(path);
                    let slot = file.as_ref().ok().and_then(|(_, b)| slots::matching(bundle, b.w, b.h));
                    match (file, slot) {
                        (Ok((asset, _)), Some(slot)) => {
                            // The two headers share one size; the name or the order tells them apart.
                            let second = found.iter().any(|(k, _)| k == slot.key) || name.to_lowercase().contains("library");
                            let key = if slot.key == "header" && second { "libraryHeader" } else { slot.key };
                            found.push((key.into(), asset));
                        }
                        _ => left.push(name),
                    }
                }
                (found, left)
            },
            move |(found, left)| {
                studio.working("");
                let ui = studio.core.borrow().ui();
                if left.is_empty() {
                    shell::toast(&ui, t!("{} finished images were matched by size.", found.len()), false);
                } else {
                    shell::toast(&ui, t!("No Steam image has the size of: {}", left.join(", ")), true);
                }
                if !found.is_empty() {
                    studio.edit("", |p| p.ready.extend(found));
                    studio.go(2);
                }
            },
        );
    }

    fn use_file(&self, key: String, path: PathBuf) {
        let bytes = std::fs::read(&path).map_err(anyhow::Error::from);
        let added = bytes.and_then(|b| {
            let c = self.core.borrow();
            c.store.add_asset(&c.project.id, &b)
        });
        match added {
            Ok((asset, image)) => {
                let target = self.core.borrow().project.target(&key);
                self.edit("", |p| {
                    p.ready.insert(key, asset);
                });
                if let Some(t) = target
                    && (image.w as f32 / image.h as f32 / (t.w as f32 / t.h as f32) - 1.0).abs() > 0.02
                {
                    shell::toast(
                        &self.core.borrow().ui(),
                        t!("This file has another shape, so its edges are cut to fit {} x {}.", t.w, t.h),
                        true,
                    );
                }
            }
            Err(e) => shell::toast(&self.core.borrow().ui(), format!("{e:#}"), true),
        }
    }

    pub fn import_link(&self, link: &str) {
        let ui = self.core.borrow().ui();
        let app_id = match steam::parse_app_id(link) {
            Ok(id) => id,
            Err(e) => return shell::toast(&ui, format!("{e:#}"), true),
        };
        let (store, id, bundle) = {
            let c = self.core.borrow();
            (c.store.clone(), c.project.id.clone(), c.project.is_bundle())
        };
        self.working(t!("Reading the Steam page..."));
        let studio = self.clone();
        shell::background(
            move || -> anyhow::Result<_> {
                let game = steam::game(app_id)?;
                let mut refs = Vec::new();
                for (key, bytes) in steam::live_images(&game, bundle) {
                    if let Ok((asset, _)) = store.add_asset(&id, &bytes) {
                        refs.push((key.to_string(), asset));
                    }
                }
                Ok((id, game, refs))
            },
            move |done| {
                studio.working("");
                let ui = studio.core.borrow().ui();
                let (id, game, refs) = match done {
                    Ok(done) => done,
                    Err(e) => return shell::toast(&ui, format!("{e:#}"), true),
                };
                if studio.core.borrow().project.id != id {
                    return;
                }
                let count = refs.len();
                studio.edit("", |p| {
                    if p.name.trim().is_empty() {
                        p.name = game.name.clone();
                    }
                    p.refs = refs.into_iter().collect();
                    let info = &mut p.store;
                    info.app_id = Some(game.app_id);
                    info.tags = game.tags.clone();
                    let price = if game.old_price.is_empty() { &game.price } else { &game.old_price };
                    info.price = price.clone();
                    info.discount = game.discount;
                    info.release = preview::game_date(&game);
                    info.description = game.description.clone();
                    (info.windows, info.mac, info.linux) = (game.windows, game.mac, game.linux);
                    info.review = game.review.clone();
                    info.review_score = game.review_score;
                });
                let name = studio.core.borrow().project.name.clone();
                ui.global::<St>().set_name(name.into());
                ui.global::<St>().set_link("".into());
                studio.core.borrow().show_store();
                shell::toast(&ui, t!("Imported {} with {} live images.", game.name, count), false);
                let view = ui.global::<St>().get_view();
                if view < 2 {
                    studio.go(2);
                } else if view == 4 {
                    studio.core.borrow_mut().pool_for = None;
                    studio.load_pool();
                }
            },
        );
    }

    fn fill_panel(&self, panel: u8, source: impl FnOnce(&Store, &str) -> anyhow::Result<Loaded> + Send + 'static) {
        let (store, id) = { (self.core.borrow().store.clone(), self.core.borrow().project.id.clone()) };
        self.working(t!("Opening..."));
        let studio = self.clone();
        shell::background(
            move || source(&store, &id),
            move |file| {
                studio.working("");
                match file {
                    Ok(file) => studio.edit("", |p| set_panel(p, panel, file)),
                    Err(e) => shell::toast(&studio.core.borrow().ui(), format!("{e:#}"), true),
                }
            },
        );
    }

    // ---- preview --------------------------------------------------------------

    fn load_tags(&self) {
        if !self.core.borrow().tags.is_empty() {
            return;
        }
        let studio = self.clone();
        shell::background(steam::tags, move |tags| {
            if let Ok(tags) = tags {
                studio.core.borrow_mut().tags = tags;
                studio.find_tags("");
                studio.core.borrow().show_details();
                if studio.core.borrow().view() == 4 {
                    studio.fill_page();
                }
            }
        });
    }

    fn find_tags(&self, text: &str) {
        let c = self.core.borrow();
        let wanted = text.trim().to_lowercase();
        let mut found: Vec<&(u32, String)> = c.tags.iter().filter(|(_, n)| n.to_lowercase().contains(&wanted)).collect();
        found.sort_by_key(|(_, n)| !n.to_lowercase().starts_with(&wanted));
        let items = found.into_iter().take(80).map(|(id, name)| TagItem { id: *id as i32, name: name.as_str().into() });
        c.ui().global::<St>().set_found_tags(rows(items.collect()));
    }

    /// Fetch the games to compare with, unless they are already here.
    fn load_pool(&self) {
        let mut c = self.core.borrow_mut();
        let ui = c.ui();
        let st = ui.global::<St>();
        let info = &c.project.store;
        let term = st.get_term().trim().to_string();
        let (tags, app_id, tag, page) = (info.tags.clone(), info.app_id, c.pool_tag, c.random_page);
        let pool = match c.pool {
            Pool::MoreLike if app_id.is_none() => Pool::Random,
            Pool::Similar if tags.is_empty() => Pool::Random,
            pool => pool,
        };
        let key = format!("{pool:?} {:?} {app_id:?} {term} {tag:?} {page}", &tags[..tags.len().min(4)]);
        if c.pool_for.as_ref() == Some(&key) {
            drop(c);
            return self.fill_page();
        }
        if (pool == Pool::Search && term.is_empty()) || (pool == Pool::Tag && tag.is_none()) {
            st.set_loading("".into());
            return;
        }
        c.pool_for = Some(key.clone());
        st.set_loading(t!("Loading games from Steam...").into());
        drop(c);
        let studio = self.clone();
        shell::background(
            move || match pool {
                // Fewer shared tags until there are enough games to fill a page.
                Pool::Similar => {
                    let mut games: Vec<Game> = Vec::new();
                    for count in (1..=tags.len().min(3)).rev() {
                        for game in steam::popular(&tags[..count], 0, 50)? {
                            if games.len() < 50 && !games.iter().any(|g| g.app_id == game.app_id) {
                                games.push(game);
                            }
                        }
                        if games.len() >= 50 {
                            break;
                        }
                    }
                    Ok(games)
                }
                Pool::MoreLike => steam::more_like(app_id.unwrap_or_default()),
                Pool::Search => steam::search(&term),
                Pool::Tag => steam::popular(&[tag.unwrap_or_default()], 0, 50),
                Pool::Random => steam::popular(&[], (store::now() as u32 / 7 + page * 613) % 1800, 50),
            },
            move |games: anyhow::Result<Vec<Game>>| {
                let mut c = studio.core.borrow_mut();
                if c.pool_for.as_ref() != Some(&key) {
                    return;
                }
                let ui = c.ui();
                let st = ui.global::<St>();
                match games {
                    Ok(mut games) => {
                        // Adult games only belong next to an adult game.
                        const ADULT: [u32; 3] = [24904, 12095, 9130];
                        let adult = c.project.store.tags.iter().any(|t| ADULT.contains(t));
                        games.retain(|g| Some(g.app_id) != app_id && (adult || !g.tags.iter().any(|t| ADULT.contains(t))));
                        st.set_loading(
                            if games.is_empty() { t!("Steam found no games for this choice.") } else { String::new() }.into(),
                        );
                        c.pool_games = games;
                    }
                    Err(e) => {
                        c.pool_for = None;
                        st.set_loading(t!("Steam could not be reached: {}", format!("{e:#}")).into());
                    }
                }
                drop(c);
                studio.fill_page();
            },
        );
    }

    /// Lay the current page out again and fetch the pictures it needs.
    fn fill_page(&self) {
        let mut c = self.core.borrow_mut();
        let ui = c.ui();
        let st = ui.global::<St>();
        let tab = st.get_tab().to_string();
        let page = preview::page(&tab);
        let ticket = c.listed.fetch_add(1, Ordering::SeqCst) + 1;
        c.show_details();
        let mut wanted: Vec<(i32, usize, String, List)> = Vec::new();
        let position = st.get_position().round().max(0.0) as usize;
        let suggest = st.get_suggest_position().round().max(0.0) as usize;
        for (which, list) in [(0, page.rows), (1, page.suggestions), (2, page.specials), (3, page.recent)] {
            let mut items = Vec::new();
            if let Some(list) = list {
                // Different lists on one page should not all start with the same game.
                let skip = if which == 2 { page.rows.map_or(0, |r| r.count) } else { 0 };
                let total = c.pool_games.len();
                let skip = if total > skip + 3 { skip } else { 0 };
                let games: Vec<Game> = c.pool_games.iter().skip(skip).take(list.count).cloned().collect();
                let at = match which {
                    1 => suggest,
                    3 => 0,
                    _ => position,
                }
                .min(games.len());
                for game in &games {
                    let mut row = c.game_row(game);
                    let url = preview::picture(game, list.slot).to_string();
                    let index = items.len() + usize::from(items.len() >= at);
                    match c.remote.get(&(url.clone(), list.w, list.h)) {
                        Some(image) => row.image = image.clone(),
                        None if !url.is_empty() => wanted.push((which, index, url, list)),
                        None => {}
                    }
                    items.push(row);
                }
                let mut own = c.own_row();
                let mut key = preview::own_key(&c.project, list.slot);
                if key == "libraryHeader" && c.project.state(&key) == State::Empty {
                    key = "header".into();
                }
                own.image = c.own_image(&key, list.w, list.h);
                items.insert(at, own);
            }
            let model = rows(items);
            match which {
                0 => st.set_rows(model),
                1 => st.set_suggestions(model),
                2 => st.set_specials(model),
                _ => st.set_recent(model),
            }
        }
        let bundle = c.project.is_bundle();
        if tab == "featured" {
            let image = c.own_image(if bundle { "b-main" } else { "main" }, 616, 353);
            st.set_featured(image);
        }
        if tab == "library" {
            let image = if bundle { Image::default() } else { c.own_image(LOGO_ON_HERO, 960, 310) };
            st.set_hero(image);
        }
        if tab == "sizes" {
            let mut table = Vec::new();
            for target in c.project.targets() {
                let Some(slot) = target.slot.filter(|s| c.project.state(s.key) != State::Empty) else { continue };
                let sizes = slot.shown.iter().map(|(label, w, h)| ShownItem {
                    label: crate::i18n::tr(label).into(),
                    dims: format!("{w} x {h}").into(),
                    w: *w as f32,
                    h: *h as f32,
                    image: c.own_image(slot.key, *w, *h),
                });
                let sizes = rows(sizes.collect());
                table.push(SizeRow {
                    name: crate::i18n::tr(slot.name).into(),
                    dims: format!("{} x {}", slot.w, slot.h).into(),
                    sizes,
                });
            }
            st.set_sizes(rows(table));
        }
        let scale = c.scale();
        let listed = c.listed.clone();
        drop(c);
        for (which, index, url, list) in wanted {
            let (listed, studio, key) = (listed.clone(), self.clone(), (url.clone(), list.w, list.h));
            let (w, h) = ((list.w as f32 * scale).round() as u32, (list.h as f32 * scale).round() as u32);
            shell::queued(
                move || {
                    if listed.load(Ordering::SeqCst) != ticket {
                        return None;
                    }
                    Bitmap::decode(&steam::fetch_image(&url).ok()?).ok().map(|b| b.covering(w, h))
                },
                move |bitmap| {
                    let Some(bitmap) = bitmap else { return };
                    let mut c = studio.core.borrow_mut();
                    let image = to_image(&bitmap);
                    if c.remote.len() > 400 {
                        c.remote.clear();
                    }
                    c.remote.insert(key, image.clone());
                    if c.listed.load(Ordering::SeqCst) != ticket {
                        return;
                    }
                    let ui = c.ui();
                    let st = ui.global::<St>();
                    let model = match which {
                        0 => st.get_rows(),
                        1 => st.get_suggestions(),
                        2 => st.get_specials(),
                        _ => st.get_recent(),
                    };
                    if let Some(mut row) = model.row_data(index) {
                        row.image = image;
                        model.set_row_data(index, row);
                    }
                    drop(c);
                    studio.filter_soon();
                },
            );
        }
        self.filter_soon();
    }

    /// The squint and grey tests work on a picture of the page, so text is included.
    fn filter_soon(&self) {
        let studio = self.clone();
        if !self.timers.filter.running() {
            self.timers.filter.start(TimerMode::SingleShot, Duration::from_millis(24), move || studio.filter());
        }
    }

    fn filter(&self) {
        let ui = self.core.borrow().ui();
        let st = ui.global::<St>();
        let (squint, grey) = (st.get_squint(), st.get_grey());
        if st.get_view() != 4 || !(squint || grey) || ui.global::<Shell>().get_mode() != 0 {
            st.set_filter_on(false);
            return;
        }
        // A dialog would end up in the picture; closing it brings us back here.
        if st.get_dialog() > 0 {
            return;
        }
        st.set_filter_on(false);
        let (shell, tip) = (ui.global::<Shell>(), ui.global::<Tip>());
        let (toast, tip_text) = (shell.get_toast(), tip.get_text());
        shell.set_toast("".into());
        tip.set_text("".into());
        // Nothing may be borrowed here: drawing the window can call back into this file.
        let shot = ui.window().take_snapshot();
        shell.set_toast(toast);
        tip.set_text(tip_text);
        let Ok(shot) = shot else { return };
        let k = ui.window().scale_factor();
        let px = |v: f32| (v * k).round().max(0.0) as usize;
        let (w, h) = (shot.width() as usize, shot.height() as usize);
        let (x, y) = (px(st.get_page_x()).min(w), px(st.get_page_y()).min(h));
        let (pw, ph) = (px(st.get_page_w()).min(w - x), px(st.get_page_h()).min(h - y));
        if pw < 8 || ph < 8 {
            return;
        }
        let bytes = shot.as_bytes();
        let mut page = Vec::with_capacity(pw * ph * 4);
        for line in y..y + ph {
            page.extend_from_slice(&bytes[(line * w + x) * 4..][..pw * 4]);
        }
        let blur = if squint { k.round().max(1.0) as usize } else { 0 };
        let (out, ow, oh) = preview::filter(&page, pw, ph, blur, grey);
        st.set_filtered(Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&out, ow as u32, oh as u32)));
        st.set_filter_on(true);
    }

    // ---- saving files -----------------------------------------------------------

    fn save_png(&self, key: String) {
        let c = self.core.borrow();
        let Some(target) = c.project.target(&key) else { return };
        let dialog = shell::dialog(&c.ui()).add_filter("PNG", &["png"]).set_file_name(export::file_name(&c.project, &target));
        let (project, store) = (c.project.clone(), c.store.clone());
        drop(c);
        let studio = self.clone();
        shell::spawn(async move {
            let Some(file) = dialog.save_file().await else { return };
            let path = with_extension(file.path(), "png");
            studio.working(t!("Saving..."));
            shell::background(
                move || export::png(&project, &store, &target).and_then(|bytes| Ok(app::write_atomic(&path, &bytes)?)),
                move |done| studio.saved(done.map(|()| t!("Saved."))),
            );
        });
    }

    fn save_zip(&self) {
        let c = self.core.borrow();
        let name = format!("{}_steam_images.zip", export::file_stem(&c.project.name));
        let dialog = shell::dialog(&c.ui()).add_filter("ZIP", &["zip"]).set_file_name(name);
        let (project, store) = (c.project.clone(), c.store.clone());
        drop(c);
        let studio = self.clone();
        shell::spawn(async move {
            let Some(file) = dialog.save_file().await else { return };
            studio.export_zip(project, store, with_extension(file.path(), "zip"));
        });
    }

    fn export_zip(&self, project: Project, store: Store, path: PathBuf) {
        self.working(t!("Saving..."));
        let weak = self.core.borrow().ui.clone();
        let studio = self.clone();
        shell::background(
            move || {
                export::zip(&project, &store, &path, |done, total| {
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.global::<St>().set_working(t!("Saving {} of {}...", done + 1, total).into())
                    });
                })
            },
            move |done| studio.saved(done.map(|count| t!("Saved {} images.", count))),
        );
    }

    fn backup(&self, id: &str) {
        let c = self.core.borrow();
        let project = if c.project.id == id { Ok(c.project.clone()) } else { c.store.load(id) };
        let Ok(project) = project else { return };
        let name = format!("{}.{}", export::file_stem(&project.name), app::PROJECT_EXT);
        let dialog = shell::dialog(&c.ui()).add_filter(app::NAME, &[app::PROJECT_EXT]).set_file_name(name);
        let store = c.store.clone();
        drop(c);
        let studio = self.clone();
        shell::spawn(async move {
            let Some(file) = dialog.save_file().await else { return };
            let path = with_extension(file.path(), app::PROJECT_EXT);
            shell::background(
                move || store.backup(&project, &path),
                move |done| studio.saved(done.map(|()| t!("Backup saved."))),
            );
        });
    }

    fn saved(&self, result: anyhow::Result<String>) {
        self.working("");
        let ui = self.core.borrow().ui();
        match result {
            Ok(text) => shell::toast(&ui, text, false),
            Err(e) => shell::toast(&ui, format!("{e:#}"), true),
        }
    }

    // ---- wiring ---------------------------------------------------------------------

    fn connect(&self, ui: &AppWindow) {
        let st = ui.global::<St>();

        macro_rules! on {
            ($method:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {
                st.$method({
                    let $s = self.clone();
                    move |$($arg),*| { $body; }
                });
            };
        }

        on!(on_open_project, |s, id| s.open(&id, 2));
        on!(on_preview_project, |s, id| s.open(&id, 4));
        on!(on_new_project, |s| {
            s.fresh();
            s.go(1)
        });
        on!(on_duplicate_project, |s, id| {
            let done = s.core.borrow().store.duplicate(&id);
            if let Err(e) = done {
                shell::toast(&s.core.borrow().ui(), format!("{e:#}"), true);
            }
            s.core.borrow().show_projects()
        });
        on!(on_backup_project, |s, id| s.backup(&id));
        on!(on_ask_delete, |s, id, name| {
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            st.set_pending_id(id);
            st.set_pending_name(name);
            st.set_dialog(4)
        });
        on!(on_delete_project, |s, id| {
            if s.core.borrow().project.id == id.as_str() {
                s.core.borrow_mut().dirty = false;
                s.fresh();
            }
            let done = s.core.borrow().store.delete(&id);
            if let Err(e) = done {
                shell::toast(&s.core.borrow().ui(), format!("{e:#}"), true);
            }
            s.core.borrow().show_projects()
        });
        on!(on_go_projects, |s| s.go(0));
        on!(on_go, |s, view| s.go(view));
        on!(on_rename, |s, name| {
            let mut c = s.core.borrow_mut();
            c.project.name = name.into();
            c.project.modified = store::now();
            c.dirty = true;
            c.show_details();
            drop(c);
            s.settle()
        });

        on!(on_add_layers, |s| s.pick_images(None));
        on!(on_add_title, |s| s.pick_images(Some(Kind::Title)));
        on!(on_add_art, |s| s.pick_images(Some(Kind::Art)));
        on!(on_import_ready, |s| {
            let dialog = s.image_dialog();
            let s = s.clone();
            shell::spawn(async move {
                if let Some(files) = dialog.pick_files().await {
                    s.import_ready(files.iter().map(|f| f.path().to_path_buf()).collect());
                }
            })
        });
        on!(on_open_backup, |s| {
            let dialog = shell::dialog(&s.core.borrow().ui()).add_filter(app::NAME, &[app::PROJECT_EXT]);
            let s = s.clone();
            shell::spawn(async move {
                if let Some(file) = dialog.pick_file().await {
                    s.restore(file.path());
                }
            })
        });
        on!(on_import_link, |s, link| s.import_link(&link));
        on!(on_set_games, |s, count| {
            s.edit("", |p| p.games = count.clamp(1, 6) as u8);
            let gone = { s.core.borrow().project.targets().iter().all(|t| t.key != s.core.borrow().slot) };
            if gone {
                s.core.borrow_mut().slot = if count > 1 { "b-header" } else { "header" }.into();
                if s.core.borrow().view() == 3 {
                    s.go(2);
                }
            }
        });
        on!(on_fill_panel, |s, panel| {
            let dialog = s.image_dialog();
            let s = s.clone();
            shell::spawn(async move {
                if let Some(file) = dialog.pick_file().await {
                    let path = file.path().to_path_buf();
                    s.fill_panel(panel as u8, move |store, id| load_file(store, id, &path, Some(Kind::Art), false));
                }
            })
        });
        on!(on_fill_panel_link, |s, panel, link| match steam::parse_app_id(&link) {
            Err(e) => shell::toast(&s.core.borrow().ui(), format!("{e:#}"), true),
            Ok(app_id) => s.fill_panel(panel as u8, move |store, id| {
                let game = steam::game(app_id)?;
                // The hero is the one image that never has text on it.
                let url = [&game.hero, &game.main, &game.header].into_iter().find(|u| !u.is_empty()).cloned().unwrap_or_default();
                let (asset, image) = store.add_asset(id, &steam::fetch_image(&url)?)?;
                Ok(Loaded { asset, name: game.name, w: image.w, h: image.h, kind: Kind::Art, clear: false })
            }),
        });
        on!(on_undo, |s| {
            s.core.borrow_mut().step(true);
            s.after_step()
        });
        on!(on_redo, |s| {
            s.core.borrow_mut().step(false);
            s.after_step()
        });
        on!(on_set_quality, |s, i| s.edit("", |p| p.quality = Quality::ALL[(i as usize).min(3)]));
        on!(on_add_custom, |s, w, h, name| {
            let ui = s.core.borrow().ui();
            let size = |t: SharedString| t.trim().parse::<u32>().ok().filter(|v| (1..=8192).contains(v));
            match (size(w), size(h)) {
                (Some(w), Some(h)) => {
                    let id = format!("custom-{}", store::new_id());
                    s.edit("", |p| p.custom.push(Custom { id: id.clone(), name: name.trim().into(), w, h }));
                    ui.global::<St>().set_dialog(0);
                    s.open_slot(&id)
                }
                _ => shell::toast(&ui, t!("Width and height must be between 1 and 8192."), true),
            }
        });
        on!(on_remove_custom, |s| {
            let key = s.core.borrow().slot.clone();
            s.edit("", |p| {
                p.custom.retain(|c| c.id != key);
                p.placements.remove(&key);
                p.shown.remove(&key);
                p.ready.remove(&key);
            });
            s.core.borrow_mut().slot = "header".into();
            s.go(2)
        });
        on!(on_replace_all_live, |s| s.edit("", |p| {
            let keys: Vec<String> = p.refs.keys().cloned().collect();
            p.replaced.extend(keys);
        }));

        on!(on_add_folder, |s| s.edit("", |p| {
            let id = p.new_id();
            p.nodes.insert(0, Node::Folder(Folder { id, name: t!("Folder"), closed: false, hidden: false }));
        }));
        on!(on_select_layer, |s, id| {
            s.core.borrow_mut().selected = Some(id as u32);
            s.core.borrow_mut().show_layers();
            s.core.borrow().show_selection()
        });
        on!(on_toggle_layer, |s, id| s.edit("", |p| match p.nodes.iter_mut().find(|n| n.id() == id as u32) {
            Some(Node::Folder(f)) => f.hidden = !f.hidden,
            Some(Node::Layer(l)) => l.hidden = !l.hidden,
            None => {}
        }));
        on!(on_toggle_folder, |s, id| s.edit("fold", |p| {
            if let Some(Node::Folder(f)) = p.nodes.iter_mut().find(|n| n.id() == id as u32) {
                f.closed = !f.closed;
            }
        }));
        // Changes to the selected layer that need nothing more than a fresh picture.
        macro_rules! layer {
            ($method:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {
                on!($method, |s $(, $arg)*| {
                    {
                        let mut $c = s.core.borrow_mut();
                        $body;
                    }
                    s.refresh()
                });
            };
        }
        layer!(on_set_kind, |c, kind| {
            let kind = [Kind::Art, Kind::Title, Kind::Character][(kind as usize).min(2)];
            c.change_layer("", |l| l.kind = kind)
        });
        layer!(on_set_opacity, |c, opacity| c.change_layer("opacity", |l| l.opacity = opacity.clamp(0.0, 1.0)));
        // The knob is logarithmic: the middle is 100%, the ends a quarter and four times that.
        layer!(on_set_size, |c, knob| c.set_size(if knob.abs() < 0.03 { 1.0 } else { 4f32.powf(knob) }));
        layer!(on_set_turn, |c, turn| c.set_turn(turn));
        layer!(on_set_focus, |c, x, y| c.set_focus(x, y));
        layer!(on_place_layer, |c, how| c.place_layer(how));
        layer!(on_copy_to_all, |c| c.copy_to_all());
        layer!(on_reset_layer, |c| c.reset_layer());
        layer!(on_layer_edge, |c, front| if let Some(id) = c.selected {
            c.edit("", |p| p.to_edge(id, front))
        });
        layer!(on_duplicate_layer, |c, id| {
            let mut copy = None;
            c.edit("", |p| copy = p.duplicate(id as u32));
            c.selected = copy.or(c.selected)
        });
        on!(on_set_flag, |s, which, on| {
            let id = s.core.borrow().selected;
            s.edit("", |p| match p.nodes.iter_mut().find(|n| Some(n.id()) == id) {
                Some(Node::Folder(f)) if which == 1 => f.hidden = on,
                Some(Node::Layer(l)) => match which {
                    0 => l.locked = on,
                    1 => l.hidden = on,
                    2 => l.flip = on,
                    _ => l.sharp = on,
                },
                _ => {}
            })
        });
        on!(on_undo_touched, |s| s.edit("", |p| {
            for key in p.touched() {
                p.placements.remove(&key);
                p.shown.remove(&key);
            }
        }));
        on!(on_zoomed, |s| {
            s.core.borrow_mut().show_cards();
            s.core.borrow_mut().show_canvas(true);
            s.settle()
        });
        on!(on_board_area, |s, w, h| {
            // Arrives during layout, like the canvas size.
            s.board.set((w, h));
            let timers = s.timers.clone();
            let s = s.clone();
            timers.board.start(TimerMode::SingleShot, Duration::ZERO, move || {
                let mut c = s.core.borrow_mut();
                c.board = s.board.get();
                c.show_cards();
                if c.view() == 2 {
                    c.show_canvas(true);
                }
                drop(c);
                s.settle();
            })
        });
        on!(on_card_pointer, |s, key, kind, x, y, w, h, ctrl, alt, shift| {
            let mut c = s.core.borrow_mut();
            if kind == 0 {
                if !c.activate(&key, w, h) {
                    return;
                }
            } else if c.ui().global::<St>().get_active() != key || c.scene.is_none() {
                return;
            }
            c.pointer(kind, x, y, ctrl, alt, shift);
            if kind >= 2 {
                c.show_toolbar();
                c.show_cards();
                c.show_layer();
                drop(c);
                s.settle();
            }
        });
        on!(on_remove_layer, |s, id| {
            let id = if id < 0 { s.core.borrow().selected } else { Some(id as u32) };
            let Some(id) = id.filter(|_| s.core.borrow().slot != LOGO_ON_HERO || s.core.borrow().view() != 3) else { return };
            // Deleting an empty folder or a folder's title keeps the layers; deleting twice removes them too.
            let folder = s.core.borrow().project.folder(id).is_some();
            s.edit("", |p| if folder { p.dissolve(id) } else { p.remove(id) })
        });
        on!(on_move_row, |s, from, to| {
            let ui = s.core.borrow().ui();
            let shown = ui.global::<St>().get_layers();
            let id = |i: i32| shown.row_data(i as usize).map(|r| r.id as u32);
            let place = |p: &Project, id: Option<u32>| id.and_then(|id| p.nodes.iter().position(|n| n.id() == id));
            let (a, b) = (id(from), id(to));
            s.edit("", |p| {
                let end = p.nodes.len();
                if let Some(from) = place(p, a) {
                    let to = place(p, b).unwrap_or(end);
                    p.reorder(from, to);
                }
            })
        });
        on!(on_move_out, |s, id| s.edit("", |p| p.move_out(id as u32)));
        on!(on_rename_layer, |s, id, name| {
            let name = name.trim().to_string();
            if !name.is_empty() {
                s.edit("name", |p| match p.nodes.iter_mut().find(|n| n.id() == id as u32) {
                    Some(Node::Folder(f)) => f.name = name,
                    Some(Node::Layer(l)) => l.name = name,
                    None => {}
                })
            }
        });

        on!(on_open_slot, |s, key| s.open_slot(&key));
        on!(on_use_file, |s, key| {
            let dialog = s.image_dialog();
            let s = s.clone();
            shell::spawn(async move {
                if let Some(file) = dialog.pick_file().await {
                    s.use_file(key.into(), file.path().to_path_buf());
                }
            })
        });
        on!(on_drop_file, |s, key| s.edit("", |p| {
            p.ready.remove(key.as_str());
        }));
        on!(on_replace_live, |s, key| {
            s.edit("", |p| {
                p.replaced.insert(key.to_string());
            });
            let c = s.core.borrow();
            if c.project.state(&key) == State::Reference {
                shell::toast(&c.ui(), t!("Add a layer first; until then the live image stays."), true);
            }
        });
        on!(on_show_live, |s, key| s.edit("", |p| {
            p.replaced.remove(key.as_str());
        }));
        on!(on_save_png, |s, key| s.save_png(key.into()));
        on!(on_reset_placement, |s| {
            let key = s.core.borrow().slot.clone();
            s.edit("", |p| {
                if key == LOGO_ON_HERO {
                    p.logo_pos = None;
                } else {
                    p.placements.remove(&key);
                    p.shown.remove(&key);
                }
            })
        });
        on!(on_pin_logo, |s, place| {
            let pin = {
                let c = s.core.borrow();
                let logo = c.scene.as_ref().and_then(|s| s.items.iter().find(|i| i.id == LOGO_ITEM));
                logo.map(|item| pin_logo(place as usize, &item.image, item.at.sx))
            };
            if pin.is_some() {
                s.edit("", |p| p.logo_pos = pin)
            }
        });
        on!(on_toggle_slot_layer, |s, id, on| {
            let key = s.core.borrow().slot.clone();
            s.edit("", |p| {
                p.shown.entry(key).or_default().insert(id as u32, on);
            })
        });
        on!(on_canvas_area, |s, w, h| {
            // This can arrive while the window is being laid out, so it is handled a moment later.
            s.area.set((w, h));
            let timers = s.timers.clone();
            let s = s.clone();
            timers.area.start(TimerMode::SingleShot, Duration::ZERO, move || {
                let mut c = s.core.borrow_mut();
                c.area = s.area.get();
                c.show_canvas(false);
            })
        });
        on!(on_pointer, |s, kind, x, y, ctrl, alt, shift| {
            s.core.borrow_mut().pointer(kind, x, y, ctrl, alt, shift);
            if kind >= 2 {
                s.core.borrow().show_toolbar();
                s.core.borrow_mut().show_layer();
                s.settle();
            }
        });
        on!(on_wheel, |s, delta, shift| {
            if s.core.borrow().drag.is_some() {
                return;
            }
            if shift {
                let turn = delta * 0.05;
                s.core.borrow_mut().adjust("turn", |frame, at| {
                    let (sin, cos) = turn.to_radians().sin_cos();
                    let (dx, dy) = (at.x - frame.x, at.y - frame.y);
                    let rot = (at.rot + turn + 180.0).rem_euclid(360.0) - 180.0;
                    Placement { x: frame.x + dx * cos - dy * sin, y: frame.y + dx * sin + dy * cos, rot, ..*at }
                });
            } else {
                let grow = (delta * 0.0011).clamp(-0.5, 0.5).exp();
                s.core.borrow_mut().adjust("grow", |frame, at| Placement {
                    x: frame.x + (at.x - frame.x) * grow,
                    y: frame.y + (at.y - frame.y) * grow,
                    sx: (at.sx * grow).clamp(0.001, 200.0),
                    sy: (at.sy * grow).clamp(0.001, 200.0),
                    rot: at.rot,
                });
            }
            s.core.borrow().show_toolbar();
            s.core.borrow_mut().show_layer();
            s.settle()
        });
        on!(on_nudge, |s, dx, dy, big| {
            let step = { s.core.borrow().ratio().max(1.0) * if big { 10.0 } else { 1.0 } };
            s.core.borrow_mut().adjust("nudge", |_, at| Placement {
                x: at.x + dx as f32 * step,
                y: at.y + dy as f32 * step,
                ..*at
            });
            s.core.borrow().show_toolbar();
            s.core.borrow_mut().show_layer();
            s.settle()
        });
        on!(on_escape, |s| {
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            let cancelled = s.core.borrow_mut().cancel_drag();
            if cancelled {
                s.refresh();
            } else if st.get_dialog() > 0 {
                st.set_dialog(0);
            } else if st.get_fullscreen() {
                st.invoke_toggle_fullscreen();
            } else if s.core.borrow().selected.is_some() {
                s.core.borrow_mut().selected = None;
                s.core.borrow_mut().show_layers();
                s.core.borrow().show_selection();
            }
        });
        st.on_open_rules(|| drop(open::that_detached(slots::RULES_URL)));
        st.on_open_templates(|| drop(open::that_detached(slots::TEMPLATES_URL)));
        st.on_open_steamworks(|| drop(open::that_detached("https://partner.steamgames.com/apps")));

        on!(on_set_tab, |s, tab| {
            s.core.borrow().ui().global::<St>().set_tab(tab);
            s.fill_page()
        });
        on!(on_set_pool, |s, pool| {
            s.core.borrow_mut().pool = Pool::from_index(pool);
            s.core.borrow().show_details();
            s.load_pool()
        });
        on!(on_refresh_pool, |s| {
            s.core.borrow_mut().random_page += 1;
            s.load_pool()
        });
        on!(on_position_changed, |s| s.fill_page());
        on!(on_set_filter, |s, which, on| {
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            if which == 0 {
                st.set_squint(on)
            } else {
                st.set_grey(on)
            }
            s.filter_soon()
        });
        on!(on_scrolled, |s| s.filter_soon());
        on!(on_toggle_fullscreen, |s| {
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            let on = !st.get_fullscreen();
            st.set_fullscreen(on);
            ui.window().set_fullscreen(on);
            s.filter_soon()
        });
        on!(on_open_tags, |s, purpose| {
            s.core.borrow_mut().tag_purpose = purpose;
            s.load_tags();
            s.find_tags("");
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            st.set_tag_filter("".into());
            st.set_dialog(3)
        });
        on!(on_filter_tags, |s, text| s.find_tags(&text));
        on!(on_pick_tag, |s, id| {
            s.core.borrow().ui().global::<St>().set_dialog(0);
            let id = id as u32;
            let purpose = s.core.borrow().tag_purpose;
            if purpose == 1 {
                s.core.borrow_mut().pool_tag = Some(id);
                s.core.borrow().show_details();
                s.load_pool()
            } else {
                s.edit_tags(|tags| {
                    if !tags.contains(&id) {
                        tags.push(id)
                    }
                })
            }
        });
        on!(on_move_tag, |s, from, to| s.edit_tags(|tags| {
            if (from as usize) < tags.len() && (to as usize) < tags.len() {
                let tag = tags.remove(from as usize);
                tags.insert(to as usize, tag);
            }
        }));
        on!(on_remove_tag, |s, i| s.edit_tags(|tags| if (i as usize) < tags.len() {
            let _ = tags.remove(i as usize);
        }));
        on!(on_store_edited, |s| {
            let ui = s.core.borrow().ui();
            let st = ui.global::<St>();
            let (price, discount, release, description) =
                (st.get_price(), st.get_discount(), st.get_release(), st.get_description());
            s.core.borrow_mut().edit("store", |p| {
                p.store.price = price.into();
                p.store.discount = discount.round() as u32;
                p.store.release = release.into();
                p.store.description = description.into();
            });
            s.settle()
        });
        on!(on_set_platform, |s, which, on| {
            s.core.borrow_mut().edit("", |p| match which {
                0 => p.store.windows = on,
                1 => p.store.mac = on,
                _ => p.store.linux = on,
            });
            s.core.borrow().show_details();
            s.fill_page()
        });

        on!(on_set_include_live, |s, on| s.edit("", |p| p.include_refs = on));
        on!(on_save_zip, |s| s.save_zip());
        on!(on_save_backup, |s| {
            let id = s.core.borrow().project.id.clone();
            s.backup(&id)
        });
    }

    fn after_step(&self) {
        self.core.borrow().show_store();
        self.refresh();
        if self.core.borrow().view() == 3 && self.core.borrow().target().is_none() {
            self.core.borrow_mut().slot = "header".into();
            self.go(2);
        }
    }

    fn edit_tags(&self, change: impl FnOnce(&mut Vec<u32>)) {
        self.core.borrow_mut().edit("", |p| change(&mut p.store.tags));
        self.core.borrow().show_details();
        self.load_pool();
    }

    pub fn open_slot(&self, key: &str) {
        {
            let mut c = self.core.borrow_mut();
            if c.project.target(key).is_none() {
                return;
            }
            c.slot = key.into();
            c.drag = None;
            let ui = c.ui();
            ui.global::<St>().set_active("".into());
            ui.global::<St>().set_view(3);
        }
        self.refresh();
    }

    fn image_dialog(&self) -> rfd::AsyncFileDialog {
        shell::dialog(&self.core.borrow().ui()).add_filter(t!("Pictures"), IMAGE_TYPES)
    }

    fn pick_images(&self, hint: Option<Kind>) {
        let dialog = self.image_dialog();
        let studio = self.clone();
        shell::spawn(async move {
            if let Some(files) = dialog.pick_files().await {
                studio.add_files(files.iter().map(|f| f.path().to_path_buf()).collect(), hint);
            }
        });
    }
}

fn with_extension(path: &Path, extension: &str) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
        return path.to_path_buf();
    }
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{extension}"));
    name.into()
}

/// Titles go to the front, art goes behind them.
fn place_files(p: &mut Project, files: Vec<Loaded>, aligned: bool) {
    let folder = aligned.then(|| {
        let id = p.new_id();
        Folder { id, name: t!("Layers"), closed: false, hidden: false }
    });
    let inside = folder.as_ref().map(|f| f.id);
    let mut titles = Vec::new();
    let mut art = Vec::new();
    for file in files {
        let id = p.new_id();
        let layer = Layer {
            id,
            name: file.name,
            asset: file.asset,
            w: file.w,
            h: file.h,
            kind: file.kind,
            folder: inside,
            aligned,
            ..Default::default()
        };
        // Within a set, solid layers belong at the back whatever their names are.
        let back = if aligned { !file.clear } else { file.kind == Kind::Art };
        if back { art.push(Node::Layer(layer)) } else { titles.push(Node::Layer(layer)) }
    }
    if let Some(folder) = folder {
        let nodes = std::iter::once(Node::Folder(folder)).chain(titles).chain(art);
        p.nodes.splice(0..0, nodes);
        return;
    }
    let behind = p
        .nodes
        .iter()
        .position(|n| matches!(n, Node::Layer(l) if l.kind == Kind::Art && l.folder.is_none()))
        .unwrap_or(p.nodes.len());
    p.nodes.splice(behind..behind, art);
    p.nodes.splice(0..0, titles);
}

/// Put a game's art into its bundle panel. Later panels lie in front, which keeps the seams clean.
fn set_panel(p: &mut Project, panel: u8, file: Loaded) {
    let old = p.layers().find(|l| l.panel == Some(panel)).map(|l| l.id);
    if let Some(old) = old {
        p.remove(old);
    }
    let id = p.new_id();
    let layer = Layer {
        id,
        name: file.name,
        asset: file.asset,
        w: file.w,
        h: file.h,
        kind: Kind::Art,
        panel: Some(panel),
        ..Default::default()
    };
    let at = p.nodes.iter().position(|n| {
        matches!(n, Node::Layer(l) if l.folder.is_none() && match l.panel {
            Some(other) => other < panel,
            None => l.kind == Kind::Art,
        })
    });
    p.nodes.insert(at.unwrap_or(p.nodes.len()), Node::Layer(layer));
}

#[cfg(debug_assertions)]
impl Studio {
    /// Steps for the snapshot runner that need more than a click.
    pub fn debug(&self, command: &str, argument: &str) -> bool {
        let numbers: Vec<f32> = argument.split(',').filter_map(|n| n.parse().ok()).collect();
        match command {
            "add" => self.add_files(argument.split(',').map(PathBuf::from).collect(), None),
            "ready" => self.import_ready(argument.split(',').map(PathBuf::from).collect()),
            "import" => self.import_link(argument),
            "slot" => self.open_slot(argument),
            "zip" => {
                let (project, store) = { (self.core.borrow().project.clone(), self.core.borrow().store.clone()) };
                self.export_zip(project, store, argument.into());
            }
            "drag" => {
                let mut c = self.core.borrow_mut();
                c.pointer(0, numbers[0], numbers[1], false, false, false);
                c.pointer(1, (numbers[0] + numbers[2]) / 2.0, (numbers[1] + numbers[3]) / 2.0, false, false, false);
                c.pointer(1, numbers[2], numbers[3], false, false, false);
                if numbers.len() < 5 {
                    c.pointer(2, numbers[2], numbers[3], false, false, false);
                }
                drop(c);
                self.settle();
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, kind: Kind, clear: bool) -> Loaded {
        Loaded { asset: format!("{name}.png"), name: name.into(), w: 100, h: 50, kind, clear }
    }

    fn names(p: &Project) -> Vec<&str> {
        p.layers().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn titles_in_front_of_art() {
        let mut p = Project::default();
        place_files(&mut p, vec![file("back", Kind::Art, false), file("logo", Kind::Title, true)], false);
        place_files(&mut p, vec![file("hero", Kind::Art, false)], false);
        assert_eq!(names(&p), ["logo", "hero", "back"]);
    }

    #[test]
    fn aligned_sets_get_a_folder() {
        let mut p = Project::default();
        place_files(
            &mut p,
            vec![file("sky", Kind::Art, false), file("logo", Kind::Title, true), file("tree", Kind::Art, true)],
            true,
        );
        assert_eq!(names(&p), ["logo", "tree", "sky"]);
        let folder = p.nodes[0].id();
        assert!(p.layers().all(|l| l.folder == Some(folder) && l.aligned));
        // All of them start in the same place, the title included.
        let target = p.target("header").unwrap();
        let spots: Vec<Placement> = p.layers().map(|l| p.placement(&target, l)).collect();
        assert!(spots.windows(2).all(|w| w[0] == w[1]));
    }

    #[test]
    fn later_panels_lie_in_front() {
        let mut p = Project { games: 3, ..Default::default() };
        for panel in [1, 0, 2, 0] {
            set_panel(&mut p, panel, file(&panel.to_string(), Kind::Art, false));
        }
        assert_eq!(names(&p), ["2", "1", "0"]);
    }

    #[test]
    fn frame_round_trip() {
        let f = Frame { x: 40.0, y: 20.0, hw: 30.0, hh: 10.0, rot: 30.0 };
        let (x, y) = f.point(1.0, -1.0);
        let (u, v) = f.local(x, y);
        assert!((u - 30.0).abs() < 0.01 && (v + 10.0).abs() < 0.01);
    }

    #[test]
    fn extensions() {
        assert_eq!(with_extension(Path::new("a/b.PNG"), "png"), Path::new("a/b.PNG"));
        assert_eq!(with_extension(Path::new("a/v1.2"), "zip"), Path::new("a/v1.2.zip"));
    }
}
