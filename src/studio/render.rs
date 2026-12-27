//! CPU compositor. Images are premultiplied RGBA so that resizing never bleeds colour.

use anyhow::{Context, Result};
use fast_image_resize as fir;
use fir::images::{Image, ImageRef};
use image::ImageEncoder;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

use super::project::{Placement, SLANT, stacked};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    High,
    Medium,
    Low,
    Pixel,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::High, Quality::Medium, Quality::Low, Quality::Pixel];

    fn algorithm(self) -> fir::ResizeAlg {
        match self {
            Quality::High => fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3),
            Quality::Medium => fir::ResizeAlg::Convolution(fir::FilterType::Bilinear),
            Quality::Low => fir::ResizeAlg::Interpolation(fir::FilterType::Bilinear),
            Quality::Pixel => fir::ResizeAlg::Nearest,
        }
    }
}

pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
    half: OnceLock<Option<Box<Bitmap>>>,
}

/// Larger than any Steam image, small enough to stay out of trouble.
const MAX_SIDE: u32 = 16384;

fn premultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

impl Bitmap {
    pub fn new(w: u32, h: u32) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        Self::from_px(w, h, vec![0; w as usize * h as usize * 4])
    }

    fn from_px(w: u32, h: u32, px: Vec<u8>) -> Self {
        Bitmap { w, h, px, half: OnceLock::new() }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(1 << 30);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().context("not a supported image")?;
        let orientation = image::ImageDecoder::orientation(&mut decoder).ok();
        let mut picture = image::DynamicImage::from_decoder(decoder).context("the image is damaged")?;
        if let Some(orientation) = orientation {
            picture.apply_orientation(orientation);
        }
        let picture = picture.into_rgba8();
        let (w, h) = picture.dimensions();
        let mut px = picture.into_raw();
        premultiply(&mut px);
        Ok(Self::from_px(w, h, px))
    }

    pub fn encode_png(&self) -> Result<Vec<u8>> {
        let opaque = self.is_opaque();
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Default,
            image::codecs::png::FilterType::Adaptive,
        );
        if opaque {
            let rgb: Vec<u8> = self.px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            encoder.write_image(&rgb, self.w, self.h, image::ExtendedColorType::Rgb8)?;
        } else {
            let mut px = self.px.clone();
            for p in px.chunks_exact_mut(4) {
                let a = p[3] as u32;
                if a > 0 && a < 255 {
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
            encoder.write_image(&px, self.w, self.h, image::ExtendedColorType::Rgba8)?;
        }
        Ok(out)
    }

    pub fn is_opaque(&self) -> bool {
        self.px.chunks_exact(4).all(|p| p[3] == 255)
    }

    /// Share of pixels you can see through.
    pub fn clear_share(&self) -> f32 {
        let clear = self.px.chunks_exact(4).filter(|p| p[3] < 16).count();
        clear as f32 / (self.w as f32 * self.h as f32)
    }

    pub fn alpha_at(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return 0;
        }
        self.px[(y as usize * self.w as usize + x as usize) * 4 + 3]
    }

    /// Smallest rectangle that holds everything visible: x, y, width, height.
    pub fn visible_box(&self) -> Option<[u32; 4]> {
        let row = self.w as usize * 4;
        let seen = |line: &[u8]| line.chunks_exact(4).any(|p| p[3] > 2);
        let top = self.px.chunks_exact(row).position(seen)?;
        let bottom = self.px.chunks_exact(row).rposition(seen)?;
        let (mut left, mut right) = (self.w as usize, 0);
        for line in self.px.chunks_exact(row).take(bottom + 1).skip(top) {
            if let Some(x) = line.chunks_exact(4).position(|p| p[3] > 2) {
                left = left.min(x);
                right = right.max(line.chunks_exact(4).rposition(|p| p[3] > 2).unwrap_or(x));
            }
        }
        Some([left as u32, top as u32, (right - left + 1) as u32, (bottom - top + 1) as u32])
    }

    pub fn crop(&self, [x, y, w, h]: [u32; 4]) -> Bitmap {
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for line in y..y + h {
            let start = (line as usize * self.w as usize + x as usize) * 4;
            px.extend_from_slice(&self.px[start..start + w as usize * 4]);
        }
        Self::from_px(w, h, px)
    }

    pub fn trimmed(&self) -> Option<Bitmap> {
        self.visible_box().map(|b| self.crop(b))
    }

    fn half(&self) -> Option<&Bitmap> {
        self.half
            .get_or_init(|| {
                if self.w < 512 && self.h < 512 {
                    return None;
                }
                let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
                let area = [0.0, 0.0, self.w as f64, self.h as f64];
                resize(self, area, w, h, fir::ResizeAlg::Convolution(fir::FilterType::Box)).map(Box::new)
            })
            .as_deref()
    }

    /// Whole image at another size.
    pub fn scaled(&self, w: u32, h: u32, quality: Quality) -> Bitmap {
        let mut out = Bitmap::new(w, h);
        let at = Placement {
            x: w as f32 / 2.0,
            y: h as f32 / 2.0,
            sx: w as f32 / self.w as f32,
            sy: h as f32 / self.h as f32,
            rot: 0.0,
        };
        out.draw(self, at, quality, Style::default());
        out
    }

    /// Fill the target completely and cut what sticks out.
    pub fn covering(&self, w: u32, h: u32) -> Bitmap {
        let mut out = Bitmap::new(w, h);
        let s = (w as f32 / self.w as f32).max(h as f32 / self.h as f32);
        out.draw(
            self,
            Placement { x: w as f32 / 2.0, y: h as f32 / 2.0, sx: s, sy: s, rot: 0.0 },
            Quality::Medium,
            Style::default(),
        );
        out
    }

    pub fn draw(&mut self, source: &Bitmap, at: Placement, quality: Quality, style: Style) {
        let (sx, sy) = (at.sx.abs().max(1e-4), at.sy.abs().max(1e-4));
        // Start from the closest smaller copy; the filter then touches far fewer pixels.
        if quality != Quality::Pixel
            && quality != Quality::Low
            && sx <= 0.45
            && sy <= 0.45
            && let Some(half) = source.half()
        {
            let (kx, ky) = (source.w as f32 / half.w as f32, source.h as f32 / half.h as f32);
            return self.draw(half, Placement { sx: sx * kx, sy: sy * ky, ..at }, quality, style);
        }
        if at.rot.rem_euclid(360.0).abs() < 0.01 {
            self.draw_straight(source, at, sx, sy, quality, style);
        } else {
            self.draw_rotated(source, at, sx, sy, quality, style);
        }
    }

    fn draw_straight(&mut self, source: &Bitmap, at: Placement, sx: f32, sy: f32, quality: Quality, style: Style) {
        // Whole output pixels keep edges crisp and make exports repeatable.
        let span = |centre: f32, size: f32, room: u32| {
            let whole = size.round().max(1.0) as f64;
            let start = (centre as f64 - whole / 2.0).round();
            let (mut from, mut to) = (start, start + whole);
            // Rounding must not open a one-pixel gap at an edge the layer really reaches.
            let (exact_from, exact_to) = ((centre - size / 2.0) as f64, (centre + size / 2.0) as f64);
            if exact_from <= 0.02 {
                from = from.min(0.0);
            }
            if exact_to >= room as f64 - 0.02 {
                to = to.max(room as f64);
            }
            (from, to - from)
        };
        let (left, tw) = span(at.x, source.w as f32 * sx, self.w);
        let (top, th) = span(at.y, source.h as f32 * sy, self.h);
        let (x0, y0) = (left.max(0.0), top.max(0.0));
        let (x1, y1) = ((left + tw).min(self.w as f64), (top + th).min(self.h as f64));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (kx, ky) = (source.w as f64 / tw, source.h as f64 / th);
        let area_x = if style.flip { (left + tw - x1) * kx } else { (x0 - left) * kx };
        let area = [area_x, (y0 - top) * ky, (x1 - x0) * kx, (y1 - y0) * ky];
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let Some(piece) = resize(source, area, w, h, quality.algorithm()) else { return };
        let (ox, oy) = (x0 as usize, y0 as usize);
        let row = self.w as usize * 4;
        let (cw, ch) = (self.w as f32, self.h as f32);
        for y in 0..h as usize {
            let line = &mut self.px[(oy + y) * row..][..row];
            let from = &piece.px[y * w as usize * 4..][..w as usize * 4];
            for x in 0..w as usize {
                let at = if style.flip { w as usize - 1 - x } else { x };
                let p = &from[at * 4..at * 4 + 4];
                let k = style.coverage(ox + x, oy + y, cw, ch);
                over(&mut line[(ox + x) * 4..(ox + x) * 4 + 4], p, k);
            }
        }
    }

    fn draw_rotated(&mut self, source: &Bitmap, at: Placement, sx: f32, sy: f32, quality: Quality, style: Style) {
        let (tw, th) = ((source.w as f32 * sx).max(1.0), (source.h as f32 * sy).max(1.0));
        let (sin, cos) = at.rot.to_radians().sin_cos();
        // Canvas point to position inside the scaled layer.
        let inside = |x: f32, y: f32| {
            let (dx, dy) = (x - at.x, y - at.y);
            let u = dx * cos + dy * sin;
            (if style.flip { -u } else { u } + tw / 2.0, -dx * sin + dy * cos + th / 2.0)
        };
        let corners =
            [(0.0, 0.0), (self.w as f32, 0.0), (0.0, self.h as f32), (self.w as f32, self.h as f32)].map(|(x, y)| inside(x, y));
        let min = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MAX, f32::min);
        let max = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MIN, f32::max);
        let (vx0, vy0) = ((min(|c| c.0) - 2.0).floor().max(0.0), (min(|c| c.1) - 2.0).floor().max(0.0));
        let (vx1, vy1) = ((max(|c| c.0) + 2.0).ceil().min(tw.ceil()), (max(|c| c.1) + 2.0).ceil().min(th.ceil()));
        if vx1 <= vx0 || vy1 <= vy0 {
            return;
        }
        let (pw, ph) = ((vx1 - vx0) as u32, (vy1 - vy0) as u32);
        let area = [(vx0 / sx) as f64, (vy0 / sy) as f64, ((vx1.min(tw) - vx0) / sx) as f64, ((vy1.min(th) - vy0) / sy) as f64];
        let Some(piece) = resize(source, area, pw, ph, quality.algorithm()) else { return };

        // Rows and columns the rotated layer can touch.
        let (rx, ry) = ((tw * cos.abs() + th * sin.abs()) / 2.0 + 1.0, (tw * sin.abs() + th * cos.abs()) / 2.0 + 1.0);
        let xs = (at.x - rx).max(0.0) as usize..((at.x + rx).ceil().clamp(0.0, self.w as f32)) as usize;
        let ys = (at.y - ry).max(0.0) as usize..((at.y + ry).ceil().clamp(0.0, self.h as f32)) as usize;
        let row = self.w as usize * 4;
        let (cw, ch) = (self.w as f32, self.h as f32);
        let nearest = quality == Quality::Pixel;
        for y in ys {
            for x in xs.clone() {
                let (u, v) = inside(x as f32 + 0.5, y as f32 + 0.5);
                let (u, v) = (u - vx0, v - vy0);
                if u < -1.0 || v < -1.0 || u > pw as f32 + 1.0 || v > ph as f32 + 1.0 {
                    continue;
                }
                let p = if nearest { piece.at(u.floor() as i32, v.floor() as i32) } else { piece.sample(u - 0.5, v - 0.5) };
                if p[3] == 0 {
                    continue;
                }
                let k = style.coverage(x, y, cw, ch);
                over(&mut self.px[y * row + x * 4..][..4], &p, k);
            }
        }
    }

    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return [0; 4];
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]]
    }

    fn sample(&self, x: f32, y: f32) -> [u8; 4] {
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = (((x - fx) * 256.0) as u32, ((y - fy) * 256.0) as u32);
        let (ix, iy) = (fx as i32, fy as i32);
        let quad = [self.at(ix, iy), self.at(ix + 1, iy), self.at(ix, iy + 1), self.at(ix + 1, iy + 1)];
        std::array::from_fn(|c| {
            let top = quad[0][c] as u32 * (256 - tx) + quad[1][c] as u32 * tx;
            let bottom = quad[2][c] as u32 * (256 - tx) + quad[3][c] as u32 * tx;
            ((top * (256 - ty) + bottom * ty + 32768) >> 16) as u8
        })
    }
}

