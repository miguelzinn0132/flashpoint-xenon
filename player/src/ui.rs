//! The launcher, after Flashpoint Launcher's grid: search and sorting above, games on the left, the chosen one's page on
//! the right.

use crate::catalog::{self, Details, Entry, Field, Found, LISTED, PAGE, Query, Sort};
use crate::gfx::{Affine, Draw, HEIGHT, Pass, Square, WIDTH};
use crate::cursor::Cursor;
use crate::host::{Keystroke, Texture, button::*, mouse_button, vk};
use crate::keys::{BACKSPACE, ENTER, ESCAPE, Key};
use crate::menu::{Menu, Outcome};
use crate::library::{self, Install};
use crate::net::{self, Failure, Progress, Workers};
use crate::settings::Settings;
use crate::update;
use crate::text::{Align, Style, Text, style};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub type Color = [f32; 4];
const fn rgb(v: u32) -> Color {
    [(v >> 16 & 255) as f32 / 255.0, (v >> 8 & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, 1.0]
}
const BACK_COLOR: Color = rgb(0x1b1b1d);
pub const PANEL: Color = rgb(0x2d2d30);
const BOX: Color = rgb(0x1e1e20);
pub const EDGE: Color = rgb(0x111113);
pub const FIELD: Color = rgb(0x26262a);
const SELECTED: Color = rgb(0x56565a);
pub const FOCUS: Color = rgb(0x00c3ff);
pub const TITLE: Color = rgb(0xadadb0);
pub const WHITE: Color = rgb(0xf2f2f2);
pub const SOFT: Color = rgb(0xd8d8da);
/// Each player's pointer: white, red, green and blue.
pub const POINTERS: [Color; 4] = [WHITE, rgb(0xff3b30), rgb(0x34c759), rgb(0x2f8cff)];
pub const DIM: Color = rgb(0x85858a);
const FLASH_RED: Color = rgb(0xb5121b);

const COLUMNS: usize = 6;
const GRID: (f32, f32, f32, f32) = (16.0, 48.0, 884.0, 632.0);
const CELL: (f32, f32) = (144.0, 198.0);
const LOGO: f32 = 126.0;
const SIDE: (f32, f32) = (916.0, 348.0);
const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm-.,"];

enum Message {
    Page(u32, usize, Result<Found, Failure>),
    Details(String, Result<Details, Failure>),
    Picture(String, Option<(u32, u32, Vec<u8>)>),
    Installed(Result<(), String>),
    /// A newer release, if any, and whether the player asked.
    Release(Result<Option<update::Release>, String>, bool),
    Updated(Result<(), String>),
    /// The crash report, sent or not.
    CrashSent(Result<(), String>),
}
enum Slot<T> {
    Loading,
    Ready(T),
    Failed(String),
}
struct Picture {
    slot: Slot<Texture>,
    used: u32,
}

#[derive(PartialEq)]
enum Focus {
    Grid,
    Bar(usize),
    /// The chosen game's Play or Download & Play button, atop its details.
    Play,
    /// One of the chosen game's tags.
    Tag(usize),
    /// The chosen game's screenshot, below its details.
    Shot,
}
enum Overlay {
    None,
    /// `caret` is how many letters are before where typing goes.
    Keyboard { row: usize, column: usize, text: Vec<char>, caret: usize },
    Installing(Arc<Install>),
    Notice { title: String, text: String },
    Remove,
    /// Asking before a game's saves are deleted.
    DeleteSaves,
    Menu(Menu),
    /// One of the bar's drop-downs, open, with the choice the cursor is on.
    Choose { which: usize, at: usize },
    /// The chosen game's screenshot, large.
    Shot,
    /// Asking before the program is closed.
    Quit,
    Update(Update),
    /// The last run failed: asking to send its report, or sending it.
    Crash(crate::crash::Report, bool),
}
/// Looking for a newer version, and putting it in.
enum Update {
    Checking,
    Available(update::Release),
    /// This is the newest; its notes are shown.
    Latest(update::Release),
    Downloading(Arc<Progress>, String),
    /// Put in; it's used from the next start.
    Done(String),
}
/// Which games the list has: all of Flashpoint's, those on the console, the player's favorites or a collection's.
#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Installed,
    Favorites,
    /// One of catalog::collections().
    Collection(usize),
}
impl Show {
    /// In the order the drop-down has them.
    fn every() -> Vec<Self> {
        let mut out = vec![Self::All, Self::Installed, Self::Favorites];
        out.extend((0..catalog::collections().len()).map(Self::Collection));
        out
    }
    fn label(self) -> &'static str {
        match self {
            Self::All => "All games",
            Self::Installed => "Installed",
            Self::Favorites => "Favorites",
            Self::Collection(n) => catalog::collections()[n].0,
        }
    }
}
/// The bar's drop-downs, by their place on it.
const SORT_BOX: usize = 1;
const ORDER_BOX: usize = 2;
const SHOW_BOX: usize = 3;
const UPDATE_BOX: usize = 4;
const OPTIONS_BOX: usize = 5;
const BOXES: [(f32, f32); 6] = [(16.0, 260.0), (284.0, 130.0), (422.0, 112.0), (542.0, 300.0), (871.0, 28.0), (SIDE.0, 100.0)];
/// A drop-down's rows.
const ROW: f32 = 28.0;

/// What a tag's search took the place of, for B to go back to.
struct Before {
    text: String,
    filter: Option<(Field, String)>,
    show: Show,
    selected: usize,
    scroll: f32,
}
/// What main.rs does next.
pub enum Action {
    None,
    Play(Entry),
    Quit,
}

pub struct Canvas {
    pub square: Square,
    pub text: Text,
    flash: Texture,
    extreme: Texture,
}
impl Canvas {
    pub fn new() -> Self {
        Self { square: Square::new(), text: Text::new(), flash: flash_badge(), extreme: extreme_badge() }
    }
    pub fn fill(&self, p: &mut Pass, x: f32, y: f32, w: f32, h: f32, color: Color) {
        p.draw(&self.square.fill(Affine::rect(x, y, w, h), color));
    }
    pub fn frame(&self, p: &mut Pass, x: f32, y: f32, w: f32, h: f32, t: f32, color: Color) {
        self.fill(p, x - t, y - t, w + 2.0 * t, t, color);
        self.fill(p, x - t, y + h, w + 2.0 * t, t, color);
        self.fill(p, x - t, y, t, h, color);
        self.fill(p, x + w, y, t, h, color);
    }
    #[expect(clippy::too_many_arguments)]
    pub fn write(&mut self, p: &mut Pass, text: &str, s: Style, x: f32, y: f32, width: f32, color: Color) -> (f32, f32) {
        self.text.draw(p, &self.square, text, s, x, y, width, color)
    }
    /// A picture in a box, whole and centred.
    fn fit(&self, p: &mut Pass, t: &Texture, x: f32, y: f32, w: f32, h: f32) {
        let scale = (w / t.w as f32).min(h / t.h as f32);
        let (tw, th) = (t.w as f32 * scale, t.h as f32 * scale);
        p.draw(&self.square.image(Affine::rect(x + (w - tw) / 2.0, y + (h - th) / 2.0, tw, th), t, [1.0; 4]));
    }
    fn button(&mut self, p: &mut Pass, text: &str, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.fill(p, x - 2.0, y - 2.0, w + 4.0, h + 4.0, rgb(0x0d4f66));
        self.fill(p, x, y, w, h, color);
        let s = style(28).align(Align::Center);
        let ty = y + (h - s.line_height()) / 2.0;
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (1.0, 2.0)] {
            self.write(p, text, s, x + dx, ty + dy, w, rgb(0x27505e));
        }
        self.write(p, text, s, x, ty, w, WHITE);
    }
    /// The game's pointer: an arrow of two triangles' worth of slanted strips.
    pub fn pointer(&self, p: &mut Pass, x: f32, y: f32, fill: Color) {
        for (grow, color) in [(2.0, rgb(0x000000)), (0.0, fill)] {
            for i in 0..16 {
                let i = i as f32;
                self.fill(p, x - grow * 0.5 + 1.0, y + i + 1.0 - grow * 0.5, i * 0.7 + 1.0 + grow, 1.0 + grow, color);
            }
        }
    }
    pub fn fps(&mut self, p: &mut Pass, fps: u32) {
        self.fill(p, 12.0, 10.0, 84.0, 28.0, [0.0, 0.0, 0.0, 0.6]);
        self.write(p, &format!("{fps} FPS"), style(20).bold().align(Align::Center), 12.0, 12.0, 84.0, rgb(0x7CFC3A));
    }
    /// While some of the game's memory is in the swap file: it goes at the drive's speed.
    /// Where the swap warning's close button is, x, y, width and height, with the game's top at `top`.
    pub fn swap_close(top: f32) -> (f32, f32, f32, f32) {
        (924.0, top + 12.0, 26.0, 26.0)
    }
    /// The swap warning's fixed parts at x, y, `SWAP_BAR` wide and high, opaque, and under them a row of
    /// `SWAP_GLYPHS` high on nothing: the digits 0 to 9 in cells `SWAP_DIGIT` wide, then " MB". The host draws in the
    /// sign left of the line, the meter's fill and its MB right of it (host/platform_xenon.c, with the same layout).
    pub fn swap_bar(&mut self, p: &mut Pass, x: f32, y: f32) {
        self.fill(p, x, y, SWAP_BAR.0, SWAP_BAR.1, [0.07, 0.07, 0.07, 1.0]);
        self.write(p, "Memory near full, using swap, it may be very slow", style(18).bold().align(Align::Center), x + 36.0, y + 4.0, 554.0, rgb(0xFFC83A));
        self.fill(p, x + 594.0, y + 2.0, 26.0, 26.0, [1.0, 1.0, 1.0, 0.15]);
        self.write(p, "X", style(18).bold().align(Align::Center), x + 594.0, y + 4.0, 26.0, WHITE);
        self.fill(p, x + 36.0, y + 35.0, 400.0, 12.0, [1.0, 1.0, 1.0, 0.35]);
        self.fill(p, x + 37.0, y + 36.0, 398.0, 10.0, [0.07, 0.07, 0.07, 1.0]);
        let glyphs = y + SWAP_BAR.1;
        for d in 0..10 {
            self.write(p, &d.to_string(), style(16).bold().align(Align::Center), x + d as f32 * SWAP_DIGIT, glyphs + 2.0, SWAP_DIGIT, WHITE);
        }
        self.write(p, " MB", style(16).bold(), x + 10.0 * SWAP_DIGIT, glyphs + 2.0, 40.0, WHITE);
    }
    /// Where the bar goes, with the game's top at `top`.
    pub fn swap_bar_at(top: f32) -> (f32, f32) {
        (330.0, top + 10.0)
    }
    /// The warning as the host has it (`host::swap_overlay_into`), its X lit while pointed at.
    pub fn swap_warning(&mut self, p: &mut Pass, top: f32, picture: &Texture, hover: bool) {
        let (bx, by) = Self::swap_bar_at(top);
        p.draw(&Draw { sampler: 0, ..self.square.image(Affine::rect(bx, by, SWAP_BAR.0, SWAP_BAR.1), picture, [1.0; 4]) });
        if hover {
            let (x, y, w, h) = Self::swap_close(top);
            self.fill(p, x, y, w, h, [1.0, 0.78, 0.23, 1.0]);
            self.write(p, "X", style(18).bold().align(Align::Center), x, y + 2.0, w, rgb(0x000000));
        }
    }
    pub fn loading(&mut self, p: &mut Pass, title: &str, line: &str) {
        self.fill(p, 0.0, 0.0, WIDTH, HEIGHT, BACK_COLOR);
        self.write(p, title, style(30).bold().align(Align::Center), 140.0, 310.0, 1000.0, WHITE);
        self.write(p, line, style(18).align(Align::Center), 140.0, 358.0, 1000.0, TITLE);
    }
}
/// The swap warning's bar, wide and high; the row of its digits under it, high, and a digit's cell, wide.
pub const SWAP_BAR: (f32, f32) = (622.0, 54.0);
pub const SWAP_GLYPHS: f32 = 22.0;
pub const SWAP_DIGIT: f32 = 14.0;
/// Flashpoint's mark of NSFW games.
fn extreme_badge() -> Texture {
    let data = include_bytes!("../../assets/extreme.png");
    let picture = image::load_from_memory(data).expect("a picture of the build's own").into_rgba8();
    Texture::with_pixels(picture.width(), picture.height(), &premultiplied(picture))
}
fn premultiplied(mut rgba: image::RgbaImage) -> Vec<u8> {
    for px in rgba.pixels_mut() {
        let a = u32::from(px.0[3]);
        for c in &mut px.0[..3] {
            *c = (u32::from(*c) * a / 255) as u8;
        }
    }
    rgba.into_raw()
}
/// A white italic f on Flash's red.
fn flash_badge() -> Texture {
    const N: u32 = 48;
    let mut px = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let mut cover = 0;
            for s in 0..16 {
                let (u, v) = ((x as f32 + (s % 4) as f32 / 4.0) / N as f32, (y as f32 + (s / 4) as f32 / 4.0) / N as f32);
                // An S of a stem, from the lower left to the upper right, and a bar to its right.
                let t = (v - 0.5) / 0.7;
                let stem = 0.5 - 0.15 * t - 1.6 * t * t * t;
                let on = t.abs() < 0.5 && (u - stem).abs() < 0.065 + 0.45 * t * t
                    || (0.47..0.58).contains(&v) && (0.45..0.70).contains(&u);
                cover += on as u32;
            }
            let k = cover as f32 / 16.0;
            let shade = 1.1 - 0.35 * y as f32 / N as f32;
            let at = ((y * N + x) * 4) as usize;
            for c in 0..3 {
                px[at + c] = ((FLASH_RED[c] * shade * (1.0 - k) + k).min(1.0) * 255.0) as u8;
            }
            px[at + 3] = 255;
        }
    }
    Texture::with_pixels(N, N, &px)
}

