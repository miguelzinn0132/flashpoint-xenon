//! Drawing pictures into pictures on the CPU.
//!
//! Games that compose their screen in a BitmapData stamp small pictures into a large one, one at a time, and read the
//! result between stamps. The console's GPU would load and store the whole of the large one for each, and the CPU
//! reads the GPU's memory at some 40 MB a second. So a picture drawn into, and those drawn into it, keep a copy of their
//! pixels in the CPU's memory, which goes to the GPU once something there needs it.

use crate::gfx::Affine;
use crate::host::Texture;
use ruffle_render::bitmap::{BitmapHandle, BitmapHandleImpl, PixelRegion};
use std::any::Any;
use std::cell::{Cell, RefCell};

/// What all the copies may take together, in pixels, and the largest picture that gets one: Super House of Dead
/// Ninjas copies its 3100x1001 level onto its screen each frame, then draws on that with the CPU.
const MOST: usize = 8 << 20;
const LARGEST: u32 = 4 << 20;
/// How often a picture may get a new copy after the GPU drew into it.
const TRIES: u8 = 3;
/// After so many parts of a picture were read back from the GPU, it may get one more: a copy costs less than going on.
const READS: u8 = 16;
/// The most pixels the CPU turns or smooths a picture over; past that it's quicker to leave it to the GPU.
const TURNED: u32 = 128 * 128;
thread_local!(static KEPT: Cell<usize> = const { Cell::new(0) });

/// Premultiplied pixels, red in the lowest byte, and the rectangle the GPU hasn't got yet.
struct Copy {
    px: Vec<u32>,
    dirty: Option<PixelRegion>,
}
impl Drop for Copy {
    fn drop(&mut self) {
        KEPT.set(KEPT.get() - self.px.len());
    }
}
pub struct Picture {
    texture: Texture,
    copy: RefCell<Option<Copy>>,
    tries: Cell<u8>,
    reads: Cell<u8>,
    /// The one colour all its pixels are, while it's known: a new BitmapData's copy needs no reading back.
    uniform: Cell<Option<u32>>,
}
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.texture)
    }
}
impl BitmapHandleImpl for Picture {}
pub fn picture(handle: &BitmapHandle) -> Option<&Picture> {
    (&*handle.0 as &dyn Any).downcast_ref()
}