/// How a layer is drawn besides its place.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub panel: Option<Panel>,
    /// 0 to 255.
    pub opacity: u32,
    pub flip: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style { panel: None, opacity: 255, flip: false }
    }
}

impl Style {
    fn coverage(self, x: usize, y: usize, w: f32, h: f32) -> u32 {
        match self.panel {
            Some(panel) => (panel.coverage(x, y, w, h) * self.opacity + 127) / 255,
            None => self.opacity,
        }
    }
}

/// Which strip of a bundle image a layer is cut to.
#[derive(Debug, Clone, Copy)]
pub struct Panel {
    pub index: u8,
    pub count: u8,
}

impl Panel {
    /// 0 to 255: how much of this pixel lies inside the panel.
    fn coverage(self, x: usize, y: usize, w: f32, h: f32) -> u32 {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (along, across, long, short) = if stacked(w, h) { (y, x, h, w) } else { (x, y, w, h) };
        // The strip edge leans across the image.
        let at = along + (across - short / 2.0) * SLANT;
        let edge = |i: u8| long * i as f32 / self.count as f32;
        let after = if self.index == 0 { 1.0 } else { (at - edge(self.index) + 0.5).clamp(0.0, 1.0) };
        // Runs one pixel under the next panel, whose soft edge then blends without a seam.
        let before = if self.index + 1 >= self.count { 1.0 } else { (edge(self.index + 1) - at + 1.5).clamp(0.0, 1.0) };
        (after.min(before) * 255.0) as u32
    }
}

