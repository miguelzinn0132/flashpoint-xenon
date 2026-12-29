//! flashpoint-xenon: Flashpoint Archive's Flash games on the Xbox 360, played by Ruffle.

mod alloc;
mod catalog;
mod crash;
mod cursor;
mod game;
mod gfx;
mod host;
mod keys;
mod library;
mod menu;
mod net;
mod renderer;
mod settings;
mod stamp;
mod text;
mod ui;
mod update;
mod video;

use game::Session;
use gfx::{HEIGHT, Pass, WIDTH};
use host::{Pad, button::*};
use menu::{Menu, Outcome};
use std::time::{Duration, Instant};
use cursor::Cursor;
use ui::{Action, Browser, Canvas};

/// Buttons newly down, with the directions repeating while held. The left stick counts as the D-pad.
#[derive(Default)]
struct Presses {
    held: u32,
    since: Option<Instant>,
}
impl Presses {
    fn next(&mut self, pad: &Pad) -> u32 {
        let mut now = pad.buttons;
        let (x, y) = pad.left;
        if x.abs() > y.abs() {
            now |= if x < -0.5 { LEFT } else if x > 0.5 { RIGHT } else { 0 };
        } else {
            now |= if y < -0.5 { UP } else if y > 0.5 { DOWN } else { 0 };
        }
        let mut pressed = now & !self.held;
        const REPEATING: u32 = UP | DOWN | LEFT | RIGHT | LB | RB;
        if pressed & REPEATING != 0 {
            self.since = Some(Instant::now() + Duration::from_millis(380));
        } else if now & REPEATING != 0 && self.since.is_some_and(|t| t <= Instant::now()) {
            pressed |= now & REPEATING;
            self.since = Some(Instant::now() + Duration::from_millis(75));
        }
        self.held = now;
        pressed
    }
}

/// The swap warning's fixed parts and digits, read back from the GPU, where there's a swap: the host makes the warning
/// of them with its turning sign and meter, which the frames show, and draws it over the frame on screen while the
/// game is stuck in one long frame and draws none of its own (Bloons TD 5's map pages).
fn swap_banner(canvas: &mut Canvas) -> Option<Vec<u8>> {
    // Where there's one at all, for the player may turn it on in the menu while playing.
    if !host::swap_there() {
        return None;
    }
    let (w, h) = (ui::SWAP_BAR.0 as u32, (ui::SWAP_BAR.1 + ui::SWAP_GLYPHS) as u32);
    let texture = host::Texture::new(w, h);
    if texture.id == 0 {
        return None;
    }
    let mut pass = Pass::new(w as f32, h as f32);
    canvas.swap_bar(&mut pass, 0.0, 0.0);
    let mut words = Vec::new();
    pass.finish(texture.id, Some([0.0; 4]), &mut words);
    host::run(&words);
    Some(texture.read(0, 0, w, h))
}

fn show(canvas: &mut Canvas, mut words: Vec<u32>, pass: Pass, clear: [f32; 4]) {
    pass.finish(0, Some(clear), &mut words);
    host::run(&words);
    host::show();
    stamp::after_frame();
    canvas.text.end_frame();
}

/// Plays until the player goes back. What went wrong, if it couldn't start.
/// Whether the controller was used: a button went down or a stick was pushed well over.
fn pad_used(pad: &Pad, pressed: u32) -> bool {
    pressed & pad.buttons != 0 || pad.left.0.hypot(pad.left.1) > 0.5 || pad.right.0.hypot(pad.right.1) > 0.5
}

