//! The C host's calls (host/*.c).

#[link(wasm_import_module = "fx")]
unsafe extern "C" {
    safe fn running() -> u32;
    safe fn free_mb() -> u32;
    safe fn swapped_mb() -> u32;
    safe fn swap_ready() -> u32;
    safe fn swap_set(on: u32) -> u32;
    safe fn swap_bring_back(mb: u32) -> u32;
    fn swap_banner(rgba: *const u8, w: u32, h: u32, x: u32, y: u32);
    fn swap_overlay(state: u32, to: *mut u8) -> u32;
    fn key_read(to: *mut u32) -> u32;
    safe fn mouse_open() -> u32;
    fn mouse_read(to: *mut i32) -> u32;
    fn pad_read(index: u32, to: *mut i32) -> u32;
    fn audio_queue(samples: *const f32, frames: u32);
    safe fn texture_create(w: u32, h: u32) -> u32;
    safe fn texture_destroy(id: u32);
    fn texture_write(id: u32, x: u32, y: u32, w: u32, h: u32, data: *const u8, pitch: u32);
    #[link_name = "yuv_to_rgba"]
    fn convert_yuv(y: *const u8, u: *const u8, v: *const u8, w: u32, h: u32, to: *mut u8);
    fn texture_read(id: u32, x: u32, y: u32, w: u32, h: u32, to: *mut u8) -> u32;
    fn mesh_create(vertices: *const u32, count: u32, indices: *const u32, indices: u32) -> u32;
    safe fn mesh_destroy(id: u32);
    safe fn set_samples(count: u32);
    fn execute(words: *const u32, count: u32);
    safe fn present();
    #[cfg(feature = "probe")]
    fn ticks() -> u64;
    fn blend_rows(to: *mut u32, to_pitch: u32, from: *const u32, from_pitch: u32, w: u32, h: u32, opaque: u32);
    fn jit_compile(asked: *const u32, entries: *mut u32) -> u32;
    fn jit_run(entry: u32, frame: *mut u8, used: u32, branches: *mut u32) -> u64;
    fn jit_reset(layout: *const u32, functions: *const u32);
    fn jit_called(place: u32, entry: u32);
    safe fn jit_used() -> u32;
    fn http_get(url: *const u8, url_len: u32, path: *const u8, path_len: u32, progress: *const u32, handle: *mut u32) -> i32;
    safe fn http_size(handle: u32) -> u32;
    fn http_take(handle: u32, to: *mut u8);
    fn http_post(url: *const u8, url_len: u32, body: *const u8, body_len: u32) -> i32;
}

/// Blends `h` rows of `w` pixels of `from` over `to`'s, premultiplied, with the host's vectors: the rows are
/// `from_stride` and `to_stride` pixels apart.
pub fn blend_over(to: &mut [u32], to_stride: usize, from: &[u32], from_stride: usize, w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }
    assert!(to.len() >= (h - 1) * to_stride + w && from.len() >= (h - 1) * from_stride + w, "a blend past its pixels");
    // SAFETY: the rows are within the slices, as just checked, and of different pictures.
    unsafe { blend_rows(to.as_mut_ptr(), to_stride as u32 * 4, from.as_ptr(), from_stride as u32 * 4, w as u32, h as u32, 0) }
}

/// Has Ruffle blend pictures with the host's code.
pub fn blend_natively() {
    ruffle_core::set_blend_rows(blend_rows);
    #[cfg(feature = "probe")]
    ruffle_core::probe::set_clock(ticks);
}

/// Whether the game that starts next is recompiled.
pub fn recompile(on: bool) {
    ruffle_core::set_recompiler(on.then_some(ruffle_core::Machine { compile: jit_compile, run: jit_run, reset: jit_reset, called: jit_called }));
}
/// What the recompiler has done, for the log, if it's on.
pub fn recompiled() -> Option<String> {
    ruffle_core::recompiler_stats().map(|(done, refused)| {
        format!("{done} methods recompiled to {} KB, {refused} couldn't be", jit_used() / 1024)
    })
}

pub fn is_running() -> bool {
    running() != 0
}