fn over(to: &mut [u8], from: &[u8], k: u32) {
    if k == 255 && from[3] == 255 {
        to.copy_from_slice(from);
        return;
    }
    if from[3] == 0 || k == 0 {
        return;
    }
    let part = |v: u8| (v as u32 * k + 127) / 255;
    let rest = 255 - part(from[3]);
    for (t, f) in to.iter_mut().zip(from) {
        *t = (part(*f) + (*t as u32 * rest + 127) / 255).min(255) as u8;
    }
}

fn resize(source: &Bitmap, [x, y, w, h]: [f64; 4], to_w: u32, to_h: u32, algorithm: fir::ResizeAlg) -> Option<Bitmap> {
    let (sw, sh) = (source.w as f64, source.h as f64);
    let (x, y) = (x.clamp(0.0, sw - 1e-3), y.clamp(0.0, sh - 1e-3));
    let (w, h) = (w.min(sw - x).max(1e-3), h.min(sh - y).max(1e-3));
    let whole = x.fract() == 0.0 && y.fract() == 0.0 && (w - to_w as f64).abs() < 1e-6 && (h - to_h as f64).abs() < 1e-6;
    if whole {
        return Some(source.crop([x as u32, y as u32, to_w, to_h]));
    }
    let view = ImageRef::new(source.w, source.h, &source.px, fir::PixelType::U8x4).ok()?;
    let mut out = Image::new(to_w.max(1), to_h.max(1), fir::PixelType::U8x4);
    let options = fir::ResizeOptions::new().resize_alg(algorithm).crop(x, y, w, h).use_alpha(false);
    fir::Resizer::new().resize(&view, &mut out, &options).ok()?;
    let mut px = out.into_vec();
    // Sharp filters can overshoot; colour must never exceed alpha.
    if matches!(algorithm, fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3)) {
        for p in px.chunks_exact_mut(4) {
            let a = p[3];
            for c in &mut p[..3] {
                *c = (*c).min(a);
            }
        }
    }
    Some(Bitmap::from_px(to_w.max(1), to_h.max(1), px))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Bitmap {
        Bitmap::from_px(w, h, c.repeat((w * h) as usize))
    }

    fn at(x: f32, y: f32, s: f32, rot: f32) -> Placement {
        Placement { x, y, sx: s, sy: s, rot }
    }

    #[test]
    fn png_round_trip_keeps_size_and_alpha() {
        let mut b = solid(9, 5, [0, 0, 0, 0]);
        b.px[..4].copy_from_slice(&[100, 50, 0, 128]);
        let back = Bitmap::decode(&b.encode_png().unwrap()).unwrap();
        assert_eq!((back.w, back.h), (9, 5));
        assert!(back.px.iter().zip(&b.px).all(|(a, b)| a.abs_diff(*b) <= 1));
    }

    #[test]
    fn covering_leaves_no_gap() {
        for quality in Quality::ALL {
            for (w, h) in [(920, 430), (600, 900), (231, 87)] {
                let mut out = Bitmap::new(w, h);
                let src = solid(333, 777, [10, 20, 30, 255]);
                let s = (w as f32 / 333.0).max(h as f32 / 777.0);
                out.draw(&src, at(w as f32 / 2.0, h as f32 / 2.0, s, 0.0), quality, Style::default());
                assert!(out.is_opaque(), "{quality:?} {w}x{h}");
            }
        }
    }

    #[test]
    fn rotation_by_quarter_turn_swaps_sides() {
        let mut out = Bitmap::new(100, 100);
        out.draw(&solid(80, 20, [255, 0, 0, 255]), at(50.0, 50.0, 1.0, 90.0), Quality::High, Style::default());
        assert_eq!(out.visible_box(), Some([40, 10, 20, 80]));
        assert_eq!(out.alpha_at(50, 50), 255);
        assert_eq!(out.alpha_at(20, 50), 0);
    }

    #[test]
    fn off_canvas_and_huge_layers_are_safe() {
        let src = solid(64, 64, [1, 2, 3, 255]);
        for rot in [0.0, 33.0] {
            let mut out = Bitmap::new(50, 40);
            out.draw(&src, at(-900.0, 20.0, 1.0, rot), Quality::High, Style::default());
            assert!(out.visible_box().is_none());
            out.draw(&src, at(25.0, 20.0, 500.0, rot), Quality::High, Style::default());
            assert!(out.is_opaque());
        }
    }

    #[test]
    fn panels_tile_the_image() {
        for (w, h) in [(920u32, 430u32), (748, 896)] {
            for (count, k) in (2..=6).flat_map(|c| [(c, 1.0), (c, 0.4137), (c, 0.271)]) {
                let (w, h) = ((w as f32 * k).round() as u32, (h as f32 * k).round() as u32);
                let mut out = Bitmap::new(w, h);
                for index in 0..count {
                    let [x, y, bw, bh] = super::super::project::panel_bounds(w as f32, h as f32, index, count);
                    let src = solid(10, 10, [index * 40, 0, 0, 255]);
                    let s = (bw / 10.0).max(bh / 10.0);
                    out.draw(
                        &src,
                        at(x + bw / 2.0, y + bh / 2.0, s, 0.0),
                        Quality::High,
                        Style { panel: Some(Panel { index, count }), ..Default::default() },
                    );
                }
                assert!(out.is_opaque(), "{w}x{h} {count}");
            }
        }
    }

    #[test]
    fn flipping_and_opacity() {
        let mut src = solid(40, 20, [200, 0, 0, 255]);
        for line in src.px.chunks_exact_mut(160) {
            line[..80].copy_from_slice(&[0, 0, 200, 255].repeat(20));
        }
        for rot in [0.0, 0.5] {
            let mut out = Bitmap::new(40, 20);
            out.draw(&src, at(20.0, 10.0, 1.0, rot), Quality::High, Style { flip: true, ..Default::default() });
            let left = (10 * 40 + 5) * 4;
            assert!(out.px[left] > 150 && out.px[left + 2] < 50, "{rot}");
        }
        let mut out = Bitmap::new(40, 20);
        out.draw(&src, at(20.0, 10.0, 1.0, 0.0), Quality::High, Style { opacity: 128, ..Default::default() });
        assert!(out.alpha_at(5, 5).abs_diff(128) <= 1);
    }

    #[test]
    fn trimming() {
        let mut b = Bitmap::new(20, 20);
        b.draw(&solid(6, 4, [9, 9, 9, 255]), at(10.0, 10.0, 1.0, 0.0), Quality::High, Style::default());
        let t = b.trimmed().unwrap();
        assert_eq!((t.w, t.h), (6, 4));
        assert!(Bitmap::new(5, 5).trimmed().is_none());
    }
}