impl Picture {
    pub fn new(texture: Texture) -> Self {
        Self { texture, copy: RefCell::new(None), tries: Cell::new(0), reads: Cell::new(0), uniform: Cell::new(None) }
    }
    /// One whose pixels are all `color`, premultiplied, red in the lowest byte.
    pub fn uniform(texture: Texture, color: u32) -> Self {
        let p = Self::new(texture);
        p.uniform.set(Some(color));
        p
    }
    pub fn size(&self) -> (u32, u32) {
        (self.texture.w, self.texture.h)
    }
    /// The texture, with all that's been drawn, for the GPU to read.
    pub fn texture(&self) -> &Texture {
        if let Some(c) = &mut *self.copy.borrow_mut()
            && let Some(r) = c.dirty.take()
        {
            self.texture.write_part(r.x_min, r.y_min, r.width(), r.height(), bytemuck::cast_slice(&c.px));
        }
        &self.texture
    }
    /// The same for the GPU to draw into, which the copy wouldn't have.
    pub fn target(&self) -> &Texture {
        self.texture();
        self.copy.take();
        self.uniform.set(None);
        &self.texture
    }
    /// `rgba` is the whole picture, of which `region` changed.
    pub fn write(&self, region: PixelRegion, rgba: &[u8]) {
        let (w, start) = (self.texture.w as usize, (region.y_min * self.texture.w + region.x_min) as usize);
        if region.width() == 0 || region.height() == 0 {
            return;
        }
        self.uniform.set(None);
        match &mut *self.copy.borrow_mut() {
            Some(c) => {
                // Whole rows go as one, for the host's copy to fetch ahead all the way.
                let (rows, n) = (region.height() as usize, region.width() as usize);
                let (rows, n) = if n == w { (1, n * rows) } else { (rows, n) };
                for y in 0..rows {
                    let from = start + y * w;
                    bytemuck::cast_slice_mut(&mut c.px[from..from + n]).copy_from_slice(&rgba[from * 4..(from + n) * 4]);
                }
                c.mark(region);
            }
            None => self.texture.write_part(region.x_min, region.y_min, region.width(), region.height(), rgba),
        }
    }
    /// Gives a rectangle's pixels, starting at its first, with the bytes from one row to the next.
    pub fn read(&self, r: PixelRegion, with: impl FnOnce(&[u8], u32)) {
        match &*self.copy.borrow() {
            Some(c) => with(bytemuck::cast_slice(&c.px[(r.y_min * self.texture.w + r.x_min) as usize..]), self.texture.w * 4),
            None => {
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() >= READS {
                    self.reads.set(0);
                    self.tries.set(self.tries.get().saturating_sub(1));
                }
                with(&self.texture.read(r.x_min, r.y_min, r.width(), r.height()), r.width() * 4)
            }
        }
    }
    /// Whether there's a copy, making it if there may be one.
    fn copied(&self) -> bool {
        if self.copy.borrow().is_some() {
            return true;
        }
        let (w, h) = self.size();
        let size = w as usize * h as usize;
        if self.texture.id == 0 || w * h > LARGEST || KEPT.get() + size > MOST || (self.tries.get() >= TRIES && self.uniform.get().is_none()) {
            return false;
        }
        let px: Vec<u32> = match self.uniform.get() {
            Some(color) => vec![color; size],
            None => {
                self.tries.set(self.tries.get() + 1);
                bytemuck::pod_collect_to_vec(&self.texture.read(0, 0, w, h))
            }
        };
        KEPT.set(KEPT.get() + size);
        *self.copy.borrow_mut() = Some(Copy { px, dirty: None });
        true
    }
}
impl Picture {
    /// Whether there's a copy, or one could be made without reading the GPU's memory.
    fn cheaply_copied(&self) -> bool {
        (self.copy.borrow().is_some() || self.uniform.get().is_some()) && self.copied()
    }
}
impl Copy {
    fn mark(&mut self, region: PixelRegion) {
        match &mut self.dirty {
            Some(d) => d.union(region),
            None => self.dirty = Some(region),
        }
    }
}

/// An upright picture: a rectangle with corners at `from` and `to` before `shape`, and its place in the texture by `uv`.
pub struct Stamp<'a> {
    pub picture: &'a Picture,
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub shape: Affine,
    pub uv: Affine,
    pub smooth: bool,
    pub repeat: bool,
    /// On straight alpha, from 0 to 1.
    pub multiply: [f32; 4],
    pub add: [f32; 4],
}

/// The pixels an edge-to-edge span covers the middles of, and which of `size` texels each shows.
fn span(from: f32, to: f32, scale: f32, shift: f32, uv: (f32, f32), size: u32, s: &Stamp, room: (u32, u32)) -> Option<(u32, Vec<u32>)> {
    let ends = (from * scale + shift, to * scale + shift);
    let step = uv.0 * size as f32 / scale;
    if !ends.0.is_finite() || !ends.1.is_finite() || !step.is_finite() {
        return None;
    }
    let first = (ends.0.min(ends.1) - 0.5).ceil().max(room.0 as f32);
    let last = (ends.0.max(ends.1) - 0.5).ceil().min(room.1 as f32);
    if last <= first {
        return Some((0, Vec::new()));
    }
    // A little more, so that middles right between two texels all take the same one, whatever the rounding.
    let start = (uv.0 * ((first + 0.5 - shift) / scale) + uv.1) * size as f32 + 0.002;
    // Smoothing shows only where texels aren't matched by pixels one to one.
    let middle = (start - start.floor() - 0.5).abs() < 0.02 && (step.abs() - 1.0).abs() < 0.0001;
    if s.smooth && !middle {
        return None;
    }
    let texels = (0..(last - first) as u32)
        .map(|i| {
            let t = (start + i as f32 * step).floor() as i32;
            if s.repeat { t.rem_euclid(size as i32) as u32 } else { t.clamp(0, size as i32 - 1) as u32 }
        })
        .collect();
    Some((first as u32, texels))
}

