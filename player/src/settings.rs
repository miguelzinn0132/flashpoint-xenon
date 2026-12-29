//! settings.txt: a name and value a line. "all." is every game's and "game.<id>." one game's, which comes first. A control
//! is the first player's, as "A", or another's, as "p2.A".

use crate::catalog::{Sort, valid_id};
use crate::keys::{Bind, Binds, INPUTS, PLAYERS};
use ruffle_render::quality::StageQuality;
use std::collections::BTreeMap;

/// The mouse speeds there are, and the one there is at first, at which the pointer moves as fast as ever.
pub const MOUSE_SPEEDS: u8 = 10;
pub const MOUSE_SPEED: u8 = 5;
/// A USB mouse's: sensitivities from 1 to this, 5 at first; acceleration's names, Medium at first.
pub const USB_SENSITIVITIES: u8 = 10;
/// A USB mouse's sensitivity at first, and after Y on it in the mouse settings.
pub const USB_SENSITIVITY: u8 = 5;
pub const ACCELERATIONS: [&str; 4] = ["Off", "Low", "Medium", "High"];

const PATH: &str = "/settings.txt";
pub const QUALITIES: [(StageQuality, &str); 3] = [(StageQuality::Low, "Low"), (StageQuality::Medium, "Medium"), (StageQuality::High, "High")];

/// What the player has changed; None is as it comes.
#[derive(Clone, Default)]
struct Own {
    quality: Option<StageQuality>,
    recompiler: Option<bool>,
    binds: [[Option<Bind>; INPUTS.len()]; PLAYERS],
    /// How fast each player's sticks move the pointer, from 1 to `MOUSE_SPEEDS`.
    mouse: [Option<u8>; PLAYERS],
    /// A USB mouse's, a game's only (every game's are `Settings`'s own): sensitivity, acceleration and raw input.
    usb_sensitivity: Option<u8>,
    usb_acceleration: Option<u8>,
    usb_raw: Option<bool>,
    /// When it was last played, in seconds since 1970, and for how long in all, in seconds: a game's only.
    played: Option<u64>,
    playtime: Option<u64>,
}
impl Own {
    fn read(&mut self, name: &str, value: &str) {
        if name == "quality" {
            self.quality = QUALITIES.iter().find(|q| q.1 == value).map(|q| q.0);
            return;
        }
        if name == "recompiler" {
            self.recompiler = Some(value == "1");
            return;
        }
        if name == "played" {
            self.played = value.parse().ok();
            return;
        }
        if name == "usb_mouse_sensitivity" {
            self.usb_sensitivity = value.parse().ok().filter(|v| (1..=USB_SENSITIVITIES).contains(v));
            return;
        }
        if name == "usb_mouse_acceleration" {
            self.usb_acceleration = value.parse().ok().filter(|&v: &u8| (v as usize) < ACCELERATIONS.len());
            return;
        }
        if name == "usb_mouse_raw" {
            self.usb_raw = Some(value == "1");
            return;
        }
        if name == "playtime" {
            self.playtime = value.parse().ok();
            return;
        }
        let (player, name) = match name.strip_prefix('p').and_then(|n| n.split_once('.')) {
            Some((p, rest)) => match p.parse::<usize>() {
                Ok(p @ 2..=PLAYERS) => (p - 1, rest),
                _ => return,
            },
            None => (0, name),
        };
        if name == "mouse_speed" {
            self.mouse[player] = value.parse().ok().filter(|s| (1..=MOUSE_SPEEDS).contains(s));
            return;
        }
        if let Some(n) = INPUTS.iter().position(|i| i.name == name) {
            // A stick and a button each take only their own kind.
            self.binds[player][n] = Bind::parse(value).filter(|b| *b == Bind::Nothing || matches!(b, Bind::Stick(_)) == (INPUTS[n].button == 0));
        }
    }
    fn write(&self, whose: &str, text: &mut String) {
        if let Some(q) = self.quality {
            *text += &format!("{whose}.quality={}\n", quality_name(q));
        }
        if let Some(on) = self.recompiler {
            *text += &format!("{whose}.recompiler={}\n", on as u32);
        }
        if let Some(at) = self.played {
            *text += &format!("{whose}.played={at}\n");
        }
        if let Some(v) = self.usb_sensitivity {
            *text += &format!("{whose}.usb_mouse_sensitivity={v}\n");
        }
        if let Some(v) = self.usb_acceleration {
            *text += &format!("{whose}.usb_mouse_acceleration={v}\n");
        }
        if let Some(on) = self.usb_raw {
            *text += &format!("{whose}.usb_mouse_raw={}\n", on as u32);
        }
        if let Some(time) = self.playtime {
            *text += &format!("{whose}.playtime={time}\n");
        }
        for (n, binds) in self.binds.iter().enumerate() {
            let player = if n == 0 { String::new() } else { format!("p{}.", n + 1) };
            for (input, bind) in INPUTS.iter().zip(binds) {
                if let Some(b) = bind {
                    *text += &format!("{whose}.{player}{}={}\n", input.name, b.name());
                }
            }
            if let Some(speed) = self.mouse[n] {
                *text += &format!("{whose}.{player}mouse_speed={speed}\n");
            }
        }
    }
    fn empty(&self) -> bool {
        self.quality.is_none() && self.recompiler.is_none() && self.played.is_none()
            && self.usb_sensitivity.is_none() && self.usb_acceleration.is_none() && self.usb_raw.is_none() && self.playtime.is_none() && self.binds.iter().flatten().all(Option::is_none) && self.mouse.iter().all(Option::is_none)
    }
}
pub fn quality_name(q: StageQuality) -> &'static str {
    QUALITIES.iter().find(|n| n.0 == q).map_or("High", |n| n.1)
}

