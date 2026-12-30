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
use std::cell::{Cell, Ref, RefCell};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// What all the copies may take together, in pixels, and the largest picture that gets one: Super House of Dead
/// Ninjas copies its 3100x1001 level onto its screen each frame, then draws on that with the CPU.
const MOST: usize = 8 << 20;
const LARGEST: u32 = 4 << 20;
/// The most pixels a picture has that keeps its pixels as a copy when they're all written.
const WRITTEN_COPY: u32 = 256 * 256;
/// How often a picture may get a new copy after the GPU drew into it.
const TRIES: u8 = 3;
/// After so many parts of a picture were read back from the GPU, it may get one more: a copy costs less than going on.
const READS: u8 = 16;
/// The most pixels the CPU turns or smooths a picture over; past that it's quicker to leave it to the GPU.
const TURNED: u32 = 128 * 128;
thread_local!(static KEPT: Cell<usize> = const { Cell::new(0) });

/// When the console has less than this many MB free, pictures not drawn for `IDLE` give their GPU memory back, their
/// pixels packed in the game's: Zombotron draws each frame of each animation into one, some 3,500, and shows few.
/// Under `SHORT_MB`, those not drawn for `IDLE_SHORT`, and more of them at once: Armor Mayhem makes some 110 pictures
/// of its whole stage as a mission loads, 188 MB, draws into them, then leaves 74 alone. It does so in one frame that
/// took 86 s with the swap, so the time is in milliseconds, not frames, and `make_room` packs within a frame too.
const ROOM_MB: u32 = 100;
const IDLE: Duration = Duration::from_secs(10);
const SHORT_MB: u32 = 48;
const IDLE_SHORT: Duration = Duration::from_secs(3);
/// The most pixels read back from the GPU a frame to pack, which the console's CPU reads at some 40 MB a second; under
/// `SHORT_MB`, `PACK_PIXELS_SHORT`, a picture of 800x500 or so.
const PACK_PIXELS: usize = 48 * 1024;
const PACK_PIXELS_SHORT: usize = 512 * 1024;
/// Larger ones aren't packed: the host may keep them at less than their size.
const PACK_LARGEST: u32 = 1 << 20;
thread_local! {
    static START: Instant = Instant::now();
    static ALL: RefCell<Vec<Weak<Picture>>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<usize> = const { Cell::new(0) };
    /// How many are packed, and the words they take.
    static PACKED: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// Pictures packed away, and the MB they take in the game's memory.
pub fn packed() -> (usize, usize) {
    let (n, words) = PACKED.get();
    (n, words >> 18)
}

/// Milliseconds since the first picture: when each was last drawn or drawn into.
fn now_ms() -> u32 {
    START.with(|start| start.elapsed().as_millis() as u32)
}

/// Once a frame was drawn: packs some of the pictures not drawn for a while, if the console is short of memory.
pub fn after_frame() {
    make_room();
}

/// Packs some of the pictures not drawn for a while, if the console is short of memory: after each frame, and as a
/// picture is made, for a game that makes many in one long frame.
pub fn make_room() {
    let free = crate::host::memory_free_mb();
    if free >= ROOM_MB {
        return;
    }
    let (idle, most) = if free < SHORT_MB { (IDLE_SHORT, PACK_PIXELS_SHORT) } else { (IDLE, PACK_PIXELS) };
    let (now, idle) = (now_ms(), idle.as_millis() as u32);
    ALL.with_borrow_mut(|all| {
        let (mut pixels, mut looked) = (0, 0);
        let mut at = NEXT.get();
        while pixels < most && looked < all.len() {
            if at >= all.len() {
                at = 0;
            }
            looked += 1;
            let Some(p) = all[at].upgrade() else {
                all.swap_remove(at);
                continue;
            };
            at += 1;
            if now.wrapping_sub(p.used.get()) >= idle {
                pixels += p.pack();
            }
        }
        NEXT.set(at);
    });
}

impl Picture {
    /// Packs its pixels away and lets the GPU's memory go. The pixels it had to read back.
    fn pack(&self) -> usize {
        let (w, h) = self.size;
        let id = self.texture.borrow().id;
        if id == 0 || self.packed.borrow().is_some() || self.copy.borrow().is_some() || w * h > PACK_LARGEST {
            return 0;
        }
        let (words, read) = match self.uniform.get() {
            Some(color) => (vec![(w * h) << 1 | 1, color], 0),
            None => {
                let px: Vec<u32> = bytemuck::pod_collect_to_vec(&self.texture.borrow().read(0, 0, w, h));
                (pack(&px), (w * h) as usize)
            }
        };
        PACKED.set((PACKED.get().0 + 1, PACKED.get().1 + words.len()));
        *self.packed.borrow_mut() = Some(words);
        *self.texture.borrow_mut() = Texture::none(w, h);
        read
    }
}

/// Runs of one pixel as the count shifted left with 1, and the pixel; others as the count shifted left, and them.
fn pack(px: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(px.len() / 4);
    let mut i = 0;
    while i < px.len() {
        let mut j = i + 1;
        while j < px.len() && px[j] == px[i] {
            j += 1;
        }
        if j - i >= 3 {
            out.extend([((j - i) as u32) << 1 | 1, px[i]]);
            i = j;
            continue;
        }
        let mut k = i;
        while k < px.len() && !(k + 2 < px.len() && px[k] == px[k + 1] && px[k] == px[k + 2]) {
            k += 1;
        }
        out.push(((k - i) as u32) << 1);
        out.extend_from_slice(&px[i..k]);
        i = k;
    }
    out.shrink_to_fit();
    out
}
fn unpack(words: &[u32], size: usize) -> Vec<u32> {
    let mut px = Vec::with_capacity(size);
    let mut i = 0;
    while i < words.len() {
        let n = (words[i] >> 1) as usize;
        if words[i] & 1 != 0 {
            px.resize(px.len() + n, words[i + 1]);
            i += 2;
        } else {
            px.extend_from_slice(&words[i + 1..i + 1 + n]);
            i += 1 + n;
        }
    }
    px.resize(size, 0);
    px
}
impl Drop for Picture {
    fn drop(&mut self) {
        if let Some(words) = &*self.packed.borrow() {
            PACKED.set((PACKED.get().0 - 1, PACKED.get().1 - words.len()));
        }
    }
}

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
    /// With no memory while the pixels are `packed`.
    texture: RefCell<Texture>,
    size: (u32, u32),
    /// The pixels, run-length coded, while the GPU's memory went to others: see `after_frame`.
    packed: RefCell<Option<Vec<u32>>>,
    /// When it was last drawn or drawn into, by `now_ms`.
    used: Cell<u32>,
    copy: RefCell<Option<Copy>>,
    tries: Cell<u8>,
    reads: Cell<u8>,
    /// The one colour all its pixels are, while it's known: a new BitmapData's copy needs no reading back.
    uniform: Cell<Option<u32>>,
}
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.texture.borrow())
    }
}
impl BitmapHandleImpl for Picture {}
pub fn picture(handle: &BitmapHandle) -> Option<&Picture> {
    (&*handle.0 as &dyn Any).downcast_ref()
}