/// A picture turned, sheared or smoothed: the pixels it may cover, and for a pixel's place, the place in the picture's
/// rectangle and in its texels, as steps along x and y from the first pixel's middle.
struct Turned {
    area: PixelRegion,
    place: [(f32, f32); 3],
    texel: [(f32, f32); 3],
}
impl Turned {
    fn of(s: &Stamp, room: &PixelRegion) -> Option<Self> {
        let (m, size) = (&s.shape, s.picture.size());
        let det = m.a * m.d - m.b * m.c;
        let corners = [(s.from.0, s.from.1), (s.to.0, s.from.1), (s.from.0, s.to.1), (s.to.0, s.to.1)]
            .map(|(x, y)| (m.a * x + m.c * y + m.tx, m.b * x + m.d * y + m.ty));
        if !det.is_finite() || det.abs() < 1e-6 || corners.iter().any(|c| !c.0.is_finite() || !c.1.is_finite()) {
            return None;
        }
        let edge = |of: fn(&(f32, f32)) -> f32, low: u32, high: u32| {
            let least = corners.iter().map(of).fold(f32::MAX, f32::min).floor().clamp(low as f32, high as f32);
            let most = corners.iter().map(of).fold(f32::MIN, f32::max).ceil().clamp(low as f32, high as f32);
            (least as u32, most as u32)
        };
        let (x, y) = (edge(|c| c.0, room.x_min, room.x_max.max(room.x_min)), edge(|c| c.1, room.y_min, room.y_max.max(room.y_min)));
        let area = PixelRegion { x_min: x.0, y_min: y.0, x_max: x.1, y_max: y.1 };
        if area.width() * area.height() > TURNED {
            return None;
        }
        let (across, down) = ((m.d / det, -m.b / det), (-m.c / det, m.a / det));
        let (px, py) = (x.0 as f32 + 0.5 - m.tx, y.0 as f32 + 0.5 - m.ty);
        let first = (across.0 * px + down.0 * py, across.1 * px + down.1 * py);
        let (u, w, h) = (&s.uv, size.0 as f32, size.1 as f32);
        let step = |v: (f32, f32)| ((u.a * v.0 + u.c * v.1) * w, (u.b * v.0 + u.d * v.1) * h);
        let start = step(first);
        Some(Self { area, place: [first, across, down], texel: [(start.0 + u.tx * w, start.1 + u.ty * h), step(across), step(down)] })
    }
    fn draw(&self, s: &Stamp, from: &[u32], to: &mut [u32], width: usize) {
        let (tint, (w, h)) = (Tint::of(s), s.picture.size());
        let (w, h) = (w as i32, h as i32);
        let fold = |v: i32, size: i32| if s.repeat { v.rem_euclid(size) } else { v.clamp(0, size - 1) };
        let texel = |x: i32, y: i32| from[(fold(y, h) * w + fold(x, w)) as usize];
        let (left, right) = (s.from.0.min(s.to.0), s.from.0.max(s.to.0));
        let (top, bottom) = (s.from.1.min(s.to.1), s.from.1.max(s.to.1));
        for row in 0..self.area.height() {
            let start = (self.area.y_min + row) as usize * width + self.area.x_min as usize;
            let line = &mut to[start..start + self.area.width() as usize];
            let at = |v: &[(f32, f32); 3]| (v[0].0 + v[2].0 * row as f32, v[0].1 + v[2].1 * row as f32);
            let (place, texels) = (at(&self.place), at(&self.texel));
            for (n, below) in line.iter_mut().enumerate() {
                let n = n as f32;
                let (x, y) = (place.0 + self.place[1].0 * n, place.1 + self.place[1].1 * n);
                if !(x >= left && x < right && y >= top && y < bottom) {
                    continue;
                }
                let (u, v) = (texels.0 + self.texel[1].0 * n, texels.1 + self.texel[1].1 * n);
                let mut c = if s.smooth {
                    let (u, v) = (u - 0.5, v - 0.5);
                    let (x, y) = (u.floor(), v.floor());
                    let (fx, fy) = (((u - x) * 256.0) as u32, ((v - y) * 256.0) as u32);
                    let (x, y) = (x as i32, y as i32);
                    mix(mix(texel(x, y), texel(x + 1, y), fx), mix(texel(x, y + 1), texel(x + 1, y + 1), fx), fy)
                } else {
                    texel(u.floor() as i32, v.floor() as i32)
                };
                if let Some(t) = &tint {
                    c = t.apply(c);
                }
                if c >> 24 == 255 {
                    *below = c;
                } else if c != 0 {
                    *below = over(*below, c);
                }
            }
        }
    }
}
enum Way {
    Upright((u32, Vec<u32>), (u32, Vec<u32>)),
    Turned(Turned),
}

