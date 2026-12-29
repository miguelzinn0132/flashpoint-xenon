//! A game running in Ruffle: its files, sound and input.

use crate::gfx::{HEIGHT, WIDTH};
use crate::host::{self, Keystroke, Pads};
use crate::keys::{Bind, Binds, INPUTS, Key, LEFT_STICK, PLAYERS, Stick, from_vk, stick_keys};
use crate::library::{self, Files, Lookup};
use crate::net::{Failure, Progress, Workers, get};
use crate::renderer::{Frame, SharedQuality, XenonRenderer, apply_quality};
use crate::settings::Settings;
use futures::channel::oneshot;
use futures::executor::{LocalPool, LocalSpawner};
use futures::task::LocalSpawnExt;
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, AudioMixerProxy, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle, SoundStreamInfo, SoundTransform,
};
use ruffle_core::backend::navigator::{ErrorResponse, NavigationMethod, NavigatorBackend, OwnedFuture, Request, SuccessResponse, url_from_relative_url};
use ruffle_core::config::Letterbox;
use ruffle_core::events::{KeyDescriptor, MouseButton, MouseWheelDelta, PlayerEvent};
use ruffle_core::indexmap::IndexMap;
use ruffle_core::loader::Error;
use ruffle_core::socket::{ConnectionState, SocketAction, SocketHandle};
use ruffle_core::{FloatDuration, Player, PlayerBuilder, StageAlign, StageScaleMode, ViewportDimensions, impl_audio_mixer_backend, swf};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::{ParseError, Url};

/// The sound thread's source: the running game's mixer.
pub type Speaker = Arc<Mutex<Option<AudioMixerProxy>>>;
pub fn speaker() -> Speaker {
    let speaker = Speaker::default();
    let source = speaker.clone();
    let play = move || loop {
        let mut samples = [0.0f32; host::AUDIO_FRAMES * 2];
        if let Some(mixer) = &*source.lock().unwrap() {
            mixer.mix(&mut samples);
        }
        host::play(&samples);
    };
    if let Err(e) = std::thread::Builder::new().name("sound".into()).stack_size(512 << 10).spawn(play) {
        eprintln!("no sound thread: {e}");
    }
    speaker
}
struct Sound {
    mixer: AudioMixer,
    speaker: Speaker,
}
impl Sound {
    fn new(speaker: Speaker) -> Self {
        Self { mixer: AudioMixer::new(2, 48000), speaker }
    }
}
impl AudioBackend for Sound {
    impl_audio_mixer_backend!(mixer);
    fn play(&mut self) {
        *self.speaker.lock().unwrap() = Some(self.mixer.proxy());
    }
    fn pause(&mut self) {
        *self.speaker.lock().unwrap() = None;
    }
}

struct Navigator {
    base: Url,
    files: Files,
    legacy: String,
    workers: Workers,
    spawner: LocalSpawner,
}
struct Response {
    url: String,
    body: Option<Body>,
    length: u64,
}
/// A file's body: in memory, or the file in the game's folder, read only when it's wanted.
enum Body {
    Bytes(Vec<u8>),
    File(String),
}
impl Body {
    fn bytes(self) -> Result<Vec<u8>, Error> {
        match self {
            Body::Bytes(b) => Ok(b),
            Body::File(path) => std::fs::read(path).map_err(|e| Error::FetchError(e.to_string())),
        }
    }
}
impl SuccessResponse for Response {
    fn url(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.url)
    }
    fn set_url(&mut self, url: String) {
        self.url = url;
    }
    fn body(self: Box<Self>) -> OwnedFuture<Vec<u8>, Error> {
        Box::pin(async move { self.body.map_or(Ok(Vec::new()), Body::bytes) })
    }
    fn text_encoding(&self) -> Option<&'static encoding_rs::Encoding> {
        None
    }
    fn status(&self) -> u16 {
        200
    }
    fn redirected(&self) -> bool {
        false
    }
    fn next_chunk(&mut self) -> OwnedFuture<Option<Vec<u8>>, Error> {
        let body = self.body.take().map(Body::bytes);
        Box::pin(async move { body.transpose().map(|b| b.filter(|b| !b.is_empty())) })
    }
    fn expected_length(&self) -> Result<Option<u64>, Error> {
        Ok(Some(self.length))
    }
    fn take_file(&mut self) -> Option<(Box<dyn std::io::Read>, u64)> {
        let Some(Body::File(path)) = &self.body else { return None };
        // On failure the body is read the usual way, which says why.
        let file = std::fs::File::open(path).ok()?;
        self.body = None;
        Some((Box::new(std::io::BufReader::with_capacity(64 << 10, file)), self.length))
    }
}

