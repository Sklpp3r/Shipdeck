//! The document: layers, where each one sits in each image, and store details.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::render::Quality;
use super::slots::{self, LOGO_ON_HERO, Slot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Art,
    Title,
    /// A cut-out figure: shown whole instead of filling the image.
    Character,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
    pub id: u32,
    pub name: String,
    pub asset: String,
    pub w: u32,
    pub h: u32,
    pub kind: Kind,
    #[serde(default)]
    pub folder: Option<u32>,
    /// Part of a set that shares one canvas, so all of them start in the same place.
    #[serde(default)]
    pub aligned: bool,
    /// Bundle mode: this layer belongs to game N and is cut to its panel.
    #[serde(default)]
    pub panel: Option<u8>,
    #[serde(default)]
    pub hidden: bool,
    pub locked: bool,
    /// The spot every image should keep in view, as fractions of the layer.
    pub focus: [f32; 2],
    /// Size and rotation shared by every image that was not changed on its own.
    pub size: f32,
    pub turn: f32,
    pub opacity: f32,
    pub flip: bool,
    /// Scale this layer without smoothing.
    pub sharp: bool,
}

impl Default for Layer {
    fn default() -> Self {
        Layer {
            id: 0,
            name: String::new(),
            asset: String::new(),
            w: 1,
            h: 1,
            kind: Kind::Art,
            folder: None,
            aligned: false,
            panel: None,
            hidden: false,
            locked: false,
            focus: [0.5, 0.5],
            size: 1.0,
            turn: 0.0,
            opacity: 1.0,
            flip: false,
            sharp: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub hidden: bool,
}

/// Front to back. A folder is directly followed by its layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Folder(Folder),
    Layer(Layer),
}

impl Node {
    pub fn id(&self) -> u32 {
        match self {
            Node::Folder(f) => f.id,
            Node::Layer(l) => l.id,
        }
    }
}

/// Centre, scale (output pixels per source pixel) and rotation in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub sx: f32,
    pub sy: f32,
    pub rot: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Custom {
    pub id: String,
    pub name: String,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreInfo {
    pub app_id: Option<u32>,
    pub tags: Vec<u32>,
    pub price: String,
    pub discount: u32,
    pub release: String,
    pub description: String,
    pub windows: bool,
    pub mac: bool,
    pub linux: bool,
    pub review: String,
    pub review_score: u32,
}

impl Default for StoreInfo {
    fn default() -> Self {
        StoreInfo {
            app_id: None,
            tags: Vec::new(),
            price: "$14.99".into(),
            discount: 0,
            release: String::new(),
            description: String::new(),
            windows: true,
            mac: false,
            linux: false,
            review: String::new(),
            review_score: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub format: u32,
    pub id: String,
    pub name: String,
    /// Seconds since 1970.
    pub modified: u64,
    /// 1 for a single game, 2 to 6 for a bundle.
    pub games: u8,
    pub quality: Quality,
    pub nodes: Vec<Node>,
    pub next_id: u32,
    pub placements: BTreeMap<String, BTreeMap<u32, Placement>>,
    /// Layers switched on or off for one image only.
    pub shown: BTreeMap<String, BTreeMap<u32, bool>>,
    /// Finished files used instead of the layers.
    pub ready: BTreeMap<String, String>,
    /// Images that are live on Steam now.
    pub refs: BTreeMap<String, String>,
    /// Slots where the layers replace the live image.
    pub replaced: BTreeSet<String>,
    pub custom: Vec<Custom>,
    pub logo_pos: Option<Placement>,
    pub store: StoreInfo,
    pub include_refs: bool,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            format: 1,
            id: String::new(),
            name: String::new(),
            modified: 0,
            games: 1,
            quality: Quality::High,
            nodes: Vec::new(),
            next_id: 1,
            placements: BTreeMap::new(),
            shown: BTreeMap::new(),
            ready: BTreeMap::new(),
            refs: BTreeMap::new(),
            replaced: BTreeSet::new(),
            custom: Vec::new(),
            logo_pos: None,
            store: StoreInfo::default(),
            include_refs: false,
        }
    }
}

/// Size and rules of any image the project can produce.
#[derive(Debug, Clone)]
pub struct Target {
    pub key: String,
    pub w: u32,
    pub h: u32,
    pub slot: Option<&'static Slot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Empty,
    Reference,
    Layers,
    File,
}

impl Project {
    pub fn is_bundle(&self) -> bool {
        self.games > 1
    }

    pub fn is_blank(&self) -> bool {
        self.nodes.is_empty() && self.ready.is_empty() && self.refs.is_empty()
    }

    pub fn target(&self, key: &str) -> Option<Target> {
        if let Some(slot) = slots::find(key) {
            return Some(Target { key: key.into(), w: slot.w, h: slot.h, slot: Some(slot) });
        }
        if key == LOGO_ON_HERO {
            return Some(Target { key: key.into(), w: 3840, h: 1240, slot: None });
        }
        self.custom.iter().find(|c| c.id == key).map(|c| Target { key: key.into(), w: c.w, h: c.h, slot: None })
    }

    /// Every output of the current mode.
    pub fn targets(&self) -> Vec<Target> {
        let slots = slots::active(self.is_bundle()).map(|s| s.key.to_string());
        slots.chain(self.custom.iter().map(|c| c.id.clone())).filter_map(|key| self.target(&key)).collect()
    }

    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        self.nodes.iter().filter_map(|n| if let Node::Layer(l) = n { Some(l) } else { None })
    }

    pub fn layer(&self, id: u32) -> Option<&Layer> {
        self.layers().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: u32) -> Option<&mut Layer> {
        self.nodes.iter_mut().find_map(|n| match n {
            Node::Layer(l) if l.id == id => Some(l),
            _ => None,
        })
    }

    /// Drop a layer's own places, in one image or in all of them.
    pub fn forget(&mut self, id: u32, key: Option<&str>) {
        for (_, map) in self.placements.iter_mut().filter(|(k, _)| key.is_none_or(|key| key == k.as_str())) {
            map.remove(&id);
        }
    }

    pub fn folder(&self, id: u32) -> Option<&Folder> {
        self.nodes.iter().find_map(|n| match n {
            Node::Folder(f) if f.id == id => Some(f),
            _ => None,
        })
    }

    /// The layer itself, or every layer of a folder.
    pub fn members(&self, id: u32) -> Vec<u32> {
        if self.folder(id).is_some() {
            self.layers().filter(|l| l.folder == Some(id)).map(|l| l.id).collect()
        } else {
            self.layer(id).map(|l| l.id).into_iter().collect()
        }
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn is_shown(&self, target: &Target, layer: &Layer) -> bool {
        if layer.hidden || layer.folder.and_then(|f| self.folder(f)).is_some_and(|f| f.hidden) {
            return false;
        }
        if let Some(panel) = layer.panel
            && (!self.is_bundle() || panel >= self.games)
        {
            return false;
        }
        if let Some(own) = self.shown.get(&target.key).and_then(|m| m.get(&layer.id)) {
            return *own;
        }
        match target.slot {
            Some(slot) if slot.key == "logo" => layer.kind == Kind::Title,
            Some(slot) if slot.title.is_none() => layer.kind != Kind::Title,
            _ => true,
        }
    }

    pub fn placement(&self, target: &Target, layer: &Layer) -> Placement {
        self.placements
            .get(&target.key)
            .and_then(|m| m.get(&layer.id))
            .copied()
            .unwrap_or_else(|| self.default_placement(target, layer))
    }

    /// The rectangle a layer belongs to: the whole image, or its bundle panel.
    fn room(&self, target: &Target, layer: &Layer) -> [f32; 4] {
        let (w, h) = (target.w as f32, target.h as f32);
        match layer.panel {
            Some(panel) => panel_bounds(w, h, panel, self.games),
            None => [0.0, 0.0, w, h],
        }
    }

    /// Centre for a layer drawn at this size, so that its focus is as central as it can be
    /// without opening a gap at an edge.
    pub fn focused(&self, target: &Target, layer: &Layer, sx: f32, sy: f32) -> (f32, f32) {
        let [x, y, bw, bh] = self.room(target, layer);
        let along = |start: f32, room: f32, size: f32, focus: f32| {
            let middle = start + room / 2.0;
            let slack = ((size - room) / 2.0).max(0.0);
            middle + ((0.5 - focus) * size).clamp(-slack, slack)
        };
        let fx = if layer.flip { 1.0 - layer.focus[0] } else { layer.focus[0] };
        (along(x, bw, layer.w as f32 * sx, fx), along(y, bh, layer.h as f32 * sy, layer.focus[1]))
    }

    pub fn default_placement(&self, target: &Target, layer: &Layer) -> Placement {
        let (w, h) = (target.w as f32, target.h as f32);
        let (lw, lh) = (layer.w.max(1) as f32, layer.h.max(1) as f32);
        let logo_slot = target.slot.is_some_and(|s| s.key == "logo");
        let at = |x: f32, y: f32, s: f32| Placement { x, y, sx: s, sy: s, rot: layer.turn };
        if layer.kind == Kind::Art || (layer.aligned && !logo_slot) {
            let [_, _, bw, bh] = self.room(target, layer);
            let s = (bw / lw).max(bh / lh) * layer.size;
            let (x, y) = self.focused(target, layer, s, s);
            return at(x, y, s);
        }
        if layer.kind == Kind::Character {
            // Standing on the bottom edge, a little smaller than the image.
            let s = (w * 0.94 / lw).min(h * 0.94 / lh) * layer.size;
            return at(w / 2.0, h - lh * s / 2.0, s);
        }
        let [bw, bh, cy] =
            target.slot.and_then(|s| s.title).unwrap_or(if h > w * 1.1 { [0.82, 0.3, 0.26] } else { [0.7, 0.56, 0.5] });
        at(w / 2.0, h * cy, (w * bw / lw).min(h * bh / lh) * layer.size)
    }

    /// Scale at which the layer just fits inside, or just fills, its room.
    pub fn fit_scale(&self, target: &Target, layer: &Layer, fill: bool) -> f32 {
        let [_, _, bw, bh] = self.room(target, layer);
        let (kx, ky) = (bw / layer.w.max(1) as f32, bh / layer.h.max(1) as f32);
        if fill { kx.max(ky) } else { kx.min(ky) }
    }

    /// Images of the current mode that were arranged by hand.
    pub fn touched(&self) -> Vec<String> {
        let own = |key: &String| {
            self.placements.get(key).is_some_and(|m| !m.is_empty()) || self.shown.get(key).is_some_and(|m| !m.is_empty())
        };
        self.targets().into_iter().map(|t| t.key).filter(own).collect()
    }

    pub fn duplicate(&mut self, id: u32) -> Option<u32> {
        let at = self.nodes.iter().position(|n| matches!(n, Node::Layer(l) if l.id == id))?;
        let Node::Layer(mut copy) = self.nodes[at].clone() else { return None };
        copy.id = self.new_id();
        let new = copy.id;
        self.nodes.insert(at, Node::Layer(copy));
        for map in self.placements.values_mut() {
            if let Some(place) = map.get(&id).copied() {
                map.insert(new, place);
            }
        }
        for map in self.shown.values_mut() {
            if let Some(on) = map.get(&id).copied() {
                map.insert(new, on);
            }
        }
        Some(new)
    }

    /// Move a layer in front of or behind its neighbours, staying in its folder.
    pub fn to_edge(&mut self, id: u32, front: bool) {
        let Some(from) = self.nodes.iter().position(|n| matches!(n, Node::Layer(l) if l.id == id)) else { return };
        let node = self.nodes.remove(from);
        let Node::Layer(layer) = &node else { return };
        let home = layer.folder;
        let at = match home {
            None if front => 0,
            None => self.nodes.len(),
            Some(folder) => {
                let title = self.nodes.iter().position(|n| n.id() == folder).unwrap_or(0);
                let mine = |n: &Node| matches!(n, Node::Layer(l) if l.folder == home);
                if front { title + 1 } else { self.nodes.iter().rposition(mine).unwrap_or(title) + 1 }
            }
        };
        self.nodes.insert(at, node);
    }

    pub fn has_layers(&self, target: &Target) -> bool {
        self.layers().any(|l| self.is_shown(target, l))
    }

    pub fn state(&self, key: &str) -> State {
        let Some(target) = self.target(key) else { return State::Empty };
        if self.ready.contains_key(key) {
            State::File
        } else if self.refs.contains_key(key) && !self.replaced.contains(key) {
            State::Reference
        } else if self.has_layers(&target) {
            State::Layers
        } else if self.refs.contains_key(key) {
            State::Reference
        } else {
            State::Empty
        }
    }

    /// Asset files the project still needs.
    pub fn assets(&self) -> BTreeSet<String> {
        self.layers().map(|l| l.asset.clone()).chain(self.ready.values().cloned()).chain(self.refs.values().cloned()).collect()
    }

    pub fn remove(&mut self, id: u32) {
        let doomed = self.members(id);
        self.nodes.retain(|n| n.id() != id && !doomed.contains(&n.id()));
        for map in self.placements.values_mut() {
            map.retain(|k, _| !doomed.contains(k));
        }
        for map in self.shown.values_mut() {
            map.retain(|k, _| !doomed.contains(k));
        }
    }

    /// Delete a folder but keep what is inside it.
    pub fn dissolve(&mut self, id: u32) {
        self.nodes.retain(|n| !matches!(n, Node::Folder(f) if f.id == id));
        for node in &mut self.nodes {
            if let Node::Layer(l) = node
                && l.folder == Some(id)
            {
                l.folder = None;
            }
        }
    }

    /// Move a row so it ends up before the row currently at `to`.
    /// Landing under a folder's title or among its layers puts a layer inside it.
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.nodes.len() || to > self.nodes.len() {
            return;
        }
        let count = match &self.nodes[from] {
            Node::Folder(f) => {
                1 + self.nodes[from + 1..].iter().take_while(|n| matches!(n, Node::Layer(l) if l.folder == Some(f.id))).count()
            }
            Node::Layer(_) => 1,
        };
        if (from..=from + count).contains(&to) {
            return;
        }
        let mut moved: Vec<Node> = self.nodes.drain(from..from + count).collect();
        let mut at = if to > from { to - count } else { to };
        at = at.min(self.nodes.len());
        let above = at.checked_sub(1).and_then(|i| self.nodes.get(i));
        let home = match above {
            Some(Node::Folder(f)) if !f.closed => Some(f.id),
            Some(Node::Layer(l)) => l.folder,
            _ => None,
        };
        match &mut moved[0] {
            Node::Layer(layer) => {
                layer.folder = home;
                // Under a closed folder's title: skip past its hidden layers.
                if home.is_none() {
                    while matches!(self.nodes.get(at), Some(Node::Layer(l)) if l.folder.is_some()) {
                        at += 1;
                    }
                }
            }
            // Folders do not nest: step out of the one we landed in.
            Node::Folder(_) => {
                while matches!(self.nodes.get(at), Some(Node::Layer(l)) if l.folder.is_some()) {
                    at += 1;
                }
            }
        }
        self.nodes.splice(at..at, moved);
    }

    /// Take a layer out of its folder and put it right after it.
    pub fn move_out(&mut self, id: u32) {
        let Some(from) = self.nodes.iter().position(|n| n.id() == id) else { return };
        let Node::Layer(mut layer) = self.nodes.remove(from) else { return };
        let folder = layer.folder.take();
        let at = self.nodes.iter().rposition(|n| match n {
            Node::Layer(l) => folder.is_some() && l.folder == folder,
            Node::Folder(f) => Some(f.id) == folder,
        });
        self.nodes.insert(at.map_or(from, |i| i + 1), Node::Layer(layer));
    }

    /// Give every folder a home and drop dangling references from a hand-edited file.
    pub fn repair(&mut self) {
        self.games = self.games.clamp(1, 6);
        let folders: BTreeSet<u32> = self.nodes.iter().filter(|n| matches!(n, Node::Folder(_))).map(Node::id).collect();
        let mut inside: HashMap<u32, Vec<Node>> = HashMap::new();
        let mut order = Vec::new();
        for node in std::mem::take(&mut self.nodes) {
            match node {
                Node::Layer(mut l) => match l.folder {
                    Some(f) if folders.contains(&f) => inside.entry(f).or_default().push(Node::Layer(l)),
                    _ => {
                        l.folder = None;
                        order.push(Node::Layer(l));
                    }
                },
                folder => order.push(folder),
            }
        }
        for node in order {
            let id = node.id();
            let folder = matches!(node, Node::Folder(_));
            self.nodes.push(node);
            if folder {
                self.nodes.extend(inside.remove(&id).unwrap_or_default());
            }
        }
        self.next_id = self.nodes.iter().map(Node::id).max().unwrap_or(0).max(self.next_id);
        self.custom.retain(|c| (1..=8192).contains(&c.w) && (1..=8192).contains(&c.h));
    }
}

/// Bundle panels: slanted strips, side by side or stacked on tall images.
pub fn stacked(w: f32, h: f32) -> bool {
    h > w
}

pub const SLANT: f32 = 0.18;

/// The rectangle around panel `index`, slant included.
pub fn panel_bounds(w: f32, h: f32, index: u8, count: u8) -> [f32; 4] {
    let (i, n) = (index as f32, count.max(1) as f32);
    let (long, short) = if stacked(w, h) { (h, w) } else { (w, h) };
    let lean = short * SLANT / 2.0;
    let start = if index == 0 { 0.0 } else { long * i / n - lean };
    let end = if index + 1 >= count { long } else { long * (i + 1.0) / n + lean };
    if stacked(w, h) { [0.0, start, w, end - start] } else { [start, 0.0, end - start, h] }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn layer(id: u32, folder: Option<u32>) -> Node {
        Node::Layer(Layer {
            id,
            name: id.to_string(),
            asset: "a.png".into(),
            w: 100,
            h: 50,
            kind: Kind::Art,
            folder,
            ..Default::default()
        })
    }

    fn folder(id: u32) -> Node {
        Node::Folder(Folder { id, name: "f".into(), closed: false, hidden: false })
    }

    fn sample() -> Project {
        Project {
            nodes: vec![layer(1, None), folder(2), layer(3, Some(2)), layer(4, Some(2)), layer(5, None)],
            next_id: 5,
            ..Default::default()
        }
    }

    fn order(p: &Project) -> Vec<(u32, Option<u32>)> {
        p.nodes.iter().map(|n| (n.id(), if let Node::Layer(l) = n { l.folder } else { None })).collect()
    }

    #[test]
    fn reordering_keeps_folders_whole() {
        let mut p = sample();
        p.reorder(0, 3);
        assert_eq!(order(&p), [(2, None), (3, Some(2)), (1, Some(2)), (4, Some(2)), (5, None)]);
        let mut p = sample();
        p.reorder(1, 5);
        assert_eq!(order(&p), [(1, None), (5, None), (2, None), (3, Some(2)), (4, Some(2))]);
        let mut p = sample();
        p.reorder(1, 0);
        assert_eq!(order(&p), [(2, None), (3, Some(2)), (4, Some(2)), (1, None), (5, None)]);
        let mut p = sample();
        p.reorder(4, 0);
        assert_eq!(order(&p)[0], (5, None));
        let mut p = sample();
        for (from, to) in [(1, 2), (1, 4), (0, 0), (0, 1)] {
            p.reorder(from, to);
        }
        assert_eq!(order(&p), order(&sample()));
        p.move_out(3);
        assert_eq!(order(&p), [(1, None), (2, None), (4, Some(2)), (3, None), (5, None)]);
    }

    #[test]
    fn removing_a_folder() {
        let mut p = sample();
        p.dissolve(2);
        assert_eq!(p.layers().count(), 4);
        assert!(p.layers().all(|l| l.folder.is_none()));
        let mut p = sample();
        p.remove(2);
        assert_eq!(p.layers().map(|l| l.id).collect::<Vec<_>>(), [1, 5]);
    }

    #[test]
    fn repair_regroups_layers() {
        let mut p = Project { nodes: vec![layer(3, Some(2)), layer(9, Some(77)), folder(2)], ..Default::default() };
        p.repair();
        assert_eq!(order(&p), [(9, None), (2, None), (3, Some(2))]);
        assert_eq!(p.next_id, 9);
    }

    #[test]
    fn the_focus_stays_in_view_without_gaps() {
        let mut p = sample();
        for focus in [[0.0, 0.0], [0.5, 0.5], [0.9, 0.2]] {
            if let Node::Layer(l) = &mut p.nodes[0] {
                l.focus = focus;
                (l.w, l.h) = (1000, 1400);
            }
            for target in p.targets() {
                let l = p.layer(1).unwrap();
                let at = p.placement(&target, l);
                let (hw, hh) = (l.w as f32 * at.sx / 2.0, l.h as f32 * at.sy / 2.0);
                assert!(
                    at.x - hw <= 0.5
                        && at.x + hw >= target.w as f32 - 0.5
                        && at.y - hh <= 0.5
                        && at.y + hh >= target.h as f32 - 0.5
                );
                let seen = |c: f32, half: f32, f: f32, size: f32| (-1.0..=size + 1.0).contains(&(c - half + f * half * 2.0));
                assert!(seen(at.x, hw, focus[0], target.w as f32) && seen(at.y, hh, focus[1], target.h as f32));
            }
        }
    }

    #[test]
    fn copies_and_edges() {
        let mut p = sample();
        let at = Placement { x: 1.0, y: 2.0, sx: 1.0, sy: 1.0, rot: 0.0 };
        p.placements.entry("header".into()).or_default().insert(3, at);
        let copy = p.duplicate(3).unwrap();
        assert_eq!(order(&p)[2], (copy, Some(2)));
        assert!(p.placements["header"].contains_key(&copy));
        assert_eq!(p.touched(), ["header"]);
        p.to_edge(copy, false);
        assert_eq!(order(&p)[4], (copy, Some(2)));
        p.to_edge(5, true);
        assert_eq!(order(&p)[0], (5, None));
        p.forget(3, None);
        p.forget(copy, Some("header"));
        assert!(p.touched().is_empty());
    }

    #[test]
    fn older_projects_still_open() {
        let old = r#"{"nodes":[{"Layer":{"id":1,"name":"a","asset":"a.png","w":10,"h":5,"kind":"Art"}}]}"#;
        let p: Project = serde_json::from_str(old).unwrap();
        let l = p.layer(1).unwrap();
        assert_eq!((l.opacity, l.size, l.focus), (1.0, 1.0, [0.5, 0.5]));
    }

    #[test]
    fn text_free_slots_hide_titles() {
        let mut p = sample();
        if let Node::Layer(l) = &mut p.nodes[0] {
            l.kind = Kind::Title;
        }
        let title = p.layer(1).unwrap().clone();
        let art = p.layer(5).unwrap().clone();
        let shown = |key: &str, l: &Layer| p.is_shown(&p.target(key).unwrap(), l);
        assert!(shown("header", &title) && !shown("hero", &title) && shown("logo", &title));
        assert!(shown("hero", &art) && !shown("logo", &art));
    }

    #[test]
    fn default_art_covers_the_image() {
        let p = sample();
        for target in p.targets() {
            let l = p.layer(1).unwrap();
            let at = p.placement(&target, l);
            assert!(at.sx * l.w as f32 >= target.w as f32 - 0.5 && at.sy * l.h as f32 >= target.h as f32 - 0.5);
        }
    }

    #[test]
    fn live_images_stay_until_replaced() {
        let mut p = sample();
        p.refs.insert("header".into(), "r.jpg".into());
        assert_eq!(p.state("header"), State::Reference);
        p.replaced.insert("header".into());
        assert_eq!(p.state("header"), State::Layers);
        p.ready.insert("header".into(), "f.png".into());
        assert_eq!(p.state("header"), State::File);
    }
}