/// A controller: sticks from -1 to 1 with down positive, triggers from 0 to 1, and buttons as bits.
#[derive(Clone, Copy, Default)]
pub struct Pad {
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub triggers: (f32, f32),
    pub buttons: u32,
    /// Where on the screen to put the pointer, from a PC test's controller (host/platform_linux.c's FPX_PAD scripts):
    /// buttons with POINT_AT set, and the left stick's numbers as pixels. A real controller's buttons never have that
    /// bit.
    pub point_at: Option<(f32, f32)>,
}
pub const POINT_AT: u32 = 1 << 31;
pub mod button {
    pub const A: u32 = 1;
    pub const B: u32 = 1 << 1;
    pub const X: u32 = 1 << 2;
    pub const Y: u32 = 1 << 3;
    pub const BACK: u32 = 1 << 4;
    pub const START: u32 = 1 << 6;
    pub const LS: u32 = 1 << 7;
    pub const RS: u32 = 1 << 8;
    pub const LB: u32 = 1 << 9;
    pub const RB: u32 = 1 << 10;
    pub const UP: u32 = 1 << 11;
    pub const DOWN: u32 = 1 << 12;
    pub const LEFT: u32 = 1 << 13;
    pub const RIGHT: u32 = 1 << 14;
    // The host has no more; input.rs adds the triggers.
    pub const LT: u32 = 1 << 15;
    pub const RT: u32 = 1 << 16;
}

/// The four controllers, apart and as one.
#[derive(Clone, Copy, Default)]
pub struct Pads {
    pub each: [Pad; 4],
    pub all: Pad,
}
impl std::ops::Deref for Pads {
    type Target = Pad;
    fn deref(&self) -> &Pad {
        &self.all
    }
}
pub fn read_pads() -> Pads {
    let stick = |x: i32, y: i32| {
        let (x, y) = (x as f32 / 32767.0, y as f32 / 32767.0);
        let length = (x * x + y * y).sqrt();
        const DEAD: f32 = 0.24;
        if length < DEAD {
            return (0.0, 0.0);
        }
        let scale = ((length - DEAD) / (1.0 - DEAD)).min(1.0) / length;
        (x * scale, y * scale)
    };
    let mut pads = Pads::default();
    for index in 0..4 {
        let mut state = [0i32; 7];
        if unsafe { pad_read(index as u32, state.as_mut_ptr()) } == 0 {
            continue;
        }
        let pad = &mut pads.each[index];
        let point_at = (state[6] as u32 & POINT_AT != 0).then(|| (state[0] as f32, state[1] as f32));
        *pad = Pad {
            left: if point_at.is_some() { (0.0, 0.0) } else { stick(state[0], state[1]) },
            right: stick(state[2], state[3]),
            triggers: (state[4] as f32 / 32767.0, state[5] as f32 / 32767.0),
            buttons: state[6] as u32 & !POINT_AT,
            point_at,
        };
        if pad.triggers.0 > 0.4 {
            pad.buttons |= button::LT;
        }
        if pad.triggers.1 > 0.4 {
            pad.buttons |= button::RT;
        }
        let all = &mut pads.all;
        let larger = |a: (f32, f32), b: (f32, f32)| if b.0.hypot(b.1) > a.0.hypot(a.1) { b } else { a };
        all.left = larger(all.left, pad.left);
        all.right = larger(all.right, pad.right);
        all.triggers = (all.triggers.0.max(pad.triggers.0), all.triggers.1.max(pad.triggers.1));
        all.buttons |= pad.buttons;
    }
    pads
}