/// An address as GameZIPs and the legacy server name it: host, then path.
fn file_name(url: &Url) -> Option<String> {
    matches!(url.scheme(), "http" | "https").then(|| format!("{}{}", url.host_str().unwrap_or(""), url.path()))
}
/// The body of a file, from the game's folder or, once, from Flashpoint's legacy server. A game never reaches the live web.
async fn fetch_file(files: Files, legacy: String, workers: Workers, name: String) -> Result<(Body, u64), String> {
    match files.find(&name) {
        Lookup::Here(path) => {
            let length = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
            return Ok((Body::File(path), length));
        }
        Lookup::Missing => return Err("not in the archive".into()),
        Lookup::Unknown if !legacy.starts_with("https://") => return Err("not in the GameZIP".into()),
        Lookup::Unknown => {}
    }
    let (sender, receiver) = oneshot::channel();
    let address = format!("{legacy}/{name}");
    workers.run(move || {
        let _ = sender.send(get(&address, None, &Progress::default()));
    });
    match receiver.await {
        Ok(Ok(body)) => {
            files.keep(&name, &body);
            let length = body.len() as u64;
            Ok((Body::Bytes(body), length))
        }
        Ok(Err(e)) => {
            if matches!(e, Failure::Status(_)) {
                files.missing(&name);
            }
            Err(e.to_string())
        }
        Err(_) => Err("cancelled".into()),
    }
}
impl NavigatorBackend for Navigator {
    fn navigate_to_url(&self, url: &str, _target: &str, _vars: Option<(NavigationMethod, IndexMap<String, String>)>) {
        eprintln!("the game would open {url}");
    }
    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        let url = request.url().to_string();
        let name = self.resolve_url(&url).ok().and_then(|u| Some((u.to_string(), file_name(&u)?)));
        let (files, legacy, workers) = (self.files.clone(), self.legacy.clone(), self.workers.clone());
        Box::pin(async move {
            let Some((url, name)) = name else {
                return Err(ErrorResponse { url, error: Error::FetchError("not a web address".into()) });
            };
            match fetch_file(files, legacy, workers, name).await {
                Ok((body, length)) => Ok(Box::new(Response { url, length, body: Some(body) }) as Box<dyn SuccessResponse>),
                Err(why) => {
                    eprintln!("{url}: {why}");
                    Err(ErrorResponse { url, error: Error::FetchError(why) })
                }
            }
        })
    }
    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        url_from_relative_url(self.base.as_str(), url)
    }
    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        let task = async move {
            if let Err(e) = future.await {
                eprintln!("loading: {e}");
            }
        };
        if let Err(e) = self.spawner.spawn_local(task) {
            eprintln!("loading: {e}");
        }
    }
    fn pre_process_url(&self, url: Url) -> Url {
        url
    }
    fn connect_socket(
        &mut self,
        _host: String,
        _port: u16,
        _timeout: Duration,
        handle: SocketHandle,
        _receiver: async_channel::Receiver<Vec<u8>>,
        sender: async_channel::Sender<SocketAction>,
    ) {
        let _ = sender.try_send(SocketAction::Connect(handle, ConnectionState::Failed));
    }
}