const PAIR: u32 = 0x00ff_00ff;
/// `part` of 256 of the way from one pixel to another.
#[inline]
fn mix(a: u32, b: u32, part: u32) -> u32 {
    let rest = 256 - part;
    ((a & PAIR) * rest + (b & PAIR) * part >> 8 & PAIR) | ((a >> 8 & PAIR) * rest + (b >> 8 & PAIR) * part & !PAIR)
}
#[inline]
fn over(below: u32, s: u32) -> u32 {
    let rest = 256 - (s >> 24);
    s.wrapping_add(((below & PAIR) * rest >> 8 & PAIR) | ((below >> 8 & PAIR) * rest & !PAIR))
}
struct Tint {
    multiply: [i32; 4],
    add: [i32; 4],
}
impl Tint {
    fn of(s: &Stamp) -> Option<Self> {
        (s.multiply != [1.0; 4] || s.add != [0.0; 4])
            .then(|| Self { multiply: s.multiply.map(|v| (v * 256.0).round() as i32), add: s.add.map(|v| (v * 255.0).round() as i32) })
    }
    fn apply(&self, s: u32) -> u32 {
        let alpha = s >> 24;
        if alpha == 0 {
            return 0;
        }
        let part = |n: usize, v: u32| ((v as i32 * self.multiply[n] + 128 >> 8) + self.add[n]).clamp(0, 255) as u32;
        let a = part(3, alpha);
        let channel = |n: usize| {
            let straight = (((s >> (8 * n) & 255) * 255 + alpha / 2) / alpha).min(255);
            (part(n, straight) * a + 127) / 255 << (8 * n)
        };
        channel(0) | channel(1) | channel(2) | a << 24
    }
}

/// Draws the stamps in order, within `clip` if there is one. False, with nothing drawn, if it's the GPU that has to.
pub fn draw(target: &Picture, stamps: &[Stamp], clip: Option<PixelRegion>) -> bool {
    let (w, h) = target.size();
    let mut room = PixelRegion::for_whole_size(w, h);
    if let Some(c) = clip {
        room = PixelRegion { x_min: c.x_min.min(w), y_min: c.y_min.min(h), x_max: c.x_max.min(w), y_max: c.y_max.min(h) };
    }
    let mut spans = Vec::with_capacity(stamps.len());
    for s in stamps {
        if std::ptr::eq(s.picture, target) {
            return false;
        }
        let upright = [s.shape.b, s.shape.c, s.uv.b, s.uv.c] == [0.0; 4];
        let (tw, th) = s.picture.size();
        let x = span(s.from.0, s.to.0, s.shape.a, s.shape.tx, (s.uv.a, s.uv.tx), tw, s, (room.x_min, room.x_max));
        let y = span(s.from.1, s.to.1, s.shape.d, s.shape.ty, (s.uv.d, s.uv.ty), th, s, (room.y_min, room.y_max));
        spans.push(match (x, y) {
            (Some(x), Some(y)) if upright => Way::Upright(x, y),
            _ => match Turned::of(s, &room) {
                Some(t) => Way::Turned(t),
                None => return false,
            },
        });
    }
    if !target.copied() || !stamps.iter().all(|s| s.picture.copied()) {
        return false;
    }
    let mut to = target.copy.borrow_mut();
    let Some(to) = &mut *to else { return false };
    for (s, way) in stamps.iter().zip(spans) {
        let ((x, columns), (y, rows)) = match way {
            Way::Upright(x, y) => (x, y),
            Way::Turned(t) => {
                if let Some(from) = &*s.picture.copy.borrow()
                    && t.area.width() > 0
                    && t.area.height() > 0
                {
                    t.draw(s, &from.px, &mut to.px, w as usize);
                    to.mark(t.area);
                }
                continue;
            }
        };
        if columns.is_empty() || rows.is_empty() {
            continue;
        }
        let from = s.picture.copy.borrow();
        let Some(from) = &*from else { continue };
        let (stride, tint) = (s.picture.texture.w as usize, Tint::of(s));
        // The last pixel tinted, as many in a row are the same.
        let mut last = (0, 0);
        for (n, row) in rows.iter().enumerate() {
            let source = &from.px[*row as usize * stride..][..stride];
            let start = (y as usize + n) * w as usize + x as usize;
            for (below, column) in to.px[start..start + columns.len()].iter_mut().zip(&columns) {
                let mut c = source[*column as usize];
                if let Some(t) = &tint {
                    if c != last.0 {
                        last = (c, t.apply(c));
                    }
                    c = last.1;
                }
                if c >> 24 == 255 {
                    *below = c;
                } else if c != 0 {
                    *below = over(*below, c);
                }
            }
        }
        to.mark(PixelRegion { x_min: x, y_min: y, x_max: x + columns.len() as u32, y_max: y + rows.len() as u32 });
    }
    true
}