/// A key on a USB keyboard going down (again while held, repeating) or up: its Windows virtual key, which Flash's key codes
/// are, and the character it types.
#[derive(Clone, Copy, Debug)]
pub struct Keystroke {
    pub vk: u16,
    pub ch: Option<char>,
    pub down: bool,
}
impl Keystroke {
    /// The character it types, if it's one to type: not Enter, Tab or Backspace's.
    pub fn text(&self) -> Option<char> {
        self.ch.filter(|c| !c.is_control())
    }
}
/// The keys that came since the last time, and the controller's buttons the keys held stand for in the launcher and
/// the menus: the arrows for the D-pad, Enter for A, Escape for B, Tab for X, Space for Y, F1 for Back, Page Up and
/// Down for the bumpers.
#[derive(Default)]
pub struct Keys {
    pub list: Vec<Keystroke>,
    pub buttons: u32,
    /// Home and End held, as the right stick: -1 up, 1 down, for the launcher's details.
    pub scroll: f32,
}
pub mod vk {
    pub const BACKSPACE: u16 = 0x08;
    pub const ENTER: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    pub const PAGE_UP: u16 = 0x21;
    pub const PAGE_DOWN: u16 = 0x22;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const TAB: u16 = 0x09;
    pub const SPACE: u16 = 0x20;
    pub const F1: u16 = 0x70;
}
thread_local!(static KEYS_HELD: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) });
pub fn read_keys() -> Keys {
    let mut keys = Keys::default();
    let mut raw = [0u32; 3];
    while keys.list.len() < 64 && unsafe { key_read(raw.as_mut_ptr()) } != 0 {
        let (vk, flags) = (raw[0] as u16, raw[2]);
        let k = Keystroke { vk, ch: char::from_u32(raw[1]).filter(|&c| c != '\0'), down: flags & 1 != 0 };
        if flags & (1 | 2) != 0 {
            KEYS_HELD.with_borrow_mut(|held| {
                held.retain(|&h| h != vk);
                if k.down {
                    held.push(vk);
                }
            });
        }
        keys.list.push(k);
    }
    KEYS_HELD.with_borrow(|held| {
        for &vk in held {
            keys.buttons |= match vk {
                vk::UP => button::UP,
                vk::DOWN => button::DOWN,
                vk::LEFT => button::LEFT,
                vk::RIGHT => button::RIGHT,
                vk::ENTER => button::A,
                vk::ESCAPE => button::B,
                vk::F1 => button::BACK,
                vk::PAGE_UP => button::LB,
                vk::PAGE_DOWN => button::RB,
                vk::TAB => button::X,
                vk::SPACE => button::Y,
                _ => 0,
            };
            keys.scroll += match vk {
                vk::HOME => -1.0,
                vk::END => 1.0,
                _ => 0.0,
            };
        }
    });
    keys
}
pub const AUDIO_FRAMES: usize = 256;
/// Queues stereo samples at 48 kHz, waiting for room.
pub fn play(samples: &[f32; AUDIO_FRAMES * 2]) {
    unsafe { audio_queue(samples.as_ptr(), AUDIO_FRAMES as u32) }
}

pub fn screen_samples(count: u32) {
    set_samples(count);
}
pub fn run(words: &[u32]) {
    if !words.is_empty() {
        unsafe { execute(words.as_ptr(), words.len() as u32) }
    }
}
pub fn show() {
    present();
}