/// The movie a launch command starts, and its FlashVars. Some name a web page, whose movie is the one it embeds.
fn movie_of(launch: &str, files: &Files) -> Result<(Url, Vec<(String, String)>), String> {
    let launch = launch.trim();
    let first = match launch.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        None => launch.split_whitespace().next().unwrap_or(""),
    };
    let address = if first.contains("://") { first.to_string() } else { format!("http://{first}") };
    let url = Url::parse(&address).map_err(|_| format!("Its launch command isn't a web address: {launch}"))?;
    if !url.path().to_lowercase().ends_with(".htm") && !url.path().to_lowercase().ends_with(".html") {
        return Ok((url, Vec::new()));
    }
    let page = file_name(&url).and_then(|n| match files.find(&n) {
        Lookup::Here(path) => std::fs::read(path).ok(),
        _ => None,
    });
    let page = page.map(|p| String::from_utf8_lossy(&p).into_owned()).ok_or("It starts from a web page that isn't in its GameZIP.")?;
    let end = page.to_lowercase().find(".swf").ok_or("It starts from a web page with no Flash movie in it.")? + 4;
    let start = page[..end].rfind(['"', '\'', '=', ' ', '(', '>']).map_or(0, |i| i + 1);
    let movie = url.join(&page[start..end]).map_err(|e| e.to_string())?;
    let lower = page.to_lowercase();
    let vars = lower.find("flashvars").and_then(|at| {
        // <param name="flashvars" value="..."> or flashvars="..."
        let rest = &page[at + 9..];
        let rest = rest.find("value=").filter(|&v| v < 12).map_or(rest, |v| &rest[v + 5..]);
        let rest = rest.trim_start_matches(['"', '\'']).strip_prefix('=')?.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        rest[1..].split(quote).next().map(crate::catalog::text_of)
    });
    let vars = vars.map(|v| url::form_urlencoded::parse(v.as_bytes()).into_owned().collect()).unwrap_or_default();
    Ok((movie, vars))
}

/// How many bytes of new pictures it takes to look for ones nothing uses any more.
const NEW_PICTURES: usize = 16 << 20;
/// With less than this free, Ruffle's collector is made to finish whenever there are half as many objects again as it
/// last left: going a step at a time, it lets what a game throws away pile up faster than it goes (Zombotron's level 1,
/// some 6 MB a minute more until the console has none), and the game's memory never gets smaller.
const SHORT_MB: u32 = 64;
/// Past this much of its own memory, a game collects as when the console is short (Bloons TD 5, whose objects swing by
/// some 200,000 as it plays, filled its own before the console's). Its memory goes to 512 MB with xsdk-edge's swap, but
/// this stays where everything still fits in the console's: only what the collector can't free in time goes to the
/// slow swap file.
const COLLECT_FROM_MB: usize = 264;
/// While the collector is held for the swap, what comes back from the file each frame, at most.
const BRING_BACK_MB: u32 = 2;
/// The longest the collector is held for the swap, and the most the memory in use may grow meanwhile: past either, it
/// goes again whatever's in the file, or the memory would only grow.
const HOLD_MOST: Duration = Duration::from_secs(20);
const HOLD_GROWTH_MB: usize = 48;
/// Fewer objects than this aren't worth a whole collection.
const FEW_OBJECTS: usize = 50_000;