/// The corners of triangles that make up an upright rectangle and nothing else.
pub fn rectangle(vertices: &[(f32, f32)], indices: &[u32]) -> Option<[(f32, f32); 2]> {
    if !(4..=8).contains(&vertices.len()) {
        return None;
    }
    let fold = |f: fn(f32, f32) -> f32, by: fn(&(f32, f32)) -> f32| vertices.iter().map(by).reduce(f);
    let (x0, x1) = (fold(f32::min, |v| v.0)?, fold(f32::max, |v| v.0)?);
    let (y0, y1) = (fold(f32::min, |v| v.1)?, fold(f32::max, |v| v.1)?);
    let corner = |v: &(f32, f32)| (v.0 == x0 || v.0 == x1) && (v.1 == y0 || v.1 == y1);
    let area: f32 = indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| vertices[i as usize]);
            ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs() / 2.0
        })
        .sum();
    let whole = (x1 - x0) * (y1 - y0);
    (vertices.iter().all(corner) && whole > 0.0 && (area - whole).abs() <= whole * 0.0001).then_some([(x0, y0), (x1, y1)])
}

/// A shape's triangles of solid colour, kept to fill on the CPU: corners in pixels, their straight colours, and the
/// triangles' corners three at a time.
pub struct Solid {
    pub points: Vec<(f32, f32)>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    counted: bool,
}
/// What all shapes' triangles kept for the CPU may take, in bytes.
const SOLIDS_MOST: usize = 4 << 20;
thread_local!(static SOLIDS_KEPT: Cell<usize> = const { Cell::new(0) });
impl Solid {
    pub fn new() -> Self {
        Self { points: Vec::new(), colors: Vec::new(), indices: Vec::new(), counted: false }
    }
    fn bytes(&self) -> usize {
        self.points.len() * 8 + self.colors.len() * 4 + self.indices.len() * 4
    }
    /// It, if there's room to keep it.
    pub fn kept(mut self) -> Option<Self> {
        let bytes = self.bytes();
        (!self.indices.is_empty() && SOLIDS_KEPT.get() + bytes <= SOLIDS_MOST).then(|| {
            SOLIDS_KEPT.set(SOLIDS_KEPT.get() + bytes);
            self.counted = true;
            self
        })
    }
}
impl Drop for Solid {
    fn drop(&mut self) {
        if self.counted {
            SOLIDS_KEPT.set(SOLIDS_KEPT.get().saturating_sub(self.bytes()));
        }
    }
}
/// The most triangles a shape keeps for the CPU, and the largest picture they're filled into there.
pub const SOLID_CORNERS: usize = 3 * 2048;
const SOLID_PICTURE: u32 = 256 * 256;
/// A solid shape drawn by a matrix and a colour transform.
pub struct Painted<'a> {
    pub solid: &'a Solid,
    pub shape: Affine,
    pub multiply: [f32; 4],
    pub add: [f32; 4],
}