pub struct Browser {
    workers: Workers,
    sender: Sender<Message>,
    messages: Receiver<Message>,
    /// Counts searches, so a late answer to an old one is dropped.
    search: u32,
    text: String,
    filter: Option<(Field, String)>,
    before: Vec<Before>,
    pages: HashMap<usize, Slot<Vec<Entry>>>,
    total: Option<usize>,
    show: Show,
    installed: Vec<Entry>,
    /// Whether NSFW games are shown, installed ones too.
    nsfw: bool,
    /// NSFW games that only their own page told of.
    extreme: HashSet<String>,
    selected: usize,
    scroll: f32,
    focus: Focus,
    overlay: Overlay,
    details: HashMap<String, Slot<Details>>,
    details_scroll: f32,
    details_height: f32,
    /// How far down an update's notes are scrolled, and how tall they are.
    notes_scroll: f32,
    notes_height: f32,
    /// How fast what's being downloaded comes.
    meter: Meter,
    /// How much of the details shows at once.
    details_room: f32,
    pictures: HashMap<String, Picture>,
    rested: Instant,
    frame: u32,
    installing: Option<Entry>,
    play: Option<Entry>,
    quit: bool,
    /// A newer release found, for the bar's button to offer.
    newer: Option<update::Release>,
}

fn load_picture(url: &str, name: &str, largest: u32) -> Option<(u32, u32, Vec<u8>)> {
    let path = format!("/cache/{name}.jpg");
    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(_) => {
            let d = net::get(url, None, &Progress::default()).ok()?;
            let _ = std::fs::write(&path, &d);
            d
        }
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(5000);
    limits.max_image_height = Some(5000);
    limits.max_alloc = Some(40 << 20);
    reader.limits(limits);
    let Ok(picture) = reader.decode() else {
        let _ = std::fs::remove_file(&path);
        return None;
    };
    let picture = if picture.width().max(picture.height()) > largest { picture.thumbnail(largest, largest) } else { picture };
    Some((picture.width(), picture.height(), premultiplied(picture.into_rgba8())))
}

