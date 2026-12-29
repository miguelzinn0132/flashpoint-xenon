//! A USB mouse's pointer, in the launcher, the menus and over a game: where it is, how the mouse's counts move it, and
//! what its buttons did since the last frame.

use crate::gfx::{HEIGHT, WIDTH};
use crate::host::{self, Mouse};
use crate::settings::Settings;
use std::time::Instant;

/// Pixels a count at each sensitivity, from 1: 5 moves a pixel a count, as a mouse on a PC does at first.
const SENSITIVITY: [f32; 10] = [0.3, 0.4, 0.55, 0.75, 1.0, 1.25, 1.55, 1.9, 2.35, 2.9];
/// How much acceleration each setting adds: the gain moved fast is 1 and this more, and moved slowly a little under 1.
const ACCELERATION: [f32; 4] = [0.0, 0.5, 1.0, 1.6];
/// Speeds, in counts a millisecond, from which the gain starts going up and at which it's all there.
const SLOW: f32 = 0.15;
const FAST: f32 = 2.5;

pub struct Cursor {
    pub at: (f32, f32),
    /// Whether the mouse was used since the controller: the pointer shows, and the hints are the mouse's.
    pub used: bool,
    /// Buttons held (`host::mouse_button`), and those that went down and up this frame.
    pub buttons: u32,
    pub pressed: u32,
    pub released: u32,
    /// The wheel's notches this frame, away from the player positive.
    pub wheel: i32,
    /// Whether it moved this frame.
    pub moved: bool,
    pub plugged: bool,
    /// What's left of a pixel from the frames before, so a slow mouse moves at all.
    rest: (f32, f32),
    last: Instant,
}
impl Default for Cursor {
    fn default() -> Self {
        Self { at: (WIDTH / 2.0, HEIGHT / 2.0), used: false, buttons: 0, pressed: 0, released: 0, wheel: 0, moved: false, plugged: false, rest: (0.0, 0.0), last: Instant::now() }
    }
}
impl Cursor {
    /// The mouse since the last frame.
    /// `game` is the one being played, whose own mouse settings it takes, or None in the menus.
    pub fn read(&mut self, settings: &Settings, game: Option<&str>) -> Mouse {
        let m = host::read_mouse();
        let dt = self.last.elapsed().as_secs_f32().clamp(0.001, 0.1);
        self.last = Instant::now();
        let plugged_now = m.plugged && !self.plugged;
        self.plugged = m.plugged;
        let (dx, dy) = motion(m.dx, m.dy, dt, settings, game);
        let (x, y) = (self.rest.0 + dx, self.rest.1 + dy);
        let to = ((self.at.0 + x).clamp(0.0, WIDTH - 1.0), (self.at.1 + y).clamp(0.0, HEIGHT - 1.0));
        self.moved = m.dx != 0 || m.dy != 0;
        // Sub-pixels kept; at an edge, what pushed past it is dropped.
        self.rest = (x - (to.0 - self.at.0), y - (to.1 - self.at.1));
        self.rest = (if to.0 <= 0.0 || to.0 >= WIDTH - 1.0 { 0.0 } else { self.rest.0 }, if to.1 <= 0.0 || to.1 >= HEIGHT - 1.0 { 0.0 } else { self.rest.1 });
        self.at = to;
        self.pressed = m.buttons & !self.buttons;
        self.released = self.buttons & !m.buttons;
        self.buttons = m.buttons;
        self.wheel = m.wheel;
        if self.moved || self.pressed != 0 || self.wheel != 0 || plugged_now {
            self.used = true;
        }
        m
    }
    /// The controller or the keyboard was used: the pointer hides till the mouse moves.
    pub fn hide(&mut self) {
        self.used = false;
    }
    /// Put where a game's own pointer is, or kept within the game.
    pub fn place(&mut self, at: (f32, f32)) {
        self.at = at;
    }
}

/// The pointer's movement in pixels for the mouse's counts over `dt` seconds.
pub fn motion(dx: i32, dy: i32, dt: f32, settings: &Settings, game: Option<&str>) -> (f32, f32) {
    if dx == 0 && dy == 0 {
        return (0.0, 0.0);
    }
    let sensitivity = SENSITIVITY[(settings.usb_sensitivity(game).clamp(1, 10) - 1) as usize];
    let (dx, dy) = (dx as f32, dy as f32);
    let gain = if settings.usb_raw(game) {
        1.0
    } else {
        let k = ACCELERATION[(settings.usb_acceleration(game) as usize).min(ACCELERATION.len() - 1)];
        let speed = dx.hypot(dy) / (dt * 1000.0);
        let t = ((speed - SLOW) / (FAST - SLOW)).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        let (slow, fast) = (1.0 - 0.3 * k.min(1.0), 1.0 + k);
        slow + (fast - slow) * t
    };
    (dx * sensitivity * gain, dy * sensitivity * gain)
}