/// Games that cut their sprites up as they go draw a shape into a small new picture and at once ask for what of it
/// isn't clear (Earn to Die's zombies, as they fly apart), which on the GPU would be a reading back each time. The GPU
/// draws into a picture with one sample a pixel, so this fills as it would: a pixel is in a triangle if its middle
/// is, by the top-left rule on an edge, with the corners on a grid of 1/256 of a pixel; then blends as normal.
pub fn fill(target: &Picture, items: &[Painted]) -> bool {
    let (w, h) = target.size();
    if w * h > SOLID_PICTURE || !target.cheaply_copied() {
        return false;
    }
    let mut copy = target.copy.borrow_mut();
    let Some(to) = &mut *copy else { return false };
    let mut area: Option<PixelRegion> = None;
    let snap = |v: f32| f64::from((v * 256.0).round()) / 256.0;
    let orient = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    // An edge from a to b of a triangle turning this way that owns the pixels right on it.
    let top_left = |a: (f64, f64), b: (f64, f64)| b.1 < a.1 || (b.1 == a.1 && b.0 > a.0);
    for item in items {
        let m = &item.shape;
        let points: Vec<(f64, f64)> =
            item.solid.points.iter().map(|&(x, y)| (snap(m.a * x + m.c * y + m.tx), snap(m.b * x + m.d * y + m.ty))).collect();
        let shade = |c: [f32; 4]| -> [f32; 4] {
            let c: [f32; 4] = std::array::from_fn(|n| (c[n] * item.multiply[n] + item.add[n]).clamp(0.0, 1.0));
            [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
        };
        let straight = |k: u32| item.solid.colors[k as usize].map(|v| f32::from(v) / 255.0);
        for t in item.solid.indices.chunks_exact(3) {
            let (mut i, mut j, k) = (t[0], t[1], t[2]);
            let (mut a, mut b, c) = (points[i as usize], points[j as usize], points[k as usize]);
            let turn = orient(a, b, c);
            if turn == 0.0 {
                continue;
            }
            if turn < 0.0 {
                (a, b, i, j) = (b, a, j, i);
            }
            let turn = turn.abs();
            let x0 = ((a.0.min(b.0).min(c.0) - 0.5).ceil().max(0.0)) as u32;
            let y0 = ((a.1.min(b.1).min(c.1) - 0.5).ceil().max(0.0)) as u32;
            let x1 = ((a.0.max(b.0).max(c.0) - 0.5).floor() + 1.0).clamp(0.0, f64::from(w)) as u32;
            let y1 = ((a.1.max(b.1).max(c.1) - 0.5).floor() + 1.0).clamp(0.0, f64::from(h)) as u32;
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let (ci, cj, ck) = (straight(i), straight(j), straight(k));
            let flat = (ci == cj && cj == ck).then(|| shade(ci));
            let edges = [(b, c, top_left(b, c)), (c, a, top_left(c, a)), (a, b, top_left(a, b))];
            let mut touched = false;
            for y in y0..y1 {
                let row = y as usize * w as usize;
                for x in x0..x1 {
                    let p = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let weights = edges.map(|(from, to, owns)| (orient(from, to, p), owns));
                    if !weights.iter().all(|&(v, owns)| v > 0.0 || (v == 0.0 && owns)) {
                        continue;
                    }
                    let src = flat.unwrap_or_else(|| {
                        // The corners' colours as the GPU spreads them, before the colour transform.
                        let (u, v, s) = ((weights[0].0 / turn) as f32, (weights[1].0 / turn) as f32, (weights[2].0 / turn) as f32);
                        shade(std::array::from_fn(|n| ci[n] * u + cj[n] * v + ck[n] * s))
                    });
                    let below = &mut to.px[row + x as usize];
                    let keep = 1.0 - src[3];
                    let d = below.to_le_bytes();
                    let out: [u8; 4] = std::array::from_fn(|n| ((src[n] + f32::from(d[n]) / 255.0 * keep) * 255.0 + 0.5) as u8);
                    *below = u32::from_le_bytes(out);
                    touched = true;
                }
            }
            if touched {
                let r = PixelRegion { x_min: x0, y_min: y0, x_max: x1, y_max: y1 };
                match &mut area {
                    Some(a) => a.union(r),
                    None => area = Some(r),
                }
            }
        }
    }
    if let Some(r) = area {
        to.mark(r);
    }
    true
}