impl Browser {
    pub fn new(workers: Workers, settings: &Settings) -> Self {
        let (sender, messages) = channel();
        let _ = std::fs::create_dir("/cache");
        let mut b = Self {
            workers,
            sender,
            messages,
            search: 0,
            text: String::new(),
            filter: None,
            before: Vec::new(),
            pages: HashMap::new(),
            total: None,
            show: Show::All,
            installed: library::list(),
            nsfw: false,
            extreme: HashSet::new(),
            selected: 0,
            scroll: 0.0,
            focus: Focus::Grid,
            overlay: Overlay::None,
            details: HashMap::new(),
            details_scroll: 0.0,
            details_height: 0.0,
            notes_scroll: 0.0,
            notes_height: 0.0,
            meter: Meter::default(),
            details_room: 560.0,
            pictures: HashMap::new(),
            rested: Instant::now(),
            frame: 0,
            installing: None,
            play: None,
            quit: false,
            newer: None,
        };
        b.new_search(settings);
        // The last run failed: before anything else, whether to send what its log said.
        if let Some(report) = crate::crash::pending() {
            b.overlay = Overlay::Crash(report, false);
        }
        // Whether there's a newer version, asked once at the start.
        b.check_update(false);
        b
    }
    /// Looks for a newer release; with `asked`, saying what's found.
    fn check_update(&mut self, asked: bool) {
        if asked {
            self.overlay = Overlay::Update(Update::Checking);
        }
        let sender = self.sender.clone();
        self.workers.run(move || {
            let _ = sender.send(Message::Release(update::latest(), asked));
        });
    }
    pub fn notice(&mut self, title: &str, text: &str) {
        self.overlay = Overlay::Notice { title: title.into(), text: text.into() };
    }
    /// The launcher's pictures go while a game has the memory.
    pub fn rest(&mut self) {
        self.pictures.clear();
    }
    fn query(&self, settings: &Settings) -> Query {
        let ids = match self.show {
            Show::Favorites => Some(settings.favorites.clone().into()),
            Show::Collection(n) => Some(catalog::collections()[n].1.clone()),
            Show::All | Show::Installed => None,
        };
        Query { text: self.text.clone(), filter: self.filter.clone(), sort: settings.sort, descending: settings.descending, nsfw: settings.nsfw, ids }
    }
    fn installed_only(&self) -> bool {
        self.show == Show::Installed
    }
    /// A drop-down's choices, and which is chosen now.
    fn choices(&self, which: usize, settings: &Settings) -> (Vec<String>, usize) {
        match which {
            SORT_BOX => (Sort::ALL.iter().map(|s| s.label().to_string()).collect(), Sort::ALL.iter().position(|s| *s == settings.sort).unwrap_or(0)),
            ORDER_BOX => (vec!["Ascending".into(), "Descending".into()], usize::from(settings.descending)),
            _ => {
                let every = Show::every();
                (every.iter().map(|s| s.label().to_string()).collect(), every.iter().position(|s| *s == self.show).unwrap_or(0))
            }
        }
    }
    fn choose(&mut self, which: usize, n: usize, settings: &mut Settings) {
        match which {
            SORT_BOX => settings.sort = Sort::ALL[n.min(Sort::ALL.len() - 1)],
            ORDER_BOX => settings.descending = n == 1,
            _ => self.show = Show::every().get(n).copied().unwrap_or(Show::All),
        }
        settings.save();
        self.new_search(settings);
    }
    fn new_search(&mut self, settings: &Settings) {
        self.search += 1;
        self.nsfw = settings.nsfw;
        self.pages.clear();
        self.total = None;
        self.select(0);
        self.scroll = 0.0;
        if !self.installed_only() {
            self.want_page(0, settings);
        }
    }
    /// Whether the chosen game's screenshot is here to be looked at.
    fn has_shot(&self) -> bool {
        let Some(entry) = self.entry(self.selected) else { return false };
        matches!(self.pictures.get(&format!("{}-s", entry.id)), Some(Picture { slot: Slot::Ready(_), .. }))
    }
    /// What the chosen game's details can search by.
    fn links(&self) -> Vec<(Field, String)> {
        match self.entry(self.selected).and_then(|e| self.details.get(&e.id)) {
            Some(Slot::Ready(d)) => d.links(),
            _ => Vec::new(),
        }
    }
    /// Games with a tag, among all of Flashpoint's.
    fn search_by(&mut self, filter: (Field, String), settings: &Settings) {
        let (text, scroll) = (std::mem::take(&mut self.text), self.scroll);
        self.before.push(Before { text, filter: self.filter.replace(filter), show: self.show, selected: self.selected, scroll });
        self.show = Show::All;
        self.focus = Focus::Grid;
        self.new_search(settings);
    }
    fn leave_tag(&mut self, settings: &Settings) {
        let Some(b) = self.before.pop() else { return };
        (self.text, self.filter, self.show) = (b.text, b.filter, b.show);
        self.new_search(settings);
        self.select(b.selected);
        self.scroll = b.scroll;
        if !self.installed_only() {
            self.want_page(b.selected / PAGE, settings);
        }
    }
    fn open_keyboard(&mut self) {
        let text: Vec<char> = self.text.chars().collect();
        self.overlay = Overlay::Keyboard { row: 1, column: 0, caret: text.len(), text };
    }
    fn want_page(&mut self, page: usize, settings: &Settings) {
        if self.pages.contains_key(&page) {
            return;
        }
        self.pages.insert(page, Slot::Loading);
        let (query, sender, search) = (self.query(settings), self.sender.clone(), self.search);
        self.workers.run(move || {
            let _ = sender.send(Message::Page(search, page, catalog::search(&query, page)));
        });
    }
    fn shown(&self) -> Vec<&Entry> {
        let text = self.text.trim().to_lowercase();
        self.installed.iter().filter(|e| (self.nsfw || !e.extreme) && e.title.to_lowercase().contains(&text)).collect()
    }
    fn count(&self) -> usize {
        if self.installed_only() { self.shown().len() } else { self.total.unwrap_or(0) }
    }
    fn entry(&self, index: usize) -> Option<Entry> {
        if self.installed_only() {
            return self.shown().get(index).map(|e| (*e).clone());
        }
        match self.pages.get(&(index / PAGE)) {
            Some(Slot::Ready(p)) => p.get(index % PAGE).cloned(),
            _ => None,
        }
    }
    fn select(&mut self, index: usize) {
        self.selected = index;
        self.rested = Instant::now();
        self.details_scroll = 0.0;
    }
    fn receive(&mut self) {
        while let Ok(m) = self.messages.try_recv() {
            match m {
                Message::Page(search, page, result) if search == self.search => {
                    let slot = match result {
                        Ok(found) => {
                            self.total = Some(found.total);
                            Slot::Ready(found.entries)
                        }
                        Err(e) => {
                            eprintln!("page {page}: {e}");
                            Slot::Failed(e.to_string())
                        }
                    };
                    self.pages.insert(page, slot);
                }
                Message::Page(..) => {}
                Message::Details(id, result) => {
                    if result.as_ref().is_ok_and(|d| d.extreme) {
                        self.extreme.insert(id.clone());
                    }
                    self.details.insert(id, result.map_or_else(|e| Slot::Failed(e.to_string()), Slot::Ready));
                }
                Message::Picture(name, pixels) => {
                    let slot = pixels.map_or(Slot::Failed(String::new()), |(w, h, px)| Slot::Ready(Texture::with_pixels(w, h, &px)));
                    self.pictures.insert(name, Picture { slot, used: self.frame });
                }
                Message::Release(result, asked) => {
                    let checking = matches!(self.overlay, Overlay::Update(Update::Checking));
                    match result {
                        Ok(Some(release)) if !release.is_newer => {
                            self.newer = None;
                            if checking {
                                self.notes_scroll = 0.0;
                                self.overlay = if release.notes.is_empty() {
                                    Overlay::Notice { title: "Updates".into(), text: format!("You have the latest version, {}.", update::VERSION) }
                                } else {
                                    Overlay::Update(Update::Latest(release))
                                };
                            }
                        }
                        Ok(Some(release)) => {
                            self.newer = Some(release.clone());
                            if checking || (!asked && matches!(self.overlay, Overlay::None)) {
                                self.notes_scroll = 0.0;
                                self.overlay = Overlay::Update(Update::Available(release));
                            }
                        }
                        Ok(None) if checking => {
                            self.notice("Updates", &format!("You have the latest version, {}.", update::VERSION));
                        }
                        Err(e) if checking => self.notice("Updates couldn't be looked for", &e),
                        Ok(None) | Err(_) => {}
                    }
                }
                Message::CrashSent(result) => match result {
                    Ok(()) => self.notice("Report sent", "Thank you! It helps find what went wrong."),
                    Err(e) => self.notice("The report wasn't sent", &e),
                },
                Message::Updated(result) => {
                    let Overlay::Update(Update::Downloading(_, tag)) = &self.overlay else { continue };
                    let tag = tag.clone();
                    match result {
                        Ok(()) => {
                            self.newer = None;
                            self.overlay = Overlay::Update(Update::Done(tag));
                        }
                        Err(e) if e == Failure::Cancelled.to_string() => self.overlay = Overlay::None,
                        Err(e) => self.notice("The update failed", &format!("{e} The version you have is kept.")),
                    }
                }
                Message::Installed(result) => {
                    let Some(entry) = self.installing.take() else { continue };
                    self.installed = library::list();
                    match result {
                        Ok(()) => {
                            self.overlay = Overlay::None;
                            self.play = Some(entry);
                        }
                        Err(e) if e == Failure::Cancelled.to_string() => self.overlay = Overlay::None,
                        Err(e) => self.notice(&entry.title, &e),
                    }
                }
            }
        }
    }
    fn want_details(&mut self, id: &str) {
        if self.details.contains_key(id) {
            return;
        }
        if self.details.len() > 200 {
            self.details.clear();
        }
        self.details.insert(id.to_string(), Slot::Loading);
        let (id, sender) = (id.to_string(), self.sender.clone());
        self.workers.run(move || {
            let result = catalog::details(&id);
            let _ = sender.send(Message::Details(id, result));
        });
    }
    /// The picture if it's here, asking for it if it isn't and `ask` says to.
    fn picture(&mut self, name: String, url: impl FnOnce() -> String, largest: u32, ask: bool) -> Option<&Texture> {
        if !self.pictures.contains_key(&name) {
            if !ask {
                return None;
            }
            self.pictures.insert(name.clone(), Picture { slot: Slot::Loading, used: self.frame });
            let (url, sender, name) = (url(), self.sender.clone(), name.clone());
            self.workers.run(move || {
                let pixels = load_picture(&url, &name, largest);
                let _ = sender.send(Message::Picture(name, pixels));
            });
        }
        let frame = self.frame;
        let p = self.pictures.get_mut(&name)?;
        p.used = frame;
        match &p.slot {
            Slot::Ready(t) => Some(t),
            _ => None,
        }
    }
    /// Plays a game, downloading it first if it isn't here.
    pub fn begin(&mut self, entry: Entry) {
        if library::installed(&entry.id) {
            self.play = Some(entry);
            return;
        }
        let known = match self.details.get(&entry.id) {
            Some(Slot::Ready(d)) => Some(d.clone()),
            _ => None,
        };
        let install = Arc::new(Install::default());
        self.meter = Meter::default();
        self.overlay = Overlay::Installing(install.clone());
        self.installing = Some(entry.clone());
        let sender = self.sender.clone();
        self.workers.run(move || {
            let details = known.map_or_else(|| catalog::details(&entry.id).map_err(|e| e.to_string()), Ok);
            let _ = sender.send(Message::Installed(details.and_then(|d| library::install(&entry, &d, &install))));
        });
    }