/// A texture of premultiplied RGBA. Its number is 0 if there was no room, and draws of it are skipped.
#[derive(Debug)]
pub struct Texture {
    pub id: u32,
    pub w: u32,
    pub h: u32,
}
/// The most memory that was ever in use, without textures; it never shrinks.
/// How many MB the console has free, the game's memory and pictures being out of it already.
pub fn memory_free_mb() -> u32 {
    free_mb()
}
/// How many MB of the game's memory are in the swap file on the console's drive, 0 where there's none.
pub fn memory_swapped_mb() -> u32 {
    swapped_mb()
}
/// The swap warning's fixed parts and its digits (`ui::Canvas::swap_bar`), premultiplied RGBA, `w` by `h`, and where it
/// goes, x, y.
pub fn set_swap_banner(rgba: &[u8], w: u32, h: u32, x: u32, y: u32) {
    assert!(rgba.len() >= (w * h * 4) as usize, "a banner past its pixels");
    unsafe { swap_banner(rgba.as_ptr(), w, h, x, y) }
}
/// The swap warning as the host has it now, with its turning sign and meter, if it changed since: `state` 1 while the
/// player shows it, 2 once closed, 0 otherwise (the host draws it over the frame on screen too while the game is stuck).
pub fn swap_overlay_into(state: u32, to: &mut [u8]) -> bool {
    let (w, h) = (crate::ui::SWAP_BAR.0 as usize, crate::ui::SWAP_BAR.1 as usize);
    assert!(to.len() >= w * h * 4, "a swap warning past its pixels");
    unsafe { swap_overlay(state, to.as_mut_ptr()) != 0 }
}
/// Whether there's a swap file on the console's drive for the game's memory, and it's on.
pub fn memory_swap_ready() -> bool {
    swap_ready() != 0
}
static SWAP_THERE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Turns the swap on or off, as the graphics options have it.
pub fn set_swap(on: bool) {
    SWAP_THERE.store(swap_set(on as u32) != 0, std::sync::atomic::Ordering::Relaxed);
}
/// Brings up to `mb` MB back from the swap file where there's room for them, sending none out; the MB still in it.
pub fn memory_bring_back(mb: u32) -> u32 {
    swap_bring_back(mb)
}
/// Whether there's a swap to turn on or off: on the console, with xsdk-edge's.
pub fn swap_there() -> bool {
    SWAP_THERE.load(std::sync::atomic::Ordering::Relaxed)
}
/// The game's memory that's in use, or free but not given back (crate::alloc::park).
pub fn memory_used() -> usize {
    (std::arch::wasm32::memory_size::<0>() << 16) - crate::alloc::parked()
}
thread_local!(static TEXTURE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
/// What all textures take now.
pub fn texture_bytes() -> usize {
    TEXTURE_BYTES.get()
}
/// The fewest pixels a picture has that a part is copied out of before it's read.
const CROPPED_PIXELS: u32 = 256 * 256;
/// The most pixels a picture has that's always written whole.
const WHOLE_PIXELS: u32 = 256 * 256;
impl Texture {
    pub fn new(w: u32, h: u32) -> Self {
        let t = Self { id: texture_create(w, h), w, h };
        TEXTURE_BYTES.set(TEXTURE_BYTES.get() + t.bytes());
        t
    }
    /// About what it takes: the console pads each side to 32.
    fn bytes(&self) -> usize {
        if self.id == 0 { 0 } else { self.w.next_multiple_of(32) as usize * self.h.next_multiple_of(32) as usize * 4 }
    }
    /// One of that size with no memory, as a picture whose pixels were packed away stands for.
    pub fn none(w: u32, h: u32) -> Self {
        Self { id: 0, w, h }
    }
    pub fn with_pixels(w: u32, h: u32, rgba: &[u8]) -> Self {
        let t = Self::new(w, h);
        t.write(0, 0, w, h, rgba, w * 4);
        t
    }
    /// `rgba` starts at the rectangle's first pixel, its rows `pitch` bytes apart.
    pub fn write(&self, x: u32, y: u32, w: u32, h: u32, rgba: &[u8], pitch: u32) {
        if self.id == 0 || w == 0 || h == 0 {
            return;
        }
        assert!(rgba.len() >= ((h - 1) * pitch + w * 4) as usize, "a write past its pixels");
        unsafe { texture_write(self.id, x, y, w, h, rgba.as_ptr(), pitch) }
    }
    /// Writes a part of the whole picture that `rgba` is. The console's GPU writes only whole pictures in right (a
    /// part, it put in the wrong place: Zombotron's ammunition and dead zombies, in stripes), and the CPU writes a part
    /// by reading back each row it touches from the GPU's memory, slowly (Bloons TD 5's screen, a few small parts each
    /// frame, at 4 frames a second); all of each of its 14 screen-sized layers each frame was 7. So a small picture,
    /// or most of one, goes whole; else the part goes whole as a picture of its own, which the GPU draws in place.
    pub fn write_part(&self, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) {
        if w == 0 || h == 0 {
            return;
        }
        if self.w * self.h <= WHOLE_PIXELS || 2 * w * h >= self.w * self.h {
            return self.write(0, 0, self.w, self.h, rgba, self.w * 4);
        }
        let start = (y as usize * self.w as usize + x as usize) * 4;
        let part = Texture::new(w, h);
        if part.id == 0 {
            return self.write(x, y, w, h, &rgba[start..], self.w * 4);
        }
        part.write(0, 0, w, h, &rgba[start..], self.w * 4);
        crate::gfx::replace(self, &part, x, y);
    }
    pub fn read(&self, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w * h * 4) as usize];
        if self.id == 0 || out.is_empty() {
            return out;
        }
        // The console reads all of each row a part is in, from memory slow for the CPU (Bloons TD 5 reads a fourth of
        // its 800x600 map's rows each frame a monkey is held, at 12 frames a second): the GPU copies the part to a
        // picture of its own first, which is read whole.
        if w < self.w && 2 * w * h <= self.w * self.h && self.w * self.h >= CROPPED_PIXELS {
            let part = Texture::new(w, h);
            if part.id != 0 {
                crate::gfx::crop(self, &part, x, y);
                unsafe { texture_read(part.id, 0, 0, w, h, out.as_mut_ptr()) };
                return out;
            }
        }
        unsafe { texture_read(self.id, x, y, w, h, out.as_mut_ptr()) };
        out
    }
}
impl Drop for Texture {
    fn drop(&mut self) {
        if self.id != 0 {
            TEXTURE_BYTES.set(TEXTURE_BYTES.get() - self.bytes());
            texture_destroy(self.id);
        }
    }
}