pub struct Settings {
    pub sort: Sort,
    pub descending: bool,
    /// Off until the player turns it on.
    pub nsfw: bool,
    pub show_fps: bool,
    /// The game's memory may go to a swap file on the drive when the console runs short: on until the player turns it
    /// off. Saved as `swap_file`, so the `use_swap=0` that 0.4.0 saved for all, when it was off at first, is passed over.
    pub swap: bool,
    /// A USB mouse in every game and the menus: how fast it moves the pointer, from 1 to `USB_SENSITIVITIES`; how much
    /// faster it goes moved fast, an index of `ACCELERATIONS`; and raw, the mouse's own movement with no acceleration.
    /// A game's own, set from its menus, are in `games` (`usb_sensitivity` and the others).
    usb_sensitivity: u8,
    usb_acceleration: u8,
    usb_raw: bool,
    /// The games the player marked, in the order they were.
    pub favorites: Vec<String>,
    all: Own,
    games: BTreeMap<String, Own>,
}
impl Settings {
    pub fn load() -> Self {
        let mut s = Self { sort: Sort::DateAdded, descending: false, nsfw: false, show_fps: false, swap: true, usb_sensitivity: USB_SENSITIVITY, usb_acceleration: 2, usb_raw: false, favorites: Vec::new(), all: Own::default(), games: BTreeMap::new() };
        for line in std::fs::read_to_string(PATH).unwrap_or_default().lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            match name {
                "sort" => s.sort = Sort::ALL.into_iter().find(|o| o.label() == value).unwrap_or(s.sort),
                "descending" => s.descending = value == "1",
                "nsfw" => s.nsfw = value == "1",
                "show_fps" => s.show_fps = value == "1",
                "swap_file" => s.swap = value != "0",
                "usb_mouse_sensitivity" => s.usb_sensitivity = value.parse().ok().filter(|v| (1..=USB_SENSITIVITIES).contains(v)).unwrap_or(USB_SENSITIVITY),
                "usb_mouse_acceleration" => s.usb_acceleration = value.parse().ok().filter(|&v: &u8| (v as usize) < ACCELERATIONS.len()).unwrap_or(2),
                "usb_mouse_raw" => s.usb_raw = value == "1",
                "favorite" if valid_id(value) && !s.favorites.iter().any(|f| f == value) => s.favorites.push(value.to_string()),
                _ => {
                    if let Some(name) = name.strip_prefix("all.") {
                        s.all.read(name, value);
                    } else if let Some((id, name)) = name.strip_prefix("game.").and_then(|n| n.split_once('.'))
                        && valid_id(id)
                    {
                        s.games.entry(id.to_string()).or_default().read(name, value);
                    }
                }
            }
        }
        s
    }
    pub fn save(&self) {
        let mut text = format!(
            "sort={}\ndescending={}\nnsfw={}\nshow_fps={}\nswap_file={}\nusb_mouse_sensitivity={}\nusb_mouse_acceleration={}\nusb_mouse_raw={}\n",
            self.sort.label(),
            self.descending as u32,
            self.nsfw as u32,
            self.show_fps as u32,
            self.swap as u32,
            self.usb_sensitivity,
            self.usb_acceleration,
            self.usb_raw as u32
        );
        for id in &self.favorites {
            text += &format!("favorite={id}\n");
        }
        self.all.write("all", &mut text);
        for (id, own) in &self.games {
            own.write(&format!("game.{id}"), &mut text);
        }
        if let Err(e) = std::fs::write(PATH, text) {
            eprintln!("settings: {e}");
        }
    }
    pub fn favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|f| f == id)
    }
    /// Marks a game a favorite, or not any more.
    pub fn toggle_favorite(&mut self, id: &str) {
        match self.favorites.iter().position(|f| f == id) {
            Some(n) => {
                self.favorites.remove(n);
            }
            None => self.favorites.push(id.to_string()),
        }
        self.save();
    }
    fn change(&mut self, game: Option<&str>, f: impl FnOnce(&mut Own)) {
        match game {
            None => f(&mut self.all),
            Some(id) => {
                f(self.games.entry(id.to_string()).or_default());
                self.games.retain(|_, own| !own.empty());
            }
        }
        self.save();
    }
    /// A player's controls in a game, or with None those every game starts from. Every player starts from the same.
    pub fn binds(&self, game: Option<&str>, player: usize) -> Binds {
        let own = game.and_then(|id| self.games.get(id));
        std::array::from_fn(|n| own.and_then(|o| o.binds[player][n]).or(self.all.binds[player][n]).unwrap_or(INPUTS[n].default))
    }
    pub fn set_bind(&mut self, game: Option<&str>, player: usize, input: usize, bind: Bind) {
        let usual = if game.is_some() { self.binds(None, player)[input] } else { INPUTS[input].default };
        self.change(game, |own| own.binds[player][input] = (bind != usual).then_some(bind));
    }
    /// A player's controls of a game go back to every game's, and those to the built-in ones.
    pub fn reset_binds(&mut self, game: Option<&str>, player: usize) {
        self.change(game, |own| {
            own.binds[player] = Default::default();
            own.mouse[player] = None;
        });
    }
    /// How fast a player's sticks move the pointer, from 1 to `MOUSE_SPEEDS`.
    pub fn mouse_speed(&self, game: Option<&str>, player: usize) -> u8 {
        game.and_then(|id| self.games.get(id)?.mouse[player]).or(self.all.mouse[player]).unwrap_or(MOUSE_SPEED)
    }
    pub fn set_mouse_speed(&mut self, game: Option<&str>, player: usize, speed: u8) {
        let usual = if game.is_some() { self.mouse_speed(None, player) } else { MOUSE_SPEED };
        self.change(game, |own| own.mouse[player] = (speed != usual).then_some(speed));
    }
    /// A USB mouse's sensitivity in a game, or with None in every game and the menus.
    pub fn usb_sensitivity(&self, game: Option<&str>) -> u8 {
        game.and_then(|id| self.games.get(id)?.usb_sensitivity).unwrap_or(self.usb_sensitivity)
    }
    pub fn set_usb_sensitivity(&mut self, game: Option<&str>, v: u8) {
        match game {
            None => {
                self.usb_sensitivity = v;
                self.save();
            }
            Some(_) => {
                let usual = self.usb_sensitivity;
                self.change(game, |own| own.usb_sensitivity = (v != usual).then_some(v));
            }
        }
    }
    /// The acceleration, an index of `ACCELERATIONS`.
    pub fn usb_acceleration(&self, game: Option<&str>) -> u8 {
        game.and_then(|id| self.games.get(id)?.usb_acceleration).unwrap_or(self.usb_acceleration)
    }
    pub fn set_usb_acceleration(&mut self, game: Option<&str>, v: u8) {
        match game {
            None => {
                self.usb_acceleration = v;
                self.save();
            }
            Some(_) => {
                let usual = self.usb_acceleration;
                self.change(game, |own| own.usb_acceleration = (v != usual).then_some(v));
            }
        }
    }
    pub fn usb_raw(&self, game: Option<&str>) -> bool {
        game.and_then(|id| self.games.get(id)?.usb_raw).unwrap_or(self.usb_raw)
    }
    pub fn set_usb_raw(&mut self, game: Option<&str>, on: bool) {
        match game {
            None => {
                self.usb_raw = on;
                self.save();
            }
            Some(_) => {
                let usual = self.usb_raw;
                self.change(game, |own| own.usb_raw = (on != usual).then_some(on));
            }
        }
    }
    /// The quality the player chose for this one game, which holds even if the game sets another.
    pub fn own_quality(&self, game: &str) -> Option<StageQuality> {
        self.games.get(game).and_then(|o| o.quality)
    }
    pub fn quality(&self, game: Option<&str>) -> StageQuality {
        game.and_then(|id| self.own_quality(id)).or(self.all.quality).unwrap_or(StageQuality::High)
    }
    /// Whether ActionScript 3 is made machine code of.
    pub fn recompiler(&self, game: Option<&str>) -> bool {
        game.and_then(|id| self.games.get(id)?.recompiler).or(self.all.recompiler).unwrap_or(true)
    }
    pub fn set_recompiler(&mut self, game: Option<&str>, on: bool) {
        self.change(game, |own| own.recompiler = Some(on));
    }
    pub fn set_quality(&mut self, game: Option<&str>, quality: StageQuality) {
        self.change(game, |own| own.quality = Some(quality));
    }
    /// When a game was last played, in seconds since 1970, and how long it has been played in all, in seconds.
    pub fn played(&self, game: &str) -> (Option<u64>, u64) {
        self.games.get(game).map_or((None, 0), |own| (own.played, own.playtime.unwrap_or(0)))
    }
    /// That a game has been played for so many more seconds, until now.
    pub fn add_playtime(&mut self, game: &str, seconds: u64) {
        let now = now_seconds();
        self.change(Some(game), |own| {
            own.played = now.or(own.played);
            own.playtime = Some(own.playtime.unwrap_or(0) + seconds);
        });
    }
}