    /// Whether the search's keyboard is open, which takes a USB keyboard's keys as they are (`type_keys`), not as the
    /// controller's buttons.
    pub fn typing(&self) -> bool {
        matches!(self.overlay, Overlay::Keyboard { .. })
    }
    /// A USB keyboard's keys: typed into the search's keyboard, or a letter opens it with that letter.
    pub fn type_keys(&mut self, keys: &[Keystroke], settings: &mut Settings) {
        for k in keys.iter().filter(|k| k.down) {
            match &mut self.overlay {
                Overlay::Keyboard { text, caret, .. } => match type_key(text, caret, k, 60) {
                    Some(true) => {
                        self.text = text.iter().collect();
                        self.overlay = Overlay::None;
                        self.focus = Focus::Grid;
                        self.new_search(settings);
                    }
                    Some(false) => self.overlay = Overlay::None,
                    None => {}
                },
                Overlay::None => {
                    if let Some(c) = k.text().filter(|c| !c.is_whitespace()) {
                        self.open_keyboard();
                        if let Overlay::Keyboard { text, caret, .. } = &mut self.overlay {
                            edit(text, caret, Key::Char(c), 60);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    /// `pressed` has the buttons newly down, with the D-pad and left stick repeating while held.
    pub fn input(&mut self, pressed: u32, details_push: f32, settings: &mut Settings) {
        match &mut self.overlay {
            Overlay::None => {}
            Overlay::Notice { .. } | Overlay::Shot => {
                if pressed & (A | B | START) != 0 {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Installing(install) => {
                if pressed & B != 0 {
                    install.download.stop();
                }
                return;
            }
            Overlay::Remove => {
                if pressed & A != 0
                    && let Some(entry) = self.entry(self.selected)
                {
                    self.overlay = Overlay::None;
                    if let Err(e) = library::remove(&entry.id) {
                        self.notice("It couldn't be removed", &e.to_string());
                    }
                    self.installed = library::list();
                    self.select(self.selected.min(self.count().saturating_sub(1)));
                } else if pressed & B != 0 {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::DeleteSaves => {
                if pressed & A != 0
                    && let Some(entry) = self.entry(self.selected)
                {
                    self.overlay = Overlay::None;
                    if let Err(e) = library::delete_saves(&entry.id) {
                        self.notice("Its saves couldn't be deleted", &e.to_string());
                    }
                } else if pressed & B != 0 {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Quit => {
                if pressed & A != 0 {
                    self.quit = true;
                } else if pressed & B != 0 {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Crash(report, sending) => {
                if *sending {
                    return;
                }
                if pressed & A != 0 {
                    let report = report.clone();
                    self.overlay = Overlay::Crash(report.clone(), true);
                    let sender = self.sender.clone();
                    self.workers.run(move || {
                        let _ = sender.send(Message::CrashSent(crate::crash::send(&report)));
                    });
                } else if pressed & B != 0 {
                    crate::crash::discard();
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Update(state) => {
                // The right stick scrolls the notes.
                self.notes_scroll = (self.notes_scroll + details_push).clamp(0.0, (self.notes_height - NOTES_ROOM).max(0.0));
                match state {
                    Update::Checking if pressed & B != 0 => self.overlay = Overlay::None,
                    Update::Available(release) if pressed & A != 0 => {
                        let (release, progress) = (release.clone(), Arc::new(Progress::default()));
                        self.meter = Meter::default();
                        self.overlay = Overlay::Update(Update::Downloading(progress.clone(), release.tag.clone()));
                        let sender = self.sender.clone();
                        self.workers.run(move || {
                            let _ = sender.send(Message::Updated(update::install(&release, &progress)));
                        });
                    }
                    Update::Downloading(progress, _) if pressed & B != 0 => progress.stop(),
                    Update::Done(_) if pressed & A != 0 => self.quit = true,
                    Update::Available(_) | Update::Done(_) if pressed & B != 0 => self.overlay = Overlay::None,
                    Update::Latest(_) if pressed & (A | B) != 0 => self.overlay = Overlay::None,
                    _ => {}
                }
                return;
            }
            Overlay::Choose { which, at } => {
                let which = *which;
                let count = match which {
                    SORT_BOX => Sort::ALL.len(),
                    ORDER_BOX => 2,
                    _ => Show::every().len(),
                };
                if pressed & UP != 0 {
                    *at = (*at + count - 1) % count;
                }
                if pressed & DOWN != 0 {
                    *at = (*at + 1) % count;
                }
                if pressed & LB != 0 {
                    *at = at.saturating_sub(5);
                }
                if pressed & RB != 0 {
                    *at = (*at + 5).min(count - 1);
                }
                let at = *at;
                if pressed & A != 0 {
                    self.overlay = Overlay::None;
                    self.choose(which, at, settings);
                } else if pressed & (B | START | BACK) != 0 {
                    self.overlay = Overlay::None;
                }
                return;
            }
            Overlay::Menu(menu) => {
                let game = menu.game_id().map(str::to_string);
                match menu.input(pressed, settings) {
                    Outcome::Close => self.overlay = Overlay::None,
                    Outcome::Play => {
                        self.overlay = Overlay::None;
                        if let Some(entry) = self.entry(self.selected) {
                            self.begin(entry);
                        }
                    }
                    Outcome::Remove => self.overlay = Overlay::Remove,
                    Outcome::Favorite => {
                        if let Some(id) = game {
                            settings.toggle_favorite(&id);
                            if self.show == Show::Favorites {
                                let at = self.selected;
                                self.new_search(settings);
                                self.select(at);
                            }
                        }
                    }
                    Outcome::DeleteSaves => self.overlay = Overlay::DeleteSaves,
                    // From the options of every game: the launcher's own exit.
                    Outcome::Exit => self.quit = true,
                    Outcome::Nsfw => {
                        settings.nsfw = !settings.nsfw;
                        settings.save();
                        self.new_search(settings);
                    }
                    _ => {}
                }
                return;
            }
            Overlay::Keyboard { row, column, text, caret } => {
                if pressed & LB != 0 {
                    *caret = caret.saturating_sub(1);
                }
                if pressed & RB != 0 {
                    *caret = (*caret + 1).min(text.len());
                }
                if let Some(key) = keyboard_input(pressed, row, column) {
                    match key {
                        Key::Char(_) | BACKSPACE => edit(text, caret, key, 60),
                        ENTER => {
                            self.text = text.iter().collect();
                            self.overlay = Overlay::None;
                            self.focus = Focus::Grid;
                            self.new_search(settings);
                        }
                        ESCAPE => self.overlay = Overlay::None,
                        _ => {}
                    }
                }
                return;
            }
        }
        self.details_scroll = (self.details_scroll + details_push).clamp(0.0, (self.details_height - self.details_room).max(0.0));
        // On the search bar with a search, Y clears it instead.
        let searched = !self.text.is_empty() || self.filter.is_some();
        if pressed & Y != 0 && !(self.focus == Focus::Bar(0) && searched) {
            self.open_keyboard();
            return;
        }
        if pressed & (START | BACK) != 0 {
            self.overlay = Overlay::Menu(Menu::every_game());
            return;
        }
        match self.focus {
            Focus::Bar(at) => {
                if pressed & LEFT != 0 {
                    self.focus = Focus::Bar(at.saturating_sub(1));
                }
                if pressed & RIGHT != 0 {
                    self.focus = Focus::Bar((at + 1).min(OPTIONS_BOX));
                }
                if pressed & (DOWN | B) != 0 {
                    self.focus = Focus::Grid;
                }
                let searched = !self.text.is_empty() || self.filter.is_some();
                if pressed & Y != 0 && at == 0 && searched {
                    // Clears the search, without the keyboard.
                    self.text.clear();
                    self.filter = None;
                    self.new_search(settings);
                } else if pressed & A != 0 && at == UPDATE_BOX {
                    match self.newer.clone() {
                        Some(release) => {
                            self.notes_scroll = 0.0;
                            self.overlay = Overlay::Update(Update::Available(release));
                        }
                        None => self.check_update(true),
                    }
                } else if pressed & A != 0 && at == OPTIONS_BOX {
                    self.overlay = Overlay::Menu(Menu::every_game());
                } else if pressed & A != 0 && at == 0 {
                    self.open_keyboard();
                } else if pressed & A != 0 {
                    let at_choice = self.choices(at, settings).1;
                    self.overlay = Overlay::Choose { which: at, at: at_choice };
                }
            }
            Focus::Tag(at) => {
                let tags = self.links();
                if tags.is_empty() || pressed & (LEFT | B | RS) != 0 {
                    self.focus = Focus::Grid;
                } else if pressed & UP != 0 && at == 0 {
                    self.focus = Focus::Play;
                } else if pressed & UP != 0 {
                    self.focus = Focus::Tag(at - 1);
                } else if pressed & DOWN != 0 && at + 1 >= tags.len() && self.has_shot() {
                    self.focus = Focus::Shot;
                } else if pressed & DOWN != 0 {
                    self.focus = Focus::Tag((at + 1).min(tags.len() - 1));
                } else if pressed & A != 0 {
                    self.search_by(tags[at.min(tags.len() - 1)].clone(), settings);
                }
            }
            Focus::Shot => {
                let tags = self.links().len();
                if pressed & (LEFT | B | RS) != 0 || !self.has_shot() {
                    self.focus = Focus::Grid;
                } else if pressed & UP != 0 && tags > 0 {
                    self.focus = Focus::Tag(tags - 1);
                } else if pressed & UP != 0 {
                    self.focus = Focus::Play;
                } else if pressed & A != 0 {
                    self.overlay = Overlay::Shot;
                }
            }
            Focus::Play => {
                if pressed & (LEFT | B | RS) != 0 {
                    self.focus = Focus::Grid;
                } else if pressed & DOWN != 0 && !self.links().is_empty() {
                    self.focus = Focus::Tag(0);
                    self.details_scroll = 0.0;
                } else if pressed & DOWN != 0 && self.has_shot() {
                    self.focus = Focus::Shot;
                } else if pressed & A != 0 {
                    if let Some(entry) = self.entry(self.selected) {
                        self.begin(entry);
                    }
                }
            }
            Focus::Grid => {
                let (count, at) = (self.count(), self.selected);
                let at_edge = at % COLUMNS == COLUMNS - 1 || at + 1 >= count;
                if (pressed & RS != 0 || pressed & RIGHT != 0 && at_edge) && self.entry(at).is_some() {
                    self.focus = Focus::Play;
                    self.details_scroll = 0.0;
                    return;
                }
                if pressed & B != 0 {
                    if self.before.is_empty() {
                        self.overlay = Overlay::Quit;
                        return;
                    }
                    self.leave_tag(settings);
                    return;
                }
                let mut to = at;
                if pressed & LEFT != 0 && at % COLUMNS > 0 {
                    to = at - 1;
                }
                if pressed & RIGHT != 0 && at % COLUMNS < COLUMNS - 1 {
                    to = at + 1;
                }
                if pressed & UP != 0 {
                    if at < COLUMNS {
                        self.focus = Focus::Bar(0);
                        return;
                    }
                    to = at - COLUMNS;
                }
                if pressed & DOWN != 0 && at / COLUMNS < count.saturating_sub(1) / COLUMNS {
                    to = at + COLUMNS;
                }
                if pressed & LB != 0 {
                    to = at.checked_sub(COLUMNS * 3).unwrap_or(at % COLUMNS);
                }
                if pressed & RB != 0 {
                    to = at + COLUMNS * 3;
                }
                to = to.min(count.saturating_sub(1));
                if to != at {
                    self.select(to);
                }
                let entry = self.entry(self.selected);
                if pressed & A != 0 {
                    match entry {
                        Some(entry) => self.begin(entry),
                        // A page that failed is asked for again.
                        None => {
                            self.pages.retain(|_, p| !matches!(p, Slot::Failed(_)));
                            self.want_page(self.selected / PAGE, settings);
                        }
                    }
                } else if pressed & X != 0
                    && let Some(e) = entry
                {
                    self.overlay = Overlay::Menu(Menu::of_game(&e.id, &e.title, library::installed(&e.id), library::has_saves(&e.id)));
                }
            }
        }
    }

    /// A USB mouse: a click on a game picks it and a click on the one picked plays it, a right click on one opens its
    /// options, a click on anything else chooses it, and a right click elsewhere goes back. The wheel turns the
    /// games' pages, or scrolls the details or notes it's over. The controller's buttons that stand for it, for `input`.
    pub fn mouse(&mut self, cursor: &Cursor) -> u32 {
        if let Overlay::Menu(menu) = &mut self.overlay {
            return menu.mouse(cursor);
        }
        let mut press = 0;
        if cursor.wheel != 0 {
            let notches = cursor.wheel as f32;
            match scroll_at(cursor.at) {
                Some(Hit::Details) => self.details_scroll = (self.details_scroll - notches * 60.0).clamp(0.0, (self.details_height - self.details_room).max(0.0)),
                Some(Hit::Notes) => self.notes_scroll = (self.notes_scroll - notches * 60.0).clamp(0.0, (self.notes_height - NOTES_ROOM).max(0.0)),
                Some(Hit::Grid) if matches!(self.overlay, Overlay::None) => {
                    self.focus = Focus::Grid;
                    press |= if cursor.wheel > 0 { LB } else { RB };
                }
                Some(Hit::List) => press |= if cursor.wheel > 0 { UP } else { DOWN },
                _ => {}
            }
        }
        let under = hit_at(cursor.at);
        if cursor.pressed & mouse_button::LEFT != 0 {
            press |= match under {
                Some(Hit::Press(buttons)) => buttons,
                Some(Hit::Tile(n)) if self.focus == Focus::Grid && self.selected == n => A,
                Some(Hit::Tile(n)) => {
                    self.focus = Focus::Grid;
                    self.select(n);
                    0
                }
                Some(Hit::Bar(n)) => {
                    self.focus = Focus::Bar(n);
                    A
                }
                Some(Hit::Play) => {
                    self.focus = Focus::Play;
                    A
                }
                Some(Hit::Tag(n)) => {
                    self.focus = Focus::Tag(n);
                    A
                }
                Some(Hit::Shot) => {
                    self.focus = Focus::Shot;
                    A
                }
                Some(Hit::Choice(n)) => match &mut self.overlay {
                    Overlay::Choose { at, .. } => {
                        *at = n;
                        A
                    }
                    _ => 0,
                },
                Some(Hit::Key(r, n)) => match &mut self.overlay {
                    Overlay::Keyboard { row, column, .. } => {
                        (*row, *column) = (r, n);
                        A
                    }
                    _ => 0,
                },
                _ => 0,
            };
        }
        if cursor.pressed & mouse_button::RIGHT != 0 {
            press |= match under {
                Some(Hit::Tile(n)) if matches!(self.overlay, Overlay::None) => {
                    self.focus = Focus::Grid;
                    self.select(n);
                    X
                }
                // Back to the games, from the bar or the details.
                Some(Hit::Bar(_) | Hit::Play | Hit::Tag(_) | Hit::Shot) => B,
                _ if matches!(self.overlay, Overlay::None) && self.focus != Focus::Grid => B,
                // Not the launcher's exit, from the games themselves.
                _ if matches!(self.overlay, Overlay::None) => 0,
                _ => B,
            };
        }
        press
    }

    pub fn update(&mut self, settings: &Settings) -> Action {
        self.frame += 1;
        self.receive();
        if self.quit {
            return Action::Quit;
        }
        if let Some(entry) = self.play.take() {
            return Action::Play(entry);
        }
        let row = (self.selected / COLUMNS) as f32 * CELL.1;
        let target = if row < self.scroll + 8.0 {
            row
        } else if row + CELL.1 > self.scroll + GRID.3 - 12.0 {
            row + CELL.1 - GRID.3 + 12.0
        } else {
            self.scroll
        };
        self.scroll += (target - self.scroll) * 0.35;
        if (target - self.scroll).abs() < 0.5 {
            self.scroll = target;
        }
        if !self.installed_only() {
            let first = (self.scroll / CELL.1) as usize * COLUMNS;
            for index in [first, first + COLUMNS * 5, self.selected] {
                if index < self.total.unwrap_or(1) {
                    self.want_page(index / PAGE, settings);
                }
            }
            let near = self.selected / PAGE;
            self.pages.retain(|p, _| p.abs_diff(near) <= 4);
        }
        let frame = self.frame;
        self.pictures.retain(|_, p| frame - p.used < 240 || matches!(p.slot, Slot::Loading));
        Action::None
    }

    pub fn draw(&mut self, c: &mut Canvas, p: &mut Pass, settings: &Settings) {
        c.fill(p, 0.0, 0.0, WIDTH, HEIGHT, BACK_COLOR);
        self.draw_bar(c, p, settings);
        self.draw_grid(c, p);
        self.draw_side(c, p, settings);
        let hints = match self.focus {
            Focus::Grid if self.entry(self.selected).is_some_and(|e| library::installed(&e.id)) => "A  Play      X  Configure      Y  Search      LB / RB  Page      Right stick  Details      Select  Options      B  Exit",
            Focus::Grid => "A  Download and play      X  Configure      Y  Search      LB / RB  Page      Right stick  Details      Select  Options      B  Exit",
            Focus::Bar(0) if !self.text.is_empty() || self.filter.is_some() => "A  Change      Y  Clear      B  Back to the games",
            Focus::Bar(UPDATE_BOX) => "A  Check for updates      B  Back to the games",
            Focus::Bar(_) => "A  Change      B  Back to the games",
            Focus::Play if self.entry(self.selected).is_some_and(|e| library::installed(&e.id)) => "A  Play      Down  Tags      B  Back to the games",
            Focus::Play => "A  Download and play      Down  Tags      B  Back to the games",
            Focus::Tag(_) => "A  Games with this      Up / Down  Others      B  Back to the games",
            Focus::Shot => "A  Look at the screenshot      Up  Tags      B  Back to the games",
        };
        let hints = if matches!(self.overlay, Overlay::Choose { .. }) { "A  Choose      Up / Down  Move      LB / RB  Skip      B  Back" } else { hints };
        let hints = if self.focus == Focus::Grid && !self.before.is_empty() {
            format!("B  Leave this search      {}", hints.replace("      Right stick  Details", "").replace("      B  Exit", ""))
        } else {
            hints.to_string()
        };
        c.hints(p, &hints, style(15), GRID.0, 690.0, 880.0, DIM);
        let total = match (self.installed_only(), self.total) {
            (true, _) => format!("{} installed", self.count()),
            (false, Some(n)) => format!("{n} games"),
            (false, None) => String::new(),
        };
        c.write(p, &total, style(15).align(Align::Right), 900.0, 690.0, SIDE.0 + SIDE.1 - 900.0, DIM);
        self.draw_overlay(c, p, settings);
    }
    fn draw_bar(&self, c: &mut Canvas, p: &mut Pass, settings: &Settings) {
        let on = |n| self.focus == Focus::Bar(n);
        for (n, (x, w)) in BOXES.into_iter().enumerate() {
            c.fill(p, x, 10.0, w, 28.0, if on(n) { SELECTED } else { FIELD });
            c.frame(p, x, 10.0, w, 28.0, if on(n) { 2.0 } else { 1.0 }, if on(n) { FOCUS } else { EDGE });
            hit(x, 10.0, w, 28.0, Hit::Bar(n));
        }
        let s = style(17);
        let (search, color) = match &self.filter {
            Some((field, value)) if self.text.is_empty() => (format!("{}: {value}", field.one()), WHITE),
            Some((field, value)) => (format!("{}: {value} + {}", field.one(), self.text), WHITE),
            None if self.text.is_empty() => ("Search...".to_string(), DIM),
            None => (self.text.clone(), WHITE),
        };
        c.write(p, &search, s, 24.0, 13.0, 244.0, color);
        c.write(p, settings.sort.label(), s, 292.0, 13.0, 104.0, SOFT);
        c.write(p, if settings.descending { "Descending" } else { "Ascending" }, s, 430.0, 13.0, 88.0, SOFT);
        c.write(p, self.show.label(), s, 550.0, 13.0, BOXES[SHOW_BOX].1 - 30.0, SOFT);
        for x in [SORT_BOX, ORDER_BOX, SHOW_BOX].map(|n| BOXES[n].0 + BOXES[n].1 - 18.0) {
            // A drop-down's arrow.
            for i in 0..5 {
                let i = i as f32;
                c.fill(p, x + i, 21.0 + i, 10.0 - 2.0 * i, 1.0, TITLE);
            }
        }
        // Updates: an arrow down into a tray, brighter with one to have.
        let (x, color) = (BOXES[UPDATE_BOX].0, if self.newer.is_some() { FOCUS } else { SOFT });
        c.fill(p, x + 13.0, 15.0, 2.0, 9.0, color);
        for i in 0..5 {
            let i = i as f32;
            c.fill(p, x + 9.0 + i, 20.0 + i, 10.0 - 2.0 * i, 1.0, color);
        }
        c.fill(p, x + 6.0, 31.0, 16.0, 1.5, color);
        c.fill(p, x + 6.0, 27.0, 1.5, 4.5, color);
        c.fill(p, x + 20.5, 27.0, 1.5, 4.5, color);
        c.write(p, "Options", s.align(Align::Center), SIDE.0, 13.0, 100.0, SOFT);
        // The name, and this build's version after it.
        let version = style(17);
        let reach = c.text.reach(update::VERSION, version);
        c.write(p, update::VERSION, version.align(Align::Right), SIDE.0, 13.0, SIDE.1, DIM);
        c.write(p, "flashpoint-xenon", style(17).bold().align(Align::Right), SIDE.0, 13.0, SIDE.1 - reach - 7.0, DIM);
    }
    fn draw_grid(&mut self, c: &mut Canvas, p: &mut Pass) {
        let (gx, gy, gw, gh) = GRID;
        c.fill(p, gx, gy, gw, gh, PANEL);
        hit(gx, gy, gw, gh, Hit::Grid);
        let count = self.count();
        let middle = style(20).align(Align::Center).lines(4);
        if count == 0 {
            let why = match (self.installed_only(), self.pages.get(&0)) {
                (true, _) if self.installed.is_empty() => "No games are installed yet.\nOnes you play are kept here.".to_string(),
                _ if self.show == Show::Favorites && self.text.is_empty() && self.filter.is_none() && self.total == Some(0) => {
                    "No favorites yet.\nX on a game, then Add to favorites.".to_string()
                }
                (false, Some(Slot::Loading)) => "Loading Flashpoint's games...".into(),
                (false, Some(Slot::Failed(e))) => format!("{e}\nA tries again."),
                _ => "No games match the search.".into(),
            };
            c.write(p, &why, middle, gx + 40.0, gy + 260.0, gw - 80.0, TITLE);
            return;
        }
        p.scissor(gx, gy, gw, gh);
        let rows = count.div_ceil(COLUMNS);
        let first = (self.scroll / CELL.1) as usize;
        // Pictures are asked for once the list stops moving fast.
        let still = self.rested.elapsed() > Duration::from_millis(120) || self.frame < 60;
        for row in first..(first + 5).min(rows) {
            let y = gy + 8.0 + row as f32 * CELL.1 - self.scroll;
            for column in 0..COLUMNS {
                let index = row * COLUMNS + column;
                if index >= count {
                    break;
                }
                let x = gx + 6.0 + column as f32 * CELL.0;
                let chosen = index == self.selected;
                // Within the grid only, where it's cut off.
                let (top, bottom) = ((y - 4.0).max(gy), (y + CELL.1 - 8.0).min(gy + gh));
                if bottom > top {
                    hit(x, top, CELL.0, bottom - top, Hit::Tile(index));
                }
                if chosen {
                    c.fill(p, x, y - 4.0, CELL.0, CELL.1 - 4.0, SELECTED);
                    if self.focus == Focus::Grid {
                        c.frame(p, x + 1.0, y - 3.0, CELL.0 - 2.0, CELL.1 - 6.0, 1.0, FOCUS);
                    }
                }
                let lx = x + (CELL.0 - LOGO) / 2.0;
                c.fill(p, lx - 1.0, y - 1.0, LOGO + 2.0, LOGO + 3.0, EDGE);
                c.fill(p, lx, y, LOGO, LOGO, BOX);
                let Some(entry) = self.entry(index) else { continue };
                if let Some(t) = self.picture(format!("{}-l", entry.id), || catalog::logo(&entry.id), 192, still) {
                    c.fit(p, t, lx, y, LOGO, LOGO);
                }
                let badge = Affine::rect(lx + LOGO - 22.0, y + LOGO - 22.0, 20.0, 20.0);
                p.draw(&c.square.image(badge, &c.flash, [1.0; 4]));
                if entry.extreme || self.extreme.contains(&entry.id) {
                    p.draw(&c.square.image(Affine::rect(lx + 4.0, y + 4.0, 20.0, 20.0), &c.extreme, [1.0; 4]));
                }
                let s = style(17).bold().align(Align::Center).lines(3);
                c.write(p, &entry.title, s, x + 3.0, y + LOGO + 4.0, CELL.0 - 6.0, if chosen { WHITE } else { TITLE });
            }
        }
        p.no_scissor();
        let (whole, seen) = (rows as f32 * CELL.1, gh);
        if whole > seen {
            let thumb = (seen / whole * gh).max(18.0);
            let y = gy + (self.scroll / (whole - seen)).clamp(0.0, 1.0) * (gh - thumb);
            c.fill(p, gx + gw - 8.0, y, 7.0, thumb, rgb(0x68686c));
        }
    }
    fn draw_side(&mut self, c: &mut Canvas, p: &mut Pass, settings: &Settings) {
        let Some(entry) = self.entry(self.selected) else { return };
        let (x, w) = SIDE;
        if self.rested.elapsed() > Duration::from_millis(300) {
            self.want_details(&entry.id);
        }
        let ready = matches!(self.details.get(&entry.id), Some(Slot::Ready(_)));
        let installed = library::installed(&entry.id);
        let mut y = 50.0;
        y += c.write(p, &entry.title, style(20).bold().lines(2), x, y, w, WHITE).1;
        if !entry.developer.is_empty() {
            y += c.write(p, &format!("by {}", entry.developer), style(16), x, y, w, SOFT).1;
        }
        y += 8.0;
        let size = match self.details.get(&entry.id) {
            Some(Slot::Ready(d)) => d.size.clone(),
            _ => String::new(),
        };
        c.write(p, if installed { "Installed" } else { "Not Installed" }, style(15).bold(), x, y, w, WHITE);
        c.write(p, &size, style(15).bold().align(Align::Right), x, y, w, WHITE);
        y += 22.0;
        let (label, color) = if installed { ("Play", rgb(0x1fb141)) } else { ("Download & Play", FOCUS) };
        c.button(p, label, x + 2.0, y, w - 4.0, 40.0, color);
        hit(x, y - 2.0, w, 44.0, Hit::Play);
        if self.focus == Focus::Play {
            c.frame(p, x - 1.0, y - 3.0, w + 2.0, 46.0, 3.0, WHITE);
        }
        y += 46.0;
        // When it was last played and for how long, as the launcher on the PC shows them.
        let (played, playtime) = settings.played(&entry.id);
        let half = w / 2.0;
        for (n, (name, value)) in [
            ("Last Played", played.map_or_else(|| "Never".to_string(), crate::settings::ago)),
            ("Playtime", if played.is_some() || playtime > 0 { crate::settings::duration(playtime) } else { "None".to_string() }),
        ]
        .into_iter()
        .enumerate()
        {
            let cx = x + n as f32 * half;
            c.write(p, name, style(15).bold().align(Align::Center), cx, y, half, WHITE);
            c.write(p, &value, style(15).align(Align::Center), cx, y + 19.0, half, SOFT);
        }
        y += 46.0;
        let top = y;
        let shot = if ready {
            let ask = self.rested.elapsed() > Duration::from_millis(400);
            self.picture(format!("{}-s", entry.id), || catalog::screenshot(&entry.id), 512, ask).map(|t| (t.w as f32, t.h as f32))
        } else {
            None
        };
        p.scissor(x, top, w, 682.0 - top);
        hit(x, top, w, 682.0 - top, Hit::Details);
        // Things to click there, within what's shown.
        let shown = |hy: f32, hh: f32, what: Hit| {
            let (from, to) = (hy.max(top), (hy + hh).min(682.0));
            if to > from {
                hit(x, from, w, to - from, what);
            }
        };
        y -= self.details_scroll;
        match self.details.get(&entry.id) {
            Some(Slot::Ready(d)) => {
                let s = style(15).lines(3);
                let line = |c: &mut Canvas, p: &mut Pass, y: f32, name: &str, value: &str| {
                    let label = format!("{name}: ");
                    if name == "Version" && value.is_empty() {
                        let used = c.write(p, &label, s, x, y, w, SOFT).0;
                        return c.write(p, "No Version", s, x + used + 4.0, y, w, DIM).1;
                    }
                    c.write(p, &format!("{label}{value}"), s, x, y, w, SOFT).1
                };
                let mut link = 0;
                for name in ["Alternate Titles", "Tags", "Series", "Publisher", "Source", "Platform", "Play Mode", "Status", "Version", "Release Date", "Language", "Date Added", "Date Modified"] {
                    // The tags, and the fields searched by as they are: a line a value, each one to choose.
                    if let Some(field) = [Field::Tag].into_iter().chain(LISTED).find(|f| f.name() == name) {
                        let values = if field == Field::Tag { &d.tags[..] } else { d.listed(field) };
                        if values.is_empty() {
                            continue;
                        }
                        let indent = if field == Field::Tag { 36.0 } else { c.write(p, &format!("{name}: "), s, x, y, w, SOFT).0 + 4.0 };
                        if field == Field::Tag {
                            c.write(p, "Tags:", s, x, y, w, SOFT);
                        }
                        for value in values {
                            let chosen = field != Field::Language || catalog::language_code(value).is_some();
                            let on = chosen && self.focus == Focus::Tag(link);
                            link += usize::from(chosen);
                            let height = style(15).line_height();
                            if chosen {
                                shown(y, height, Hit::Tag(link - 1));
                            }
                            if on {
                                c.fill(p, x + indent, y, w - indent, height, SELECTED);
                                c.frame(p, x + indent + 1.0, y + 1.0, w - indent - 2.0, height - 2.0, 1.0, FOCUS);
                                // Kept in sight, below the button and above the edge.
                                let place = y - top;
                                if place < 0.0 {
                                    self.details_scroll = (self.details_scroll + place).max(0.0);
                                } else if place + height > 682.0 - top {
                                    self.details_scroll += place + height - (682.0 - top);
                                }
                            }
                            let text_x = if field == Field::Tag {
                                tag_icon(c, p, x + indent + 4.0, y + 4.0, value);
                                indent + 24.0
                            } else {
                                indent + 4.0
                            };
                            y += c.write(p, value, style(15), x + text_x, y, w - text_x, if on { WHITE } else { SOFT }).1;
                        }
                        continue;
                    }
                    let value = d.field(name);
                    if !value.is_empty() || name == "Version" {
                        y += line(c, p, y, name, value);
                    }
                }
                for name in ["Notes", "Original Description"] {
                    let value = d.field(name);
                    if !value.is_empty() {
                        y += 10.0;
                        y += c.write(p, &format!("{name}:"), s, x, y, w, SOFT).1;
                        y += c.write(p, value, style(14).lines(40), x, y, w, SOFT).1;
                    }
                }
                if let Some((tw, th)) = shot {
                    y += 12.0;
                    let h = (w / tw * th).min(300.0);
                    if self.focus == Focus::Shot {
                        // Kept in sight, as a tag is.
                        let place = y - top;
                        if place + h + 4.0 > 682.0 - top {
                            self.details_scroll += place + h + 4.0 - (682.0 - top);
                        }
                    }
                    let focused = self.focus == Focus::Shot;
                    shown(y, h, Hit::Shot);
                    if let Some(t) = self.picture(format!("{}-s", entry.id), String::new, 0, false) {
                        c.fit(p, t, x, y, w, h);
                        if focused {
                            let scale = (w / t.w as f32).min(h / t.h as f32);
                            let (sw, sh) = (t.w as f32 * scale, t.h as f32 * scale);
                            c.frame(p, x + (w - sw) / 2.0 - 3.0, y + (h - sh) / 2.0 - 3.0, sw + 6.0, sh + 6.0, 3.0, FOCUS);
                        }
                    }
                    y += h;
                }
            }
            Some(Slot::Failed(e)) => {
                let e = e.clone();
                c.write(p, &e, style(15).lines(4), x, y, w, DIM);
            }
            _ => {
                c.write(p, "Loading...", style(15), x, y, w, DIM);
            }
        }
        self.details_height = y + 4.0 + self.details_scroll - top;
        self.details_room = 682.0 - top;
        p.no_scissor();
    }
    fn draw_overlay(&mut self, c: &mut Canvas, p: &mut Pass, settings: &Settings) {
        if let Overlay::Shot = self.overlay {
            let Some(entry) = self.entry(self.selected) else { return };
            c.fill(p, 0.0, 0.0, WIDTH, HEIGHT, [0.0, 0.0, 0.0, 0.85]);
            hit(0.0, 0.0, WIDTH, HEIGHT, Hit::Panel);
            hit(0.0, 0.0, WIDTH, HEIGHT, Hit::Press(B));
            // A larger copy when it comes, the small one till then.
            let large = self.picture(format!("{}-S", entry.id), || catalog::screenshot(&entry.id), 1280, true).is_some();
            let name = format!("{}-{}", entry.id, if large { "S" } else { "s" });
            if let Some(t) = self.picture(name, String::new, 0, false) {
                c.fit(p, t, 240.0, 100.0, WIDTH - 480.0, HEIGHT - 200.0);
            }
            c.write(p, "B  Back", style(15).align(Align::Center), 0.0, 692.0, WIDTH, WHITE);
            return;
        }
        match &self.overlay {
            Overlay::Menu(menu) => menu.draw(c, p, settings),
            Overlay::Choose { which, at } => {
                let (choices, chosen) = self.choices(*which, settings);
                let (x, w) = BOXES[*which];
                let (y, h) = (40.0, choices.len() as f32 * ROW + 4.0);
                // A click away from it closes it.
                hit(0.0, 0.0, WIDTH, HEIGHT, Hit::Panel);
                hit(0.0, 0.0, WIDTH, HEIGHT, Hit::Press(B));
                hit(x, y, w, h, Hit::Panel);
                hit(x, y, w, h, Hit::List);
                c.fill(p, x, y, w, h, PANEL);
                c.frame(p, x, y, w, h, 1.0, FOCUS);
                for (n, choice) in choices.iter().enumerate() {
                    let ry = y + 2.0 + n as f32 * ROW;
                    hit(x, ry, w, ROW, Hit::Choice(n));
                    if n == *at {
                        c.fill(p, x + 2.0, ry, w - 4.0, ROW, SELECTED);
                        c.frame(p, x + 2.0, ry, w - 4.0, ROW, 1.0, FOCUS);
                    }
                    // The player's own lists, then Flashpoint's collections.
                    if *which == SHOW_BOX && n == 3 {
                        c.fill(p, x + 8.0, ry - 1.0, w - 16.0, 1.0, EDGE);
                    }
                    let color = if n == *at { WHITE } else if n == chosen { FOCUS } else { SOFT };
                    c.write(p, choice, style(17), x + 10.0, ry + 3.0, w - 20.0, color);
                }
            }
            Overlay::None | Overlay::Shot => {}
            Overlay::Keyboard { row, column, text, caret } => draw_keyboard(c, p, "Search Flashpoint's games", text, *caret, *row, *column),
            Overlay::Notice { title, text } => dialog(c, p, title, text, "A  Close"),
            Overlay::Remove => {
                let title = self.entry(self.selected).map(|e| e.title).unwrap_or_default();
                dialog(c, p, &title, "Remove this game from the console? Its saves are kept.", "A  Remove      B  Keep");
            }
            Overlay::Quit => dialog(c, p, "Close Flashpoint?", "You go back to the dashboard.", "A  Close      B  Stay"),
            Overlay::Crash(report, sending) => {
                let place = report.game.as_deref().map_or("in the launcher".to_string(), |g| format!("while playing {}", g.rsplit_once(" (").map_or(g, |(t, _)| t)));
                if *sending {
                    dialog(c, p, "Sending the report...", "", "");
                } else {
                    let text = format!("It happened {place}. Send the end of its log to help fix it? It says what the program was doing; nothing about you.");
                    dialog(c, p, "flashpoint-xenon closed because of an error", &text, "A  Send      B  Don't send");
                }
            }
            Overlay::Update(Update::Checking) => dialog(c, p, "Updates", "Looking for a newer version...", "B  Cancel"),
            Overlay::Update(Update::Available(release)) => {
                let text = format!("Version {} is out; you have {}. Download and install it?", release.tag.trim_start_matches('v'), update::VERSION);
                if release.notes.is_empty() {
                    dialog(c, p, "An update is available", &text, "A  Update      B  Later");
                } else {
                    let notes = release.notes.clone();
                    self.draw_notes(c, p, "An update is available", &text, &notes, "A  Update      B  Later");
                }
            }
            Overlay::Update(Update::Latest(release)) => {
                let text = format!("You have the latest version, {}. What's new in it:", update::VERSION);
                let notes = release.notes.clone();
                self.draw_notes(c, p, "Updates", &text, &notes, "A  Close");
            }
            Overlay::Update(Update::Downloading(progress, tag)) => {
                let (now, all) = progress.bytes();
                let mb = |b: u32| b as f32 / 1e6;
                let line = match (now, all) {
                    (_, 0) => "Connecting...".to_string(),
                    (now, all) if now >= all => "Installing...".to_string(),
                    _ => format!("Downloading {tag}...  {:.1} of {:.1} MB{}", mb(now), mb(all), self.meter.reading(now)),
                };
                dialog(c, p, "Updating", &line, "B  Cancel");
                c.fill(p, 400.0, 378.0, 480.0, 14.0, EDGE);
                c.fill(p, 400.0, 378.0, 480.0 * if all > 0 { now as f32 / all as f32 } else { 0.0 }, 14.0, FOCUS);
            }
            Overlay::Update(Update::Done(tag)) => {
                let text = format!("Version {} is installed. It's used from the next start of flashpoint-xenon.", tag.trim_start_matches('v'));
                dialog(c, p, "Updated", &text, "A  Close Flashpoint      B  Later");
            }
            Overlay::DeleteSaves => {
                let title = self.entry(self.selected).map(|e| e.title).unwrap_or_default();
                dialog(c, p, &title, "Delete this game's saves? Its progress is lost for good.", "A  Delete      B  Keep");
            }
            Overlay::Installing(install) => {
                let title = self.installing.as_ref().map(|e| e.title.clone()).unwrap_or_default();
                let unpacking = *install.unpacking.lock().unwrap();
                let (now, all) = install.download.bytes();
                let mb = |b: u32| b as f32 / 1e6;
                let (line, part) = match unpacking {
                    Some(part) => ("Unpacking...".to_string(), part),
                    None if all > 0 => (format!("Downloading...  {:.1} of {:.1} MB{}", mb(now), mb(all), self.meter.reading(now)), now as f32 / all as f32),
                    None => ("Connecting...".to_string(), 0.0),
                };
                dialog(c, p, &title, &line, "B  Cancel");
                c.fill(p, 400.0, 378.0, 480.0, 14.0, EDGE);
                c.fill(p, 400.0, 378.0, 480.0 * part.clamp(0.0, 1.0), 14.0, FOCUS);
            }
        }
    }
}
/// A download's speed, from how many bytes had come at each of the last few half seconds.
#[derive(Default)]
struct Meter {
    /// When the bytes were looked at last, and how many there were.
    last: Option<(Instant, u32)>,
    /// Bytes a second, smoothed over a few readings; none till the first half second is over.
    rate: Option<f32>,
}
impl Meter {
    /// What to show after the sizes: "  ·  1,150 KB/s", or nothing before there's a rate.
    fn reading(&mut self, bytes: u32) -> String {
        let now = Instant::now();
        match self.last {
            // Fewer bytes than before: another download started.
            Some((_, before)) if bytes < before => *self = Self { last: Some((now, bytes)), rate: None },
            Some((at, before)) if now - at >= Duration::from_millis(500) => {
                let rate = (bytes - before) as f32 / (now - at).as_secs_f32();
                self.rate = Some(self.rate.map_or(rate, |r| r * 0.6 + rate * 0.4));
                self.last = Some((now, bytes));
            }
            Some(_) => {}
            None => self.last = Some((now, bytes)),
        }
        match self.rate {
            Some(rate) => format!("  \u{b7}  {} KB/s", thousands((rate / 1000.0).round() as u32)),
            None => String::new(),
        }
    }
}
/// 1150 as "1,150".
fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}
fn tag_icon(c: &Canvas, p: &mut Pass, x: f32, y: f32, tag: &str) {
    // Flashpoint colours tags by category, which its pages don't give, so a tag's name picks one.
    let color = [0x169416, 0xd08a2a, 0x8b1a99, 0x2b7fc4, 0xb33a3a][tag.bytes().fold(7usize, |h, b| h * 31 % 1009 + b as usize) % 5];
    let k = std::f32::consts::FRAC_1_SQRT_2;
    let shape = Affine { a: 12.0 * k, b: 12.0 * k, c: -8.0 * k, d: 8.0 * k, tx: x + 5.0, ty: y - 1.0 };
    p.draw(&c.square.fill(shape, rgb(color)));
    c.fill(p, x + 3.5, y + 2.5, 2.0, 2.0, BACK_COLOR);
}
pub fn shade(c: &Canvas, p: &mut Pass) {
    c.fill(p, 0.0, 0.0, WIDTH, HEIGHT, [0.0, 0.0, 0.0, 0.62]);
    // What's under it isn't to click.
    hit(0.0, 0.0, WIDTH, HEIGHT, Hit::Panel);
}
/// The height an update's notes have in their dialog.
const NOTES_ROOM: f32 = 250.0;

impl Browser {
    /// The update dialog with the release's notes in it, which the right stick scrolls.
    fn draw_notes(&mut self, c: &mut Canvas, p: &mut Pass, title: &str, text: &str, notes: &str, hints: &str) {
        let (x, y, w, h) = (360.0, 138.0, 560.0, 444.0);
        shade(c, p);
        c.fill(p, x, y, w, h, PANEL);
        c.frame(p, x, y, w, h, 1.0, rgb(0x66666a));
        c.write(p, title, style(22).bold().align(Align::Center), x + 20.0, y + 18.0, w - 40.0, WHITE);
        c.write(p, text, style(17).align(Align::Center).lines(2), x + 30.0, y + 62.0, w - 60.0, SOFT);
        let (top, room) = (y + 120.0, NOTES_ROOM);
        let s = style(16).lines(400);
        self.notes_height = c.text.measure(notes, s, w - 80.0).1;
        self.notes_scroll = self.notes_scroll.clamp(0.0, (self.notes_height - room).max(0.0));
        p.scissor(x + 30.0, top, w - 60.0, room);
        hit(x, top, w, room, Hit::Notes);
        c.write(p, notes, s, x + 36.0, top - self.notes_scroll, w - 80.0, SOFT);
        p.no_scissor();
        let scrolls = self.notes_height > room;
        if scrolls {
            // Where the part shown is in the whole.
            let bar = (room * room / self.notes_height).max(24.0);
            let at = top + (room - bar) * self.notes_scroll / (self.notes_height - room);
            c.fill(p, x + w - 26.0, top, 4.0, room, EDGE);
            c.fill(p, x + w - 26.0, at, 4.0, bar, TITLE);
        }
        let hints = if scrolls { format!("{hints}      Right stick  Scroll") } else { hints.to_string() };
        c.hints(p, &hints, style(15).align(Align::Center), x + 20.0, y + h - 36.0, w - 40.0, TITLE);
    }
}

fn dialog(c: &mut Canvas, p: &mut Pass, title: &str, text: &str, hints: &str) {
    shade(c, p);
    c.fill(p, 360.0, 250.0, 560.0, 220.0, PANEL);
    c.frame(p, 360.0, 250.0, 560.0, 220.0, 1.0, rgb(0x66666a));
    c.write(p, title, style(22).bold().align(Align::Center), 380.0, 268.0, 520.0, WHITE);
    c.write(p, text, style(17).align(Align::Center).lines(4), 390.0, 312.0, 500.0, SOFT);
    c.hints(p, hints, style(15).align(Align::Center), 380.0, 438.0, 520.0, TITLE);
}

/// Whether the keyboard was used last, not the controller: the hints then name its keys.
pub static KEYBOARD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn keyboard_used() -> bool {
    KEYBOARD_USED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Notes which was used last: a key went down, or the controller's buttons or sticks moved.
pub fn note_input(keys: &crate::host::Keys, pad: &crate::host::Pad, pressed: u32) {
    let ordering = std::sync::atomic::Ordering::Relaxed;
    if keys.list.iter().any(|k| k.down) {
        KEYBOARD_USED.store(true, ordering);
    } else if pressed & pad.buttons != 0 || pad.left.0.hypot(pad.left.1) > 0.5 || pad.right.0.hypot(pad.right.1) > 0.5 {
        KEYBOARD_USED.store(false, ordering);
    }
}
/// Hints such as "A  Play      B  Exit" with the keyboard's keys, if it was used last: "Enter  Play      Esc  Exit".
pub fn hints(text: &str) -> std::borrow::Cow<'_, str> {
    if !keyboard_used() {
        return text.into();
    }
    let parts: Vec<String> = text
        .split("      ")
        .filter_map(|part| {
            let Some((label, what)) = part.split_once("  ") else { return Some(part.to_string()) };
            let label = match label {
                "A" | "Start" => "Enter",
                "B" => "Esc",
                "X" => "Tab",
                "Y" => "Space",
                "Select" => "F1",
                "LB / RB" => "PgUp / PgDn",
                "Right stick" => "Home / End",
                label => label,
            };
            Some(format!("{label}  {what}"))
        })
        .collect();
    parts.join("      ").into()
}
/// What a key does to a text being typed: edits it, or says it's done (true) or given up (false).
pub fn type_key(text: &mut Vec<char>, caret: &mut usize, k: &Keystroke, most: usize) -> Option<bool> {
    match k.vk {
        vk::ENTER => return Some(true),
        vk::ESCAPE => return Some(false),
        vk::BACKSPACE => edit(text, caret, BACKSPACE, most),
        vk::DELETE if *caret < text.len() => {
            text.remove(*caret);
        }
        vk::LEFT => *caret = caret.saturating_sub(1),
        vk::RIGHT => *caret = (*caret + 1).min(text.len()),
        vk::HOME => *caret = 0,
        vk::END => *caret = text.len(),
        _ => {
            if let Some(c) = k.text() {
                edit(text, caret, Key::Char(c), most);
            }
        }
    }
    None
}
/// Types or deletes a letter at the caret, in a text of `most` letters at most.
pub fn edit(text: &mut Vec<char>, caret: &mut usize, key: Key, most: usize) {
    match key {
        Key::Char(c) if text.len() < most => {
            text.insert(*caret, c);
            *caret += 1;
        }
        BACKSPACE if *caret > 0 => {
            *caret -= 1;
            text.remove(*caret);
        }
        _ => {}
    }
}
/// Moves about the keyboard, and gives the key pressed. Start is Enter, B Escape and X Backspace.
pub fn keyboard_input(pressed: u32, row: &mut usize, column: &mut usize) -> Option<Key> {
    let last = if *row == LETTERS.len() { 2 } else { 9 };
    if pressed & LEFT != 0 {
        *column = column.checked_sub(1).unwrap_or(last);
    }
    if pressed & RIGHT != 0 {
        *column = if *column >= last { 0 } else { *column + 1 };
    }
    let (from, rows) = (*row, LETTERS.len() + 1);
    if pressed & UP != 0 {
        *row = (*row + rows - 1) % rows;
    }
    if pressed & DOWN != 0 {
        *row = (*row + 1) % rows;
    }
    // The last row's three keys lie under the others'.
    if *row != from && *row == LETTERS.len() {
        *column = [0, 0, 0, 1, 1, 1, 1, 2, 2, 2][*column];
    } else if from == LETTERS.len() && *row != from {
        *column = [1, 5, 8][*column];
    }
    match pressed {
        b if b & START != 0 => Some(ENTER),
        b if b & B != 0 => Some(ESCAPE),
        b if b & X != 0 => Some(BACKSPACE),
        b if b & Y != 0 => Some(Key::Char(' ')),
        b if b & A != 0 => Some(match LETTERS.get(*row) {
            Some(letters) => Key::Char(letters.as_bytes()[*column] as char),
            None => [BACKSPACE, Key::Char(' '), ENTER][*column],
        }),
        _ => None,
    }
}
pub fn draw_keyboard(c: &mut Canvas, p: &mut Pass, title: &str, text: &[char], caret: usize, row: usize, column: usize) {
    shade(c, p);
    let (x, y, w) = (300.0, 180.0, 680.0);
    c.fill(p, x, y, w, 400.0, PANEL);
    c.frame(p, x, y, w, 400.0, 1.0, rgb(0x66666a));
    c.write(p, title, style(18).bold(), x + 20.0, y + 14.0, w - 40.0, WHITE);
    c.fill(p, x + 20.0, y + 46.0, w - 40.0, 36.0, BOX);
    let before: String = text[..caret].iter().collect();
    let all: String = text.iter().collect();
    let at = c.text.reach(&before, style(20));
    // Text longer than its box moves along under the caret.
    let moved = (at - (w - 64.0)).max(0.0);
    p.scissor(x + 22.0, y + 46.0, w - 44.0, 36.0);
    c.write(p, &all, style(20), x + 30.0 - moved, y + 51.0, 2000.0, WHITE);
    c.fill(p, (x + 30.0 - moved + at).round(), y + 53.0, 2.0, 22.0, FOCUS);
    p.no_scissor();
    hit(x, y, w, 400.0, Hit::Panel);
    let mut key = |c: &mut Canvas, kx: f32, ky: f32, kw: f32, label: &str, on: bool, place: (usize, usize)| {
        c.fill(p, kx, ky, kw, 44.0, if on { FOCUS } else { FIELD });
        hit(kx, ky, kw, 44.0, Hit::Key(place.0, place.1));
        c.write(p, label, style(20).align(Align::Center), kx, ky + 9.0, kw, if on { EDGE } else { WHITE });
    };
    for (r, letters) in LETTERS.iter().enumerate() {
        for (n, letter) in letters.chars().enumerate() {
            key(c, x + 20.0 + n as f32 * 64.0, y + 98.0 + r as f32 * 50.0, 58.0, &letter.to_string(), (r, n) == (row, column), (r, n));
        }
    }
    for (n, (label, kx, kw)) in [("Delete", 0.0, 186.0), ("Space", 192.0, 250.0), ("Done", 448.0, 186.0)].into_iter().enumerate() {
        key(c, x + 20.0 + kx, y + 298.0, kw, label, (LETTERS.len(), n) == (row, column), (LETTERS.len(), n));
    }
    // The keyboard types into it as it is.
    let hints = if keyboard_used() {
        "Type  Letters      Backspace  Delete      Left / Right  Move in the text      Enter  Done      Esc  Cancel"
    } else {
        "A  Type      X  Delete      Y  Space      LB / RB  Move in the text      Start  Done      B  Cancel"
    };
    c.hints(p, hints, style(15).align(Align::Center), x, y + 364.0, w, DIM);
}

/// What's under a USB mouse's pointer: each thing to click is put down with its box as it's drawn (`hit`), the last
/// drawn on top, and a click goes to the one on top the next frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    /// Stands for controller buttons, as a hint does: a click presses them.
    Press(u32),
    Tile(usize),
    Bar(usize),
    Play,
    Tag(usize),
    Shot,
    /// A drop-down's choice.
    Choice(usize),
    /// A menu's option, and a control on the controls page.
    Item(usize),
    Control(usize),
    /// A key of the keyboard remaps are chosen from, and of the on-screen keyboard, by row and column.
    Pick(usize, usize),
    Key(usize, usize),
    /// Places the wheel scrolls: the games, a game's details, an update's notes, and a list it moves along.
    Grid,
    Details,
    Notes,
    List,
    /// A panel, which takes clicks that would go to what's under it.
    Panel,
}
type HitBox = (f32, f32, f32, f32, Hit);
thread_local!(static HITS: std::cell::RefCell<(Vec<HitBox>, Vec<HitBox>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) });
/// A thing to click, drawn this frame.
pub fn hit(x: f32, y: f32, w: f32, h: f32, what: Hit) {
    HITS.with_borrow_mut(|(now, _)| now.push((x, y, w, h, what)));
}
/// A frame drawn: its things are the ones clicks go to.
pub fn hits_drawn() {
    HITS.with_borrow_mut(|(now, last)| {
        std::mem::swap(now, last);
        now.clear();
    });
}
/// What's under a point, from the top: nothing on top of a panel goes past it.
pub fn hits_at(at: (f32, f32)) -> Vec<Hit> {
    HITS.with_borrow(|(_, last)| {
        let mut found = Vec::new();
        for &(x, y, w, h, what) in last.iter().rev() {
            if at.0 >= x && at.0 < x + w && at.1 >= y && at.1 < y + h {
                found.push(what);
                if what == Hit::Panel {
                    break;
                }
            }
        }
        found
    })
}
/// The thing to click on top at a point: not a place to scroll or a panel.
pub fn hit_at(at: (f32, f32)) -> Option<Hit> {
    hits_at(at).into_iter().take_while(|h| *h != Hit::Panel).find(|h| !matches!(h, Hit::Grid | Hit::Details | Hit::Notes | Hit::List))
}
/// The place to scroll at a point, if there's one.
pub fn scroll_at(at: (f32, f32)) -> Option<Hit> {
    hits_at(at).into_iter().find(|h| matches!(h, Hit::Grid | Hit::Details | Hit::Notes | Hit::List))
}
/// The buttons a hint's label stands for, and for a pair such as "LB / RB", each half's.
fn hint_buttons(label: &str) -> Option<(u32, Option<u32>)> {
    Some(match label {
        "A" => (A, None),
        "B" => (B, None),
        "X" => (X, None),
        "Y" => (Y, None),
        "Start" => (START, None),
        "Select" => (BACK, None),
        "Up" => (UP, None),
        "Down" => (DOWN, None),
        "LB / RB" => (LB, Some(RB)),
        "Left / Right" => (LEFT, Some(RIGHT)),
        "Up / Down" => (UP, Some(DOWN)),
        _ => return None,
    })
}
impl Canvas {
    /// Hints such as "A  Play      B  Exit", in the keyboard's keys if it was used last, each one to click.
    #[expect(clippy::too_many_arguments)]
    pub fn hints(&mut self, p: &mut Pass, text: &str, s: Style, x: f32, y: f32, w: f32, color: Color) {
        const GAP: &str = "      ";
        let parts: Vec<&str> = text.split(GAP).collect();
        let shown: Vec<String> = parts.iter().map(|part| hints(part).into_owned()).collect();
        let gap = self.text.reach(GAP, s);
        let widths: Vec<f32> = shown.iter().map(|t| self.text.reach(t, s)).collect();
        let whole = widths.iter().sum::<f32>() + gap * (parts.len().saturating_sub(1)) as f32;
        let mut at = match s.align {
            Align::Center => x + (w - whole) / 2.0,
            Align::Right => x + w - whole,
            _ => x,
        };
        let height = s.line_height();
        for ((part, text), width) in parts.iter().zip(&shown).zip(&widths) {
            self.write(p, text, s.align(Align::Left), at, y, width + 1.0, color);
            if let Some((first, second)) = part.split_once("  ").and_then(|(label, _)| hint_buttons(label)) {
                let (hx, hy, hw, hh) = (at - gap / 3.0, y - 4.0, width + gap * 2.0 / 3.0, height + 8.0);
                match second {
                    Some(second) => {
                        hit(hx, hy, hw / 2.0, hh, Hit::Press(first));
                        hit(hx + hw / 2.0, hy, hw / 2.0, hh, Hit::Press(second));
                    }
                    None => hit(hx, hy, hw, hh, Hit::Press(first)),
                }
            }
            at += width + gap;
        }
    }
    /// A USB mouse's pointer: black edged in white, as a controller's are coloured edged in black.
    pub fn mouse_pointer(&self, p: &mut Pass, x: f32, y: f32) {
        for (grow, color) in [(2.0, WHITE), (0.0, rgb(0x000000))] {
            for i in 0..16 {
                let i = i as f32;
                self.fill(p, x - grow * 0.5 + 1.0, y + i + 1.0 - grow * 0.5, i * 0.7 + 1.0 + grow, 1.0 + grow, color);
            }
        }
    }
}