#[expect(clippy::too_many_arguments)]
fn play(id: &str, title: &str, canvas: &mut Canvas, cursor: &mut Cursor, workers: &net::Workers, speaker: &game::Speaker, settings: &mut settings::Settings) -> Result<(), String> {
    'restart: loop {
        for _ in 0..2 {
            let mut pass = Pass::new(WIDTH, HEIGHT);
            canvas.loading(&mut pass, title, "Starting...      Select opens the menu");
            show(canvas, Vec::new(), pass, [0.0, 0.0, 0.0, 1.0]);
        }
        // For a crash report: which game the log's lines after this are from.
        eprintln!("playing: {title} ({id})");
        let mut session = Session::start(id, workers, speaker, settings)?;
        // The swap warning for the host to draw over the frame on screen as pages go out, kept where it goes.
        let banner = swap_banner(canvas);
        let mut banner_top = f32::NAN;
        // The warning as the host has it now, and its pixels as they came.
        let (bar_w, bar_h) = (ui::SWAP_BAR.0 as u32, ui::SWAP_BAR.1 as u32);
        let warning = banner.as_ref().map(|_| host::Texture::new(bar_w, bar_h)).filter(|t| t.id != 0);
        let mut warning_pixels = vec![0u8; (bar_w * bar_h * 4) as usize];
        let mut warning_ready = false;
        // Played now; the time is counted while the menu is closed, and kept a minute at a time and at the end.
        settings.add_playtime(id, 0);
        let mut ran = Duration::ZERO;
        let (mut presses, mut menu, mut last) = (Presses { held: u32::MAX, since: None }, None::<Menu>, Instant::now());
        let mut pointer_shown = [false; keys::PLAYERS];
        let mut mouse_shown = false;
        let mut fps_shown = 0;
        let mut swap_shown = false;
        // Closed with its X, the warning stays away until the swap is empty again.
        let mut swap_closed = false;
        let mut swap_hover = false;
        let steady = std::env::var_os("FPX_STEADY_POINTER").is_some();
        while host::is_running() {
            let pad = host::read_pads();
            // A USB keyboard's keys are the game's, but F1 opens the menu, and the menu takes them as buttons too.
            let keys = host::read_keys();
            // A USB mouse has a pointer of its own over the game, beside the players'; its middle button opens the menu.
            if menu.is_none() {
                cursor.place(session.usb_at);
            }
            cursor.read(settings, Some(id));
            let mut with_keys = *pad;
            with_keys.buttons |= if menu.is_some() { keys.buttons } else { keys.buttons & BACK };
            if cursor.buttons & host::mouse_button::MIDDLE != 0 {
                with_keys.buttons |= BACK;
            }
            let mut pressed = presses.next(&with_keys);
            ui::note_input(&keys, &pad, pressed);
            if pad_used(&pad, pressed) || keys.list.iter().any(|k| k.down) {
                cursor.hide();
            }
            // Typing into the game, the keys are letters, not buttons.
            let typing = menu.as_ref().is_some_and(Menu::typing);
            if typing {
                pressed &= !(keys.buttons & !pad.buttons);
            }
            // A test's controller script counts frames, so the pointer does too.
            let step = last.elapsed();
            let dt = if steady { 1.0 / 60.0 } else { step.as_secs_f32().min(0.1) };
            last = Instant::now();
            if menu.is_none() {
                ran += step.min(Duration::from_secs(1));
                if ran >= Duration::from_secs(60) {
                    settings.add_playtime(id, 60);
                    ran -= Duration::from_secs(60);
                }
            }
            let mut draw = true;
            if let Some(open) = &mut menu {
                if cursor.used {
                    pressed |= open.mouse(cursor);
                }
                let mut outcome = if typing { open.type_keys(&keys.list) } else { Outcome::Stay };
                if outcome == Outcome::Stay {
                    outcome = open.input(pressed, settings);
                }
                session.configure(id, settings);
                let resume = match outcome {
                    Outcome::Restart => {
                        settings.add_playtime(id, ran.as_secs());
                        continue 'restart;
                    }
                    Outcome::Exit => {
                        settings.add_playtime(id, ran.as_secs());
                        return Ok(());
                    }
                    Outcome::Type(text) => {
                        session.type_text(text);
                        true
                    }
                    outcome => outcome == Outcome::Close,
                };
                if resume {
                    session.pause(false);
                    menu = None;
                }
            } else if pressed & BACK != 0 {
                session.pause(true);
                menu = Some(Menu::running(id, title));
            } else if pressed & (LB | RB) != 0 && pad.buttons & (LB | RB) == LB | RB {
                session.pause(true);
                menu = Some(Menu::keyboard(id, title));
            } else {
                let before = (session.pointers, session.usb_at);
                if let Some(rgba) = &banner
                    && session.top() != banner_top
                {
                    banner_top = session.top();
                    let (x, y) = ui::Canvas::swap_bar_at(banner_top);
                    host::set_swap_banner(rgba, bar_w, (ui::SWAP_BAR.1 + ui::SWAP_GLYPHS) as u32, x as u32, y as u32);
                }
                session.button = swap_shown.then(|| ui::Canvas::swap_close(session.top()));
                session.keyboard(&keys.list);
                let mouse_buttons = cursor.buttons & !host::mouse_button::MIDDLE;
                session.usb_mouse(cursor.moved.then_some(cursor.at), if cursor.used { mouse_buttons } else { 0 }, cursor.wheel);
                session.input(&pad, dt);
                if std::mem::take(&mut session.button_pressed) {
                    swap_closed = true;
                }
                let visible = session.pointed.map(|t| t.is_some_and(|t| t.elapsed() < Duration::from_secs(4)));
                let mouse_visible = session.usb_pointed.is_some_and(|t| t.elapsed() < Duration::from_secs(4));
                draw = session.tick() || before != (session.pointers, session.usb_at) || visible != pointer_shown || mouse_visible != mouse_shown;
                draw |= settings.show_fps && session.fps() != fps_shown;
                // Shown from a little before the swap starts: a game that needs much more at once can stop for a
                // long time while pages go to the drive, drawing nothing new (at 128 MB free, it was up all through
                // Bloons TD 5's menus).
                let near_full = host::memory_swap_ready()
                    && (host::memory_swapped_mb() > 0 || host::memory_free_mb() < SWAP_WARNING_FREE_MB);
                swap_closed &= near_full;
                let showing = near_full && !swap_closed;
                draw |= showing != swap_shown;
                swap_shown = showing;
                // Lit while a pointer that's showing is over the X.
                let (bx, by, bw, bh) = ui::Canvas::swap_close(session.top());
                let over = |(x, y): (f32, f32)| x >= bx && x < bx + bw && y >= by && y < by + bh;
                let hover = showing && ((0..keys::PLAYERS).any(|n| visible[n] && over(session.pointers[n])) || mouse_visible && over(session.usb_at));
                draw |= hover != swap_hover;
                swap_hover = hover;
                pointer_shown = visible;
                mouse_shown = mouse_visible;
            }
            // Its sign turns while pages move.
            if let Some(texture) = &warning {
                let state = if swap_shown { 1 } else if swap_closed { 2 } else { 0 };
                if host::swap_overlay_into(state, &mut warning_pixels) {
                    texture.write(0, 0, bar_w, bar_h, &warning_pixels, bar_w * 4);
                    warning_ready = true;
                    draw = true;
                }
            }
            if !draw {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let frame = session.render();
            let mut pass = Pass::new(WIDTH, HEIGHT);
            pass.words = frame.draws;
            pass.no_scissor();
            if settings.show_fps {
                fps_shown = session.fps();
                canvas.fps(&mut pass, fps_shown);
            }
            if let Some(texture) = warning.as_ref().filter(|_| swap_shown && warning_ready) {
                canvas.swap_warning(&mut pass, session.top(), texture, swap_hover);
            }
            if let Some(menu) = &menu {
                menu.draw(canvas, &mut pass, settings);
                if cursor.used {
                    canvas.mouse_pointer(&mut pass, cursor.at.0, cursor.at.1);
                }
            } else {
                // The last to move on top.
                let mut shown: Vec<usize> = (0..keys::PLAYERS).filter(|&n| pointer_shown[n]).collect();
                shown.sort_by_key(|&n| session.pointed[n]);
                for n in shown {
                    canvas.pointer(&mut pass, session.pointers[n].0, session.pointers[n].1, ui::POINTERS[n]);
                }
                // The USB mouse's, black edged in white, over them.
                if mouse_shown {
                    canvas.mouse_pointer(&mut pass, session.usb_at.0, session.usb_at.1);
                }
            }
            show(canvas, frame.before, pass, frame.clear);
            ui::hits_drawn();
        }
        settings.add_playtime(id, ran.as_secs());
        return Ok(());
    }
}