pub struct Session {
    /// What the pictures took when last looked through.
    settled: usize,
    /// How many objects the collector left when last made to finish.
    collected: usize,
    /// Whether the collector went back to its usual pace.
    usual_pace: bool,
    /// While some of the game's memory is in the swap file: since when the collector has been held, and the memory in
    /// use then (`hold_while_swapped`).
    swap_hold: Option<(Instant, usize)>,
    /// Each player's, as Settings has them.
    binds: [Binds; PLAYERS],
    /// How much faster than usual each player's pointer moves.
    mouse_speeds: [f32; PLAYERS],
    quality: SharedQuality,
    player: Arc<Mutex<Player>>,
    /// The player's videos, decoded on a thread of their own: the frames done since go up each tick.
    videos: crate::video::Videos,
    pool: LocalPool,
    frame: Rc<RefCell<Frame>>,
    last: Instant,
    /// Each player's pointer. The game has one mouse, which goes to a pointer when it moves or clicks.
    pub pointers: [(f32, f32); PLAYERS],
    /// When each pointer last moved, as it hides after a while.
    pub pointed: [Option<Instant>; PLAYERS],
    /// Each player's buttons down, left and right.
    clicking: [[bool; 2]; PLAYERS],
    /// Where the game's mouse is.
    mouse: (f32, f32),
    /// Where the game shows on the screen, left, top, right and bottom: the pointers stay within it.
    shown: (f32, f32, f32, f32),
    /// A button of the launcher's drawn over the game, x, y, width and height: a left click on it is the launcher's,
    /// and sets `button_pressed`.
    pub button: Option<(f32, f32, f32, f32)>,
    pub button_pressed: bool,
    /// The players whose left button went down on that button: its release is the launcher's too.
    on_button: [bool; PLAYERS],
    /// Of each controller.
    quiet: [u32; PLAYERS],
    held: Vec<Key>,
    /// The USB keyboard's keys the game has down, by their virtual keys.
    keyboard: Vec<(u16, KeyDescriptor)>,
    /// A USB mouse, a pointer of its own beside the players': where it moved to this frame, its buttons and its
    /// wheel's notches, for `input`; where it is, when it last moved, and its buttons down, left and right.
    usb: (Option<(f32, f32)>, u32, i32),
    pub usb_at: (f32, f32),
    pub usb_pointed: Option<Instant>,
    usb_clicking: [bool; 2],
    usb_on_button: bool,
    speaker: Speaker,
    typing: VecDeque<char>,
    /// Since when, frames drawn, time in scripts and time drawing: for the log.
    stats: (Instant, u32, Duration, Duration),
    /// Since when frames are counted, how many, and how many a second there were before that.
    rate: (Instant, u32, u32),
}
impl Session {
    pub fn start(id: &str, workers: &Workers, speaker: &Speaker, settings: &Settings) -> Result<Self, String> {
        let game = library::open(id).ok_or("The game's files can't be read.")?;
        let (url, vars) = movie_of(&game.launch, &game.files)?;
        let pool = LocalPool::new();
        let frame = Rc::new(RefCell::new(Frame::default()));
        let size = ViewportDimensions { width: WIDTH as u32, height: HEIGHT as u32, scale_factor: 1.0 };
        let navigator = Navigator {
            base: url.clone(),
            files: game.files,
            legacy: game.legacy,
            workers: workers.clone(),
            spawner: pool.spawner(),
        };
        let quality = SharedQuality::new(settings.own_quality(id).into());
        host::recompile(settings.recompiler(Some(id)));
        let started = Instant::now();
        let videos = crate::video::Videos::default();
        let player = PlayerBuilder::new()
            .with_renderer(XenonRenderer::new(size, frame.clone(), quality.clone()))
            .with_audio(Sound::new(speaker.clone()))
            .with_navigator(navigator)
            .with_storage(Box::new(library::Saves::new(id)))
            .with_video(videos.clone())
            .with_viewport_dimensions(size.width, size.height, 1.0)
            .with_letterbox(Letterbox::On)
            // Games that ask for no scaling expect a window of their own size.
            .with_scale_mode(StageScaleMode::ShowAll, true)
            .with_align(StageAlign::empty(), true)
            .with_max_execution_duration(Duration::from_secs(120))
            .with_quality(settings.quality(Some(id)))
            .with_autoplay(true)
            .build();
        eprintln!("Ruffle started in {} ms; loading {url}", started.elapsed().as_millis());
        {
            let mut p = player.lock().unwrap();
            p.audio_mut().play();
            let about = |h: &swf::HeaderExt| {
                eprintln!("movie: version {}, {} frames a second, ActionScript {}", h.version(), h.frame_rate(), if h.is_action_script_3() { 3 } else { 1 });
            };
            p.fetch_root_movie(url.to_string(), vars, Box::new(about));
        }
        Ok(Self {
            settled: host::texture_bytes(),
            collected: 0,
            usual_pace: false,
            swap_hold: None,
            binds: std::array::from_fn(|n| settings.binds(Some(id), n)),
            mouse_speeds: mouse_speeds(id, settings),
            quality,
            player,
            videos,
            pool,
            frame,
            last: Instant::now(),
            pointers: [(WIDTH / 2.0, HEIGHT / 2.0); PLAYERS],
            shown: (0.0, 0.0, WIDTH - 1.0, HEIGHT - 1.0),
            button: None,
            button_pressed: false,
            on_button: [false; PLAYERS],
            pointed: [None; PLAYERS],
            clicking: [[false; 2]; PLAYERS],
            mouse: (WIDTH / 2.0, HEIGHT / 2.0),
            quiet: [u32::MAX; PLAYERS],
            held: Vec::new(),
            keyboard: Vec::new(),
            usb: (None, 0, 0),
            usb_at: (WIDTH / 2.0, HEIGHT / 2.0),
            usb_pointed: None,
            usb_clicking: [false; 2],
            usb_on_button: false,
            speaker: speaker.clone(),
            typing: VecDeque::new(),
            stats: (Instant::now(), 0, Duration::ZERO, Duration::ZERO),
            rate: (Instant::now(), 0, 0),
        })
    }
    pub fn pause(&mut self, paused: bool) {
        self.release();
        self.player.lock().unwrap().set_is_playing(!paused);
        self.last = Instant::now();
    }
    /// Takes up what the menu changed.
    pub fn configure(&mut self, id: &str, settings: &Settings) {
        self.binds = std::array::from_fn(|n| settings.binds(Some(id), n));
        self.mouse_speeds = mouse_speeds(id, settings);
        let quality = settings.own_quality(id);
        if quality != self.quality.get() {
            self.quality.set(quality);
            apply_quality(settings.quality(Some(id)));
        }
    }
    fn send(&self, event: PlayerEvent) {
        self.player.lock().unwrap().handle_event(event);
    }
    fn release(&mut self) {
        for key in std::mem::take(&mut self.held) {
            self.send(PlayerEvent::KeyUp { key: key.descriptor() });
        }
        for (_, key) in std::mem::take(&mut self.keyboard) {
            self.send(PlayerEvent::KeyUp { key });
        }
        let clicking = std::mem::take(&mut self.clicking);
        let usb_clicking = std::mem::take(&mut self.usb_clicking);
        for (n, button) in [MouseButton::Left, MouseButton::Right].into_iter().enumerate() {
            if clicking.iter().any(|c| c[n]) || usb_clicking[n] {
                self.send(PlayerEvent::MouseUp { x: self.mouse.0.into(), y: self.mouse.1.into(), button });
            }
        }
        self.quiet = [u32::MAX; PLAYERS];
    }
    /// A text from the on-screen keyboard, which the game gets a letter at a time.
    pub fn type_text(&mut self, text: Vec<char>) {
        self.typing.extend(text);
    }
    /// The top of the game on the screen.
    pub fn top(&self) -> f32 {
        self.shown.1 - 1.0
    }
    /// A USB keyboard's keys, as they are: down, up, and repeats while held, with the characters they type.
    pub fn keyboard(&mut self, keys: &[Keystroke]) {
        for k in keys {
            let Some(key) = from_vk(k.vk, k.ch) else { continue };
            if k.down {
                self.send(PlayerEvent::KeyDown { key });
                if let Some(c) = k.text() {
                    self.send(PlayerEvent::TextInput { codepoint: c });
                }
                if !self.keyboard.iter().any(|&(vk, _)| vk == k.vk) {
                    self.keyboard.push((k.vk, key));
                }
            } else if let Some(at) = self.keyboard.iter().position(|&(vk, _)| vk == k.vk) {
                // Up as it went down, whatever Shift does to its character meanwhile.
                let (_, key) = self.keyboard.swap_remove(at);
                self.send(PlayerEvent::KeyUp { key });
            }
        }
    }
    /// A USB mouse this frame, before `input`: where it put the pointer if it moved, its buttons held
    /// (`host::mouse_button`) and its wheel's notches.
    pub fn usb_mouse(&mut self, at: Option<(f32, f32)>, buttons: u32, wheel: i32) {
        self.usb = (at, buttons, wheel);
    }
    pub fn input(&mut self, pads: &Pads, dt: f32) {
        if let Some(c) = self.typing.pop_front() {
            let key = Key::Char(c);
            self.send(PlayerEvent::KeyDown { key: key.descriptor() });
            self.send(PlayerEvent::TextInput { codepoint: c });
            self.send(PlayerEvent::KeyUp { key: key.descriptor() });
        }
        let mut keys = Vec::new();
        // Each controller by its player's controls; the game has the keys of all.
        for (player, pad) in pads.each.iter().enumerate() {
            // Buttons held since the menu aren't the game's until they're let go.
            self.quiet[player] &= pad.buttons;
            let buttons = pad.buttons & !self.quiet[player];
            let (mut push, mut clicks) = ((0.0f32, 0.0f32), [false; 2]);
            for (n, (input, bind)) in INPUTS.iter().zip(&self.binds[player]).enumerate() {
                match *bind {
                    Bind::Stick(stick) => {
                        let at = if n == LEFT_STICK { pad.left } else { pad.right };
                        keys.extend(stick_keys(stick, at));
                        if stick == Stick::Mouse {
                            push = (push.0 + at.0, push.1 + at.1);
                        }
                    }
                    _ if buttons & input.button == 0 => {}
                    Bind::Key(key) => keys.push(key),
                    Bind::Click => clicks[0] = true,
                    Bind::RightClick => clicks[1] = true,
                    Bind::Nothing => {}
                }
            }
            if let Some((x, y)) = pad.point_at {
                let (left, top, right, bottom) = self.shown;
                self.pointers[player] = (x.clamp(left, right), y.clamp(top, bottom));
                self.pointed[player] = Some(Instant::now());
                self.move_mouse(player);
            }
            self.point(player, push, clicks, dt);
        }
        self.usb_point();
        let held = std::mem::take(&mut self.held);
        for key in held.iter().filter(|k| !keys.contains(k)) {
            self.send(PlayerEvent::KeyUp { key: key.descriptor() });
        }
        for (i, key) in keys.iter().enumerate() {
            if !held.contains(key) && !keys[..i].contains(key) {
                self.send(PlayerEvent::KeyDown { key: key.descriptor() });
                if let Key::Char(c) = key {
                    self.send(PlayerEvent::TextInput { codepoint: *c });
                }
            }
        }
        self.held = keys;
    }
    /// A player's pointer: moved by a push, from -1 to 1 an axis, and the buttons it holds down.
    fn point(&mut self, player: usize, push: (f32, f32), clicks: [bool; 2], dt: f32) {
        let at = &mut self.pointers[player];
        if push != (0.0, 0.0) {
            // Slow near the middle, for small buttons.
            let speed = 900.0 * self.mouse_speeds[player] * push.0.hypot(push.1).min(1.0).max(0.15);
            // Within the game, as one that follows the mouse loses it when it leaves (Zombotron's aim).
            let (left, top, right, bottom) = self.shown;
            at.0 = (at.0 + push.0 * speed * dt).clamp(left, right);
            at.1 = (at.1 + push.1 * speed * dt).clamp(top, bottom);
            self.pointed[player] = Some(Instant::now());
            self.move_mouse(player);
        }
        for (n, button) in [MouseButton::Left, MouseButton::Right].into_iter().enumerate() {
            if clicks[n] == self.clicking[player][n] {
                continue;
            }
            self.clicking[player][n] = clicks[n];
            self.pointed[player] = Some(Instant::now());
            if n == 0 {
                let (x, y) = self.pointers[player];
                if clicks[0] && self.button.is_some_and(|(bx, by, bw, bh)| x >= bx && x < bx + bw && y >= by && y < by + bh) {
                    self.on_button[player] = true;
                    self.button_pressed = true;
                    continue;
                }
                if !clicks[0] && std::mem::take(&mut self.on_button[player]) {
                    continue;
                }
            }
            // The game's button is down while any player's is, or the USB mouse's.
            if self.clicking.iter().enumerate().any(|(p, c)| p != player && c[n]) || self.usb_clicking[n] {
                continue;
            }
            self.move_mouse(player);
            let (x, y) = (self.mouse.0.into(), self.mouse.1.into());
            self.send(if clicks[n] { PlayerEvent::MouseDown { x, y, button, index: None } } else { PlayerEvent::MouseUp { x, y, button } });
        }
    }
    fn move_mouse(&mut self, player: usize) {
        self.move_mouse_to(self.pointers[player]);
    }
    fn move_mouse_to(&mut self, at: (f32, f32)) {
        if self.mouse != at {
            self.mouse = at;
            self.send(PlayerEvent::MouseMove { x: self.mouse.0.into(), y: self.mouse.1.into() });
        }
    }
    /// The USB mouse's pointer: moved, clicking and turning the wheel as `usb_mouse` said.
    fn usb_point(&mut self) {
        let (at, buttons, wheel) = std::mem::take(&mut self.usb);
        let now = Instant::now();
        if let Some((x, y)) = at {
            let (left, top, right, bottom) = self.shown;
            self.usb_at = (x.clamp(left, right), y.clamp(top, bottom));
            self.usb_pointed = Some(now);
            self.move_mouse_to(self.usb_at);
        }
        if wheel != 0 {
            self.usb_pointed = Some(now);
            self.move_mouse_to(self.usb_at);
            self.send(PlayerEvent::MouseWheel { delta: MouseWheelDelta::Lines(wheel.into()) });
        }
        for (n, (button, bit)) in [(MouseButton::Left, host::mouse_button::LEFT), (MouseButton::Right, host::mouse_button::RIGHT)].into_iter().enumerate() {
            let down = buttons & bit != 0;
            if down == self.usb_clicking[n] {
                continue;
            }
            self.usb_clicking[n] = down;
            self.usb_pointed = Some(now);
            if n == 0 {
                let (x, y) = self.usb_at;
                if down && self.button.is_some_and(|(bx, by, bw, bh)| x >= bx && x < bx + bw && y >= by && y < by + bh) {
                    self.usb_on_button = true;
                    self.button_pressed = true;
                    continue;
                }
                if !down && std::mem::take(&mut self.usb_on_button) {
                    continue;
                }
            }
            if self.clicking.iter().any(|c| c[n]) {
                continue;
            }
            self.move_mouse_to(self.usb_at);
            let (x, y) = (self.mouse.0.into(), self.mouse.1.into());
            self.send(if down { PlayerEvent::MouseDown { x, y, button, index: None } } else { PlayerEvent::MouseUp { x, y, button } });
        }
    }
    /// Runs the game up to now. Whether it has something new to show.
    pub fn tick(&mut self) -> bool {
        self.pool.run_until_stalled();
        crate::library::write_saves();
        let now = Instant::now();
        // A long stall, such as a load, isn't caught up with.
        let dt = (now - self.last).min(Duration::from_millis(250));
        self.last = now;
        let mut p = self.player.lock().unwrap();
        p.tick(FloatDuration::from_std(dt));
        let shown = p.mutate_with_update_context(|context| context.stage.shown_bounds());
        // A pixel inside on every side: on the edge itself, rounding may put it just outside (Zombotron's aim, at the left).
        let (left, top) = (shown.x_min.to_pixels().max(0.0) as f32 + 1.0, shown.y_min.to_pixels().max(0.0) as f32 + 1.0);
        let (right, bottom) = ((shown.x_max.to_pixels() as f32 - 1.0).min(WIDTH - 1.0), (shown.y_max.to_pixels() as f32 - 1.0).min(HEIGHT - 1.0));
        if left < right && top < bottom && self.shown != (left, top, right, bottom) {
            self.shown = (left, top, right, bottom);
            for at in self.pointers.iter_mut().chain([&mut self.usb_at]) {
                *at = (at.0.clamp(left, right), at.1.clamp(top, bottom));
            }
        }
        let held = Self::hold_while_swapped(&mut self.swap_hold, &mut p, now);
        // A game may make pictures and drop them faster than Ruffle would come to notice.
        let bytes = host::texture_bytes();
        self.settled = self.settled.min(bytes);
        if !held && bytes > self.settled + NEW_PICTURES {
            let began = Instant::now();
            p.collect_garbage();
            self.settled = host::texture_bytes();
            eprintln!("pictures took {} MB, now {} MB; {} ms to look", bytes >> 20, self.settled >> 20, began.elapsed().as_millis());
        }
        let objects = p.object_count();
        let near_end = host::memory_used() >> 20 >= COLLECT_FROM_MB;
        if near_end && !self.usual_pace {
            p.collect_at_usual_pace();
            self.usual_pace = true;
        }
        if !held && objects > FEW_OBJECTS.max(self.collected + self.collected / 2) && (host::memory_free_mb() < SHORT_MB || near_end) {
            let began = Instant::now();
            p.collect_garbage();
            self.collected = p.object_count();
            eprintln!("memory short: {objects} objects, {} after a whole collection, {} ms", self.collected, began.elapsed().as_millis());
        }
        self.stats.2 += now.elapsed();
        if self.stats.0.elapsed() > Duration::from_secs(10) {
            let (since, shown, busy, drawing) = self.stats;
            eprintln!("{:.1} frames a second, {:.0}% of the time in scripts, {:.0}% drawing; wants {}", shown as f32 / since.elapsed().as_secs_f32(),
                busy.as_secs_f32() / since.elapsed().as_secs_f32() * 100.0,
                drawing.as_secs_f32() / since.elapsed().as_secs_f32() * 100.0, p.frame_rate());
            eprintln!("{} objects; {} MB of memory", p.object_count(), host::memory_used() >> 20);
            let (packed, mb) = crate::stamp::packed();
            if packed > 0 {
                eprintln!("{packed} pictures packed away, in {mb} MB, with {} MB free", host::memory_free_mb());
            }
            if let Some(done) = host::recompiled() {
                eprintln!("recompiler: {done}");
            }
            #[cfg(feature = "probe")]
            ruffle_core::probe::report(shown);
            self.stats = (now, 0, Duration::ZERO, Duration::ZERO);
        }
        let new = self.videos.show() | p.needs_render();
        self.rate.1 += new as u32;
        let since = self.rate.0.elapsed().as_secs_f32();
        if since >= 0.5 {
            self.rate = (Instant::now(), 0, (self.rate.1 as f32 / since).round() as u32);
        }
        new
    }
    /// Holds the collector while some of the game's memory is in the swap file, bringing it back a little each frame
    /// where there's room; whether it's held. Collecting reads objects all over the memory, and each one in the file came
    /// back by sending another out: Bloons TD 5's map pages froze for minutes. It goes again once all is back, or after
    /// `HOLD_MOST`, or once the memory in use grew `HOLD_GROWTH_MB`.
    fn hold_while_swapped(swap_hold: &mut Option<(Instant, usize)>, p: &mut Player, now: Instant) -> bool {
        let swapped = host::memory_swapped_mb();
        let left = if swapped > 0 { host::memory_bring_back(BRING_BACK_MB) } else { 0 };
        let used = host::memory_used();
        let hold = match *swap_hold {
            _ if left == 0 => false,
            None => true,
            Some((since, at)) => now - since < HOLD_MOST && used < at + (HOLD_GROWTH_MB << 20),
        };
        match (hold, *swap_hold) {
            (true, None) => {
                *swap_hold = Some((now, used));
                p.hold_collection(true);
                eprintln!("swap: the collector held, {left} MB in the file");
            }
            (false, Some((since, at))) => {
                *swap_hold = None;
                p.hold_collection(false);
                eprintln!("swap: the collector goes again after {:.1} s, {left} MB in the file, {} MB more in use",
                    (now - since).as_secs_f32(), used.saturating_sub(at) >> 20);
            }
            _ => {}
        }
        hold
    }
    /// New frames of the game shown a second; the pointer's moves don't count.
    pub fn fps(&self) -> u32 {
        self.rate.2
    }
    pub fn render(&mut self) -> Frame {
        self.stats.1 += 1;
        let started = Instant::now();
        self.player.lock().unwrap().render();
        self.stats.3 += started.elapsed();
        self.frame.take()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // The sound thread lets go of the mixer before the game does; dropping the player writes its saves.
        *self.speaker.lock().unwrap() = None;
    }
}

/// How much faster than usual each player's pointer moves in a game.
fn mouse_speeds(id: &str, settings: &Settings) -> [f32; PLAYERS] {
    std::array::from_fn(|n| f32::from(settings.mouse_speed(Some(id), n)) / f32::from(crate::settings::MOUSE_SPEED))
}