/// Vertices of x, y and a colour's four bytes, with triangles of them.
/// 0 for none: empty, no room for it, or let go of.
#[derive(Debug)]
pub struct Mesh {
    id: std::cell::Cell<u32>,
}
impl Mesh {
    pub fn new(vertices: &[[u32; 3]], indices: &[u32]) -> Self {
        let id = unsafe { mesh_create(vertices.as_ptr().cast(), vertices.len() as u32, indices.as_ptr(), indices.len() as u32) };
        Self { id: id.into() }
    }
    pub fn none() -> Self {
        Self { id: 0.into() }
    }
    pub fn id(&self) -> u32 {
        self.id.get()
    }
    /// Gives its room back; it draws nothing after.
    pub fn release(&self) {
        let id = self.id.replace(0);
        if id != 0 {
            mesh_destroy(id);
        }
    }
}
impl Drop for Mesh {
    fn drop(&mut self) {
        self.release();
    }
}

/// Blocks until the body is in, or in the file at `path`. Gives the HTTP status, or the host's error below 0.
/// `progress` is bytes so far, bytes in all, and 1 to stop.
pub fn get(url: &str, path: Option<&str>, progress: &[std::sync::atomic::AtomicU32; 3]) -> (i32, Vec<u8>) {
    let mut handle = 0;
    let path = path.unwrap_or("");
    let status = unsafe {
        http_get(url.as_ptr(), url.len() as u32, path.as_ptr(), path.len() as u32, progress.as_ptr().cast(), &mut handle)
    };
    let mut body = Vec::new();
    if handle != 0 {
        body = vec![0; http_size(handle) as usize];
        unsafe { http_take(handle, body.as_mut_ptr()) };
    }
    (status, body)
}

/// Sends `body` as plain text; blocks till it's answered. Gives the HTTP status, or the host's error below 0.
pub fn post(url: &str, body: &[u8]) -> i32 {
    unsafe { http_post(url.as_ptr(), url.len() as u32, body.as_ptr(), body.len() as u32) }
}

/// A video's frame of planar YUV 4:2:0 into RGBA, natively: on any thread, as it only touches what it's given.
pub fn yuv_to_rgba(w: u32, h: u32, yuv: &[u8], rgba: &mut [u8]) {
    let (luma, chroma) = ((w * h) as usize, (w.div_ceil(2) * h.div_ceil(2)) as usize);
    assert!(yuv.len() >= luma + 2 * chroma && rgba.len() >= luma * 4, "a frame past its pixels");
    if luma > 0 {
        unsafe { convert_yuv(yuv.as_ptr(), yuv[luma..].as_ptr(), yuv[luma + chroma..].as_ptr(), w, h, rgba.as_mut_ptr()) }
    }
}

/// A USB mouse's movement since the last time, in its counts (right and down positive), its wheel's notches (away from
/// the player positive), its buttons held (`mouse_button`) and whether one is plugged in. None until the hooks are in, on
/// kernel 17559 only (include/xsdk/mouse.h in xsdk-edge): a mouse plugged in before Flashpoint started isn't seen until
/// it's plugged in again.
#[derive(Clone, Copy, Default)]
pub struct Mouse {
    pub dx: i32,
    pub dy: i32,
    pub wheel: i32,
    pub buttons: u32,
    pub plugged: bool,
}
pub mod mouse_button {
    pub const LEFT: u32 = 1;
    pub const RIGHT: u32 = 2;
    pub const MIDDLE: u32 = 4;
}
thread_local!(static MOUSE_OPEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) });
/// Whether a USB mouse can be used at all, its hooks put in the first time.
pub fn mouse_there() -> bool {
    MOUSE_OPEN.with(|open| *open.get().get_or_insert_with(|| mouse_open() != 0))
}
thread_local!(static MOUSE_PLUGGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
/// Whether a USB mouse was plugged in at the last `read_mouse`.
pub fn mouse_plugged() -> bool {
    MOUSE_PLUGGED.get()
}
pub fn read_mouse() -> Mouse {
    if !mouse_there() {
        return Mouse::default();
    }
    let mut state = [0i32; 5];
    let plugged = unsafe { mouse_read(state.as_mut_ptr()) } != 0;
    MOUSE_PLUGGED.set(plugged);
    Mouse { dx: state[0], dy: state[1], wheel: state[2], buttons: state[3] as u32, plugged }
}