/// With less than this free and a swap file, the swap warning is up.
const SWAP_WARNING_FREE_MB: u32 = 64;

#[global_allocator]
static BLOCKS: alloc::Blocks = alloc::Blocks;

fn main() {
    alloc::keep_blocks();
    host::blend_natively();
    let mut settings = settings::Settings::load();
    host::set_swap(settings.swap);
    // The USB mouse's hooks go in now, so a mouse plugged in from here on is Flashpoint's.
    host::mouse_there();
    let mut cursor = Cursor::default();
    let workers = net::Workers::new();
    let speaker = game::speaker();
    let mut canvas = Canvas::new();
    let mut browser = Browser::new(workers.clone(), &settings);
    let mut presses = Presses::default();

    // For tests: --play <id> starts a game, downloading it first if need be.
    let args: Vec<String> = std::env::args().collect();
    // --play <id> again for one after it, in the same run.
    let mut queue: Vec<catalog::Entry> = args
        .windows(2)
        .filter(|w| w[0] == "--play")
        .map(|w| catalog::Entry { id: w[1].clone(), title: "Test".into(), developer: String::new(), extreme: false })
        .rev()
        .collect();
    let mut wanted = queue.pop();

    while host::is_running() {
        let pad = host::read_pads();
        // A USB keyboard's arrows, Enter and Escape as the controller's buttons, but not while it's typing a search.
        let keys = host::read_keys();
        let typing = browser.typing();
        let mut with_keys = *pad;
        with_keys.buttons |= keys.buttons;
        cursor.read(&settings, None);
        let mut pressed = presses.next(&with_keys);
        ui::note_input(&keys, &pad, pressed);
        if typing {
            pressed &= !(keys.buttons & !pad.buttons);
        }
        if pad_used(&pad, pressed) || keys.list.iter().any(|k| k.down) {
            cursor.hide();
        }
        if cursor.used {
            pressed |= browser.mouse(&cursor);
        }
        browser.type_keys(&keys.list, &mut settings);
        browser.input(pressed, (pad.right.1 + keys.scroll).clamp(-1.0, 1.0) * 12.0, &mut settings);
        if let Some(entry) = wanted.take() {
            browser.begin(entry);
        }
        let action = browser.update(&settings);
        if let Action::Quit = action {
            return;
        }
        if let Action::Play(entry) = action {
            browser.rest();
            if let Err(e) = play(&entry.id, &entry.title, &mut canvas, &mut cursor, &workers, &speaker, &mut settings) {
                browser.notice(&entry.title, &e);
            }
            // What the game had and freed goes back to the console, for the next one's textures.
            alloc::park();
            eprintln!("after the game: {} MB of its memory given back", alloc::parked() >> 20);
            wanted = queue.pop();
            // The launcher's own, after the game's quality.
            host::screen_samples(4);
            presses.held = u32::MAX;
        }
        let mut pass = Pass::new(WIDTH, HEIGHT);
        browser.draw(&mut canvas, &mut pass, &settings);
        if cursor.used {
            canvas.mouse_pointer(&mut pass, cursor.at.0, cursor.at.1);
        }
        show(&mut canvas, Vec::new(), pass, [0.0, 0.0, 0.0, 1.0]);
        ui::hits_drawn();
    }
}