impl Picture {
    pub fn new(texture: Texture) -> Self {
        let size = (texture.w, texture.h);
        Self {
            texture: RefCell::new(texture),
            size,
            packed: RefCell::new(None),
            used: Cell::new(now_ms()),
            copy: RefCell::new(None),
            tries: Cell::new(0),
            reads: Cell::new(0),
            uniform: Cell::new(None),
        }
    }
    /// One the GPU had no room for: its pixels, or one colour for all, wait packed till there is.
    pub fn waiting(w: u32, h: u32, px: &[u32]) -> Self {
        let p = Self::new(Texture::none(w, h));
        let words = if px.len() == 1 { vec![(w * h) << 1 | 1, px[0]] } else { pack(px) };
        if px.len() == 1 {
            p.uniform.set(Some(px[0]));
        }
        PACKED.set((PACKED.get().0 + 1, PACKED.get().1 + words.len()));
        *p.packed.borrow_mut() = Some(words);
        p
    }
    /// Its handle for Ruffle, with it among those that `after_frame` may pack away.
    pub fn handle(self) -> BitmapHandle {
        let p = Arc::new(self);
        ALL.with_borrow_mut(|all| all.push(Arc::downgrade(&p)));
        BitmapHandle(p)
    }
    /// The texture, given its memory and pixels back if they were packed away.
    fn live(&self) -> Ref<'_, Texture> {
        if self.packed.borrow().is_some() {
            let (w, h) = self.size;
            let t = Texture::new(w, h);
            // Without room it stays packed, and draws of it are skipped till there is.
            if t.id != 0 {
                let words = self.packed.take().unwrap();
                PACKED.set((PACKED.get().0 - 1, PACKED.get().1 - words.len()));
                t.write(0, 0, w, h, bytemuck::cast_slice(&unpack(&words, (w * h) as usize)), w * 4);
                *self.texture.borrow_mut() = t;
            }
        }
        self.texture.borrow()
    }
    /// One whose pixels are all `color`, premultiplied, red in the lowest byte.
    pub fn uniform(texture: Texture, color: u32) -> Self {
        let p = Self::new(texture);
        p.uniform.set(Some(color));
        p
    }
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    /// The texture, with all that's been drawn, for the GPU to read.
    pub fn texture(&self) -> Ref<'_, Texture> {
        self.used.set(now_ms());
        let texture = self.live();
        if let Some(c) = &mut *self.copy.borrow_mut()
            && let Some(r) = c.dirty.take()
        {
            texture.write_part(r.x_min, r.y_min, r.width(), r.height(), bytemuck::cast_slice(&c.px));
        }
        texture
    }
    /// The same for the GPU to draw into, which the copy wouldn't have.
    pub fn target(&self) -> Ref<'_, Texture> {
        let texture = self.texture();
        self.copy.take();
        self.uniform.set(None);
        texture
    }
    /// `rgba` is the whole picture, of which `region` changed.
    pub fn write(&self, region: PixelRegion, rgba: &[u8]) {
        let (w, start) = (self.size.0 as usize, (region.y_min * self.size.0 + region.x_min) as usize);
        if region.width() == 0 || region.height() == 0 {
            return;
        }
        self.uniform.set(None);
        // All of a small one new, with no copy: the pixels are the copy, and the CPU can go on drawing and reading
        // there (Bloons TD 5 clears a 175x130 picture, draws a tower's foot into it and tests it against its map, each
        // frame a tower is held: on the GPU each was read back).
        let size = self.size.0 as usize * self.size.1 as usize;
        if self.copy.borrow().is_none()
            && region == PixelRegion::for_whole_size(self.size.0, self.size.1)
            && size <= WRITTEN_COPY as usize
            && KEPT.get() + size <= MOST
            && self.live().id != 0
        {
            self.used.set(now_ms());
            KEPT.set(KEPT.get() + size);
            let mut c = Copy { px: bytemuck::pod_collect_to_vec(&rgba[..size * 4]), dirty: None };
            c.mark(region);
            *self.copy.borrow_mut() = Some(c);
            return;
        }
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
            None => {
                self.used.set(now_ms());
                self.live().write_part(region.x_min, region.y_min, region.width(), region.height(), rgba)
            }
        }
    }
    /// Gives a rectangle's pixels, starting at its first, with the bytes from one row to the next.
    pub fn read(&self, r: PixelRegion, with: impl FnOnce(&[u8], u32)) {
        if let Some(words) = &*self.packed.borrow() {
            let px = unpack(words, (self.size.0 * self.size.1) as usize);
            return with(bytemuck::cast_slice(&px[(r.y_min * self.size.0 + r.x_min) as usize..]), self.size.0 * 4);
        }
        match &*self.copy.borrow() {
            Some(c) => with(bytemuck::cast_slice(&c.px[(r.y_min * self.size.0 + r.x_min) as usize..]), self.size.0 * 4),
            None => {
                self.reads.set(self.reads.get() + 1);
                if self.reads.get() >= READS {
                    self.reads.set(0);
                    self.tries.set(self.tries.get().saturating_sub(1));
                }
                with(&self.texture.borrow().read(r.x_min, r.y_min, r.width(), r.height()), r.width() * 4)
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
        if self.live().id == 0 || w * h > LARGEST || KEPT.get() + size > MOST || (self.tries.get() >= TRIES && self.uniform.get().is_none()) {
            return false;
        }
        let px: Vec<u32> = match self.uniform.get() {
            Some(color) => vec![color; size],
            None => {
                self.tries.set(self.tries.get() + 1);
                bytemuck::pod_collect_to_vec(&self.texture.borrow().read(0, 0, w, h))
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
    // Drawn into, it's no longer all one colour: packing it would keep only that colour.
    target.uniform.set(None);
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
        let (stride, tint) = (s.picture.size.0 as usize, Tint::of(s));
        // Texels one to one, untinted: whole runs of rows at once with the host's vectors. Super House of Dead Ninjas
        // lays a screen-sized picture over its screen each frame, which pixel by pixel was a fifth of its time.
        let first = columns[0] as usize;
        if tint.is_none() && columns.iter().enumerate().all(|(n, &c)| c as usize == first + n) {
            let mut n = 0;
            while n < rows.len() {
                let run = 1 + rows[n + 1..].iter().zip(rows[n] + 1..).take_while(|(r, next)| **r == *next).count();
                let start = (y as usize + n) * w as usize + x as usize;
                let from_start = rows[n] as usize * stride + first;
                crate::host::blend_over(&mut to.px[start..], w as usize, &from.px[from_start..], stride, columns.len(), run);
                n += run;
            }
            to.mark(PixelRegion { x_min: x, y_min: y, x_max: x + columns.len() as u32, y_max: y + rows.len() as u32 });
            continue;
        }
        // Tinted, a row at a time into a line, then blended with the host's vectors. The colours tinted are kept: a
        // tint divides each channel by alpha, and pixel art has few colours (Super House of Dead Ninjas draws strips
        // of its tinted background, 190,000 pixels a frame). Starting all 0 is right: 0 tints to 0.
        if let Some(t) = &tint {
            let mut kept = [(0u32, 0u32); 256];
            let mut line = vec![0u32; columns.len()];
            for (n, row) in rows.iter().enumerate() {
                let source = &from.px[*row as usize * stride..][..stride];
                for (made, column) in line.iter_mut().zip(&columns) {
                    let c = source[*column as usize];
                    let slot = &mut kept[(c.wrapping_mul(0x9E37_79B1) >> 24) as usize];
                    if slot.0 != c {
                        *slot = (c, t.apply(c));
                    }
                    *made = slot.1;
                }
                let start = (y as usize + n) * w as usize + x as usize;
                crate::host::blend_over(&mut to.px[start..], w as usize, &line, line.len(), line.len(), 1);
            }
            to.mark(PixelRegion { x_min: x, y_min: y, x_max: x + columns.len() as u32, y_max: y + rows.len() as u32 });
            continue;
        }
        for (n, row) in rows.iter().enumerate() {
            let source = &from.px[*row as usize * stride..][..stride];
            let start = (y as usize + n) * w as usize + x as usize;
            for (below, column) in to.px[start..start + columns.len()].iter_mut().zip(&columns) {
                let c = source[*column as usize];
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
    /// Which of the two it's counted in: 1 all, 2 small ones'.
    counted: u8,
}
/// What all shapes' triangles kept for the CPU may take, in bytes; and small shapes' once that's taken, as a game's
/// shapes as it starts take it all (Bloons TD 5's), and those drawn into pictures to test them are small: a tower's foot,
/// tested against the map each frame one is held, was drawn on the GPU and read back.
const SOLIDS_MOST: usize = 4 << 20;
const SMALL_SOLIDS_MOST: usize = 2 << 20;
const SMALL_SOLID: usize = 3 * 128;
thread_local!(static SOLIDS_KEPT: Cell<usize> = const { Cell::new(0) });
thread_local!(static SMALL_SOLIDS_KEPT: Cell<usize> = const { Cell::new(0) });
impl Solid {
    pub fn new() -> Self {
        Self { points: Vec::new(), colors: Vec::new(), indices: Vec::new(), counted: 0 }
    }
    fn bytes(&self) -> usize {
        self.points.len() * 8 + self.colors.len() * 4 + self.indices.len() * 4
    }
    /// It, if there's room to keep it.
    pub fn kept(mut self) -> Option<Self> {
        let bytes = self.bytes();
        if self.indices.is_empty() {
            return None;
        }
        if SOLIDS_KEPT.get() + bytes <= SOLIDS_MOST {
            SOLIDS_KEPT.set(SOLIDS_KEPT.get() + bytes);
            self.counted = 1;
        } else if self.indices.len() <= SMALL_SOLID && SMALL_SOLIDS_KEPT.get() + bytes <= SMALL_SOLIDS_MOST {
            SMALL_SOLIDS_KEPT.set(SMALL_SOLIDS_KEPT.get() + bytes);
            self.counted = 2;
        } else {
            return None;
        }
        Some(self)
    }
}
impl Drop for Solid {
    fn drop(&mut self) {
        match self.counted {
            1 => SOLIDS_KEPT.set(SOLIDS_KEPT.get().saturating_sub(self.bytes())),
            2 => SMALL_SOLIDS_KEPT.set(SMALL_SOLIDS_KEPT.get().saturating_sub(self.bytes())),
            _ => {}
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
    target.uniform.set(None);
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