/// The time, in seconds since 1970, if the console's clock has one.
pub fn now_seconds() -> Option<u64> {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    // A clock that was never set is in 2000 or before.
    (since > 1_000_000_000).then_some(since)
}

/// "2 Days Ago", as long ago as a time in seconds since 1970 was.
pub fn ago(at: u64) -> String {
    let Some(now) = now_seconds() else { return "Some time ago".into() };
    let since = now.saturating_sub(at);
    let (n, unit) = match since {
        0..60 => return "Just now".into(),
        60..3600 => (since / 60, "Minute"),
        3600..86400 => (since / 3600, "Hour"),
        86400..2_592_000 => (since / 86400, "Day"),
        2_592_000..31_536_000 => (since / 2_592_000, "Month"),
        _ => (since / 31_536_000, "Year"),
    };
    format!("{n} {unit}{} Ago", if n == 1 { "" } else { "s" })
}

/// "2 Minutes", "1 Hour 5 Minutes", of a time played in seconds.
pub fn duration(seconds: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, 0) if seconds > 0 => "Under a Minute".into(),
        (0, m) => plural(m, "Minute"),
        (h, 0) => plural(h, "Hour"),
        (h, m) => format!("{} {}", plural(h, "Hour"), plural(m, "Minute")),
    }
}
