//! Options: of every game from the launcher, of one from its page, and over a game that's running.

use crate::gfx::Pass;
use crate::host::{Keystroke, button::*};
use crate::keys::{Bind, ENTER, ESCAPE, INPUTS, Key, PLAYERS, STICK_BINDS};
use crate::cursor::Cursor;
use crate::host::mouse_button;
use crate::settings::{ACCELERATIONS, MOUSE_SPEEDS, QUALITIES, Settings, USB_SENSITIVITIES, USB_SENSITIVITY, quality_name};
use crate::text::{Align, style};
use crate::ui::{self, Canvas, DIM, EDGE, FIELD, FOCUS, Hit, PANEL, SOFT, TITLE, WHITE};

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Resume,
    Play,
    Favorite,
    Quality,
    Recompiler,
    Controls,
    Graphics,
    Nsfw,
    Fps,
    Swap,
    Mouse,
    UsbSensitivity,
    UsbAcceleration,
    UsbRaw,
    Type,
    Restart,
    Remove,
    DeleteSaves,
    Exit,
    Back,
}
enum Page {
    Options,
    /// A player's controls, from 0, and the place on the page.
    Controls(usize, usize),
    /// Choosing what an input does: whose, which input, and the place on the keyboard.
    Pick(usize, usize, usize, usize),
    /// A text for the game, which gets it when it's done.
    Type { row: usize, column: usize, text: Vec<char>, caret: usize },
}
#[derive(PartialEq)]
pub enum Outcome {
    Stay,
    Close,
    Play,
    Restart,
    Remove,
    DeleteSaves,
    Exit,
    Nsfw,
    Favorite,
    Type(Vec<char>),
}
pub struct Menu {
    /// The game whose options these are, by id and title; None is every game.
    game: Option<(String, String)>,
    items: Vec<Item>,
    at: usize,
    page: Page,
    /// Whether it's only the keyboard, opened from the game.
    only_keyboard: bool,
    /// The options and place to go back to, from the graphics or the mouse's options, and which those are.
    outer: Option<(Vec<Item>, usize)>,
    inner: &'static str,
}
/// The controls are in two columns of this many, the last place being the button that resets them.
/// The controls page: the inputs, then the cursor speed and going back to the default controls, in two columns.
const MOUSE: usize = INPUTS.len();
const RESET: usize = MOUSE + 1;
const ROWS: usize = (RESET + 1).div_ceil(2);

const KEYBOARD: Page = Page::Type { row: 1, column: 0, text: Vec::new(), caret: 0 };

impl Menu {
    fn new(game: Option<(&str, &str)>, items: Vec<Item>) -> Self {
        Self { game: game.map(|g| (g.0.to_string(), g.1.to_string())), items, at: 0, page: Page::Options, only_keyboard: false, outer: None, inner: "" }
    }
    pub fn every_game() -> Self {
        Self::new(None, vec![Item::Controls, Item::Graphics, Item::Mouse, Item::Nsfw, Item::Exit, Item::Back])
    }
    pub fn of_game(id: &str, title: &str, installed: bool, saved: bool) -> Self {
        let mut items = vec![Item::Play, Item::Favorite, Item::Controls, Item::Graphics, Item::Mouse];
        if saved {
            items.push(Item::DeleteSaves);
        }
        if installed {
            items.push(Item::Remove);
        }
        items.push(Item::Back);
        Self::new(Some((id, title)), items)
    }
    pub fn running(id: &str, title: &str) -> Self {
        Self::new(Some((id, title)), vec![Item::Resume, Item::Controls, Item::Graphics, Item::Mouse, Item::Type, Item::Restart, Item::Exit])
    }
    pub fn keyboard(id: &str, title: &str) -> Self {
        Self { page: KEYBOARD, only_keyboard: true, ..Self::running(id, title) }
    }
    /// Whether these are the options over a running game.
    fn only_running(&self) -> bool {
        self.outer.as_ref().is_some_and(|(items, _)| items.contains(&Item::Resume))
    }
    /// The game whose options these are, if it's one.
    pub fn game_id(&self) -> Option<&str> {
        self.id()
    }
    fn id(&self) -> Option<&str> {
        self.game.as_ref().map(|g| g.0.as_str())
    }

    pub fn input(&mut self, pressed: u32, settings: &mut Settings) -> Outcome {
        let id = self.game.as_ref().map(|g| g.0.clone());
        let id = id.as_deref();
        match &mut self.page {
            Page::Options => {
                let count = self.items.len();
                if pressed & UP != 0 {
                    self.at = (self.at + count - 1) % count;
                }
                if pressed & DOWN != 0 {
                    self.at = (self.at + 1) % count;
                }
                let item = self.items[self.at];
                if pressed & (B | BACK) != 0 || (item == Item::Back && pressed & A != 0) {
                    // From the graphics options, back to the others.
                    if let Some((items, at)) = self.outer.take() {
                        (self.items, self.at) = (items, at);
                        return Outcome::Stay;
                    }
                    return Outcome::Close;
                }
                if item == Item::Quality && pressed & (LEFT | RIGHT | A) != 0 {
                    let now = settings.quality(id);
                    let n = QUALITIES.iter().position(|q| q.0 == now).unwrap_or(0);
                    let step = if pressed & LEFT != 0 { QUALITIES.len() - 1 } else { 1 };
                    settings.set_quality(id, QUALITIES[(n + step) % QUALITIES.len()].0);
                } else if item == Item::Recompiler && pressed & (LEFT | RIGHT | A) != 0 {
                    settings.set_recompiler(id, !settings.recompiler(id));
                } else if item == Item::UsbSensitivity && pressed & (LEFT | RIGHT | Y) != 0 {
                    let now = settings.usb_sensitivity(id);
                    let usual = if id.is_some() { settings.usb_sensitivity(None) } else { USB_SENSITIVITY };
                    let v = if pressed & Y != 0 {
                        usual
                    } else if pressed & LEFT != 0 {
                        now.saturating_sub(1).max(1)
                    } else {
                        (now + 1).min(USB_SENSITIVITIES)
                    };
                    settings.set_usb_sensitivity(id, v);
                } else if item == Item::UsbAcceleration && pressed & (LEFT | RIGHT | A) != 0 {
                    let count = ACCELERATIONS.len() as u8;
                    let step = if pressed & LEFT != 0 { count - 1 } else { 1 };
                    settings.set_usb_acceleration(id, (settings.usb_acceleration(id) + step) % count);
                } else if item == Item::UsbRaw && pressed & (LEFT | RIGHT | A) != 0 {
                    settings.set_usb_raw(id, !settings.usb_raw(id));
                } else if pressed & A != 0 {
                    match item {
                        Item::Resume | Item::Back => return Outcome::Close,
                        Item::Play => return Outcome::Play,
                        Item::Favorite => return Outcome::Favorite,
                        Item::Controls => self.page = Page::Controls(0, 0),
                        Item::Graphics => {
                            let mut items = vec![Item::Quality, Item::Fps, Item::Recompiler, Item::Back];
                            if crate::host::swap_there() {
                                items.insert(3, Item::Swap);
                            }
                            self.outer = Some((std::mem::replace(&mut self.items, items), self.at));
                            self.at = 0;
                            self.inner = "Graphics";
                        }
                        Item::Mouse => {
                            let items = vec![Item::UsbSensitivity, Item::UsbAcceleration, Item::UsbRaw, Item::Back];
                            self.outer = Some((std::mem::replace(&mut self.items, items), self.at));
                            self.at = 0;
                            self.inner = "Mouse settings";
                        }
                        Item::Nsfw => return Outcome::Nsfw,
                        Item::Fps => {
                            settings.show_fps = !settings.show_fps;
                            settings.save();
                        }
                        Item::Swap => {
                            settings.swap = !settings.swap;
                            settings.save();
                            crate::host::set_swap(settings.swap);
                        }
                        Item::Type => self.page = KEYBOARD,
                        Item::Restart => return Outcome::Restart,
                        Item::Remove => return Outcome::Remove,
                        Item::DeleteSaves => return Outcome::DeleteSaves,
                        Item::Exit => return Outcome::Exit,
                        Item::Quality | Item::Recompiler | Item::UsbSensitivity | Item::UsbAcceleration | Item::UsbRaw => {}
                    }
                }
            }
            Page::Controls(player, at) => {
                if pressed & LB != 0 {
                    *player = (*player + PLAYERS - 1) % PLAYERS;
                }
                if pressed & RB != 0 {
                    *player = (*player + 1) % PLAYERS;
                }
                let (column, row) = (*at / ROWS, *at % ROWS);
                if pressed & UP != 0 {
                    *at = column * ROWS + (row + ROWS - 1) % ROWS;
                }
                if pressed & DOWN != 0 {
                    *at = column * ROWS + (row + 1) % ROWS;
                }
                let input = *at;
                if input == MOUSE && pressed & (LEFT | RIGHT) != 0 {
                    // Left and right change the speed there.
                    let speed = settings.mouse_speed(id, *player);
                    let speed = if pressed & LEFT != 0 { speed.saturating_sub(1).max(1) } else { (speed + 1).min(MOUSE_SPEEDS) };
                    settings.set_mouse_speed(id, *player, speed);
                } else if pressed & (LEFT | RIGHT) != 0 {
                    *at = (1 - column) * ROWS + row;
                }
                // The last place is empty: down goes round, and the others to the one above.
                if *at > RESET {
                    *at = if pressed & DOWN != 0 { ROWS } else { RESET };
                }
                let player = *player;
                let input = *at;
                if pressed & (B | BACK) != 0 {
                    self.page = Page::Options;
                } else if input == MOUSE {
                    if pressed & Y != 0 {
                        let usual = if id.is_some() { settings.mouse_speed(None, player) } else { crate::settings::MOUSE_SPEED };
                        settings.set_mouse_speed(id, player, usual);
                    }
                } else if pressed & Y != 0 && input < INPUTS.len() {
                    settings.set_bind(id, player, input, Bind::Nothing);
                } else if pressed & A != 0 {
                    match INPUTS.get(input) {
                        None => settings.reset_binds(id, player),
                        Some(i) if i.button == 0 => {
                            let now = settings.binds(id, player)[input];
                            let n = STICK_BINDS.iter().position(|b| *b == now).unwrap_or(0);
                            settings.set_bind(id, player, input, STICK_BINDS[(n + 1) % STICK_BINDS.len()]);
                        }
                        Some(_) => {
                            let now = settings.binds(id, player)[input];
                            let place = keyboard().iter().enumerate().find_map(|(r, keys)| Some((r, keys.iter().position(|k| k.bind == now)?)));
                            let (row, column) = place.unwrap_or((2, 1));
                            self.page = Page::Pick(player, input, row, column);
                        }
                    }
                }
            }
            Page::Pick(player, input, row, column) => {
                let player = *player;
                let keys = keyboard();
                let count = keys[*row].len();
                if pressed & LEFT != 0 {
                    *column = (*column + count - 1) % count;
                }
                if pressed & RIGHT != 0 {
                    *column = (*column + 1) % count;
                }
                if pressed & (UP | DOWN) != 0 {
                    let middle = |k: &Cap| k.x + k.w / 2.0;
                    let from = middle(&keys[*row][*column]);
                    *row = (*row + if pressed & UP != 0 { keys.len() - 1 } else { 1 }) % keys.len();
                    let far = |k: &Cap| (middle(k) - from).abs();
                    *column = (0..keys[*row].len()).min_by(|a, b| far(&keys[*row][*a]).total_cmp(&far(&keys[*row][*b]))).unwrap_or(0);
                }
                let input = *input;
                if pressed & A != 0 {
                    settings.set_bind(id, player, input, keys[*row][*column].bind);
                }
                if pressed & (A | B | BACK) != 0 {
                    self.page = Page::Controls(player, input);
                }
            }
            Page::Type { row, column, text, caret } => {
                if pressed & LB != 0 {
                    *caret = caret.saturating_sub(1);
                }
                if pressed & RB != 0 {
                    *caret = (*caret + 1).min(text.len());
                }
                match ui::keyboard_input(pressed, row, column) {
                    Some(ENTER) => return Outcome::Type(std::mem::take(text)),
                    Some(ESCAPE) if self.only_keyboard => return Outcome::Close,
                    Some(ESCAPE) => self.page = Page::Options,
                    Some(key) => ui::edit(text, caret, key, 100),
                    None => {}
                }
            }
        }
        Outcome::Stay
    }

    /// A USB mouse: its wheel moves along the options, a click chooses what's under it and a right click goes back or
    /// changes the other way. The controller's buttons that stand for it.
    pub fn mouse(&mut self, cursor: &Cursor) -> u32 {
        let mut press = 0;
        if cursor.wheel != 0 && ui::scroll_at(cursor.at) == Some(Hit::List) {
            press |= if cursor.wheel > 0 { UP } else { DOWN };
        }
        let under = ui::hit_at(cursor.at);
        if cursor.pressed & mouse_button::LEFT != 0 {
            press |= match (under, &mut self.page) {
                (Some(Hit::Press(buttons)), _) => buttons,
                (Some(Hit::Item(n)), Page::Options) if n < self.items.len() => {
                    self.at = n;
                    A
                }
                (Some(Hit::Control(n)), Page::Controls(_, at)) => {
                    *at = n;
                    if n == MOUSE { RIGHT } else { A }
                }
                (Some(Hit::Pick(r, n)), Page::Pick(_, _, row, column)) => {
                    (*row, *column) = (r, n);
                    A
                }
                (Some(Hit::Key(r, n)), Page::Type { row, column, .. }) => {
                    (*row, *column) = (r, n);
                    A
                }
                _ => 0,
            };
        }
        if cursor.pressed & mouse_button::RIGHT != 0 {
            press |= match (under, &mut self.page) {
                (Some(Hit::Item(n)), Page::Options)
                    if matches!(self.items.get(n), Some(Item::Quality | Item::Recompiler | Item::UsbSensitivity | Item::UsbAcceleration | Item::UsbRaw)) =>
                {
                    self.at = n;
                    LEFT
                }
                (Some(Hit::Control(n)), Page::Controls(_, at)) if n == MOUSE => {
                    *at = n;
                    LEFT
                }
                (Some(Hit::Control(n)), Page::Controls(_, at)) if n < INPUTS.len() => {
                    *at = n;
                    Y
                }
                _ => B,
            };
        }
        press
    }

    /// Whether it's typing into the game, which takes a USB keyboard's keys as they are (`type_keys`).
    pub fn typing(&self) -> bool {
        matches!(self.page, Page::Type { .. })
    }
    /// A USB keyboard's keys, typed into the text for the game.
    pub fn type_keys(&mut self, keys: &[Keystroke]) -> Outcome {
        for k in keys.iter().filter(|k| k.down) {
            if let Page::Type { text, caret, .. } = &mut self.page {
                match ui::type_key(text, caret, k, 100) {
                    Some(true) => return Outcome::Type(std::mem::take(text)),
                    Some(false) if self.only_keyboard => return Outcome::Close,
                    Some(false) => self.page = Page::Options,
                    None => {}
                }
            }
        }
        Outcome::Stay
    }

    pub fn draw(&self, c: &mut Canvas, p: &mut Pass, settings: &Settings) {
        let title = match (&self.game, &self.outer) {
            (Some(g), None) => g.1.clone(),
            (Some(g), Some(_)) => format!("{}:  {}", self.inner, g.1),
            (None, None) => "Options".into(),
            (None, Some(_)) => self.inner.into(),
        };
        let title = title.as_str();
        let center = |size| style(size).align(Align::Center);
        match &self.page {
            Page::Options => {
                ui::shade(c, p);
                let h = 178.0 + self.items.len() as f32 * 48.0;
                let y = (720.0 - h) / 2.0;
                c.fill(p, 360.0, y, 560.0, h, PANEL);
                c.frame(p, 360.0, y, 560.0, h, 1.0, TITLE);
                ui::hit(360.0, y, 560.0, h, Hit::Panel);
                ui::hit(360.0, y, 560.0, h, Hit::List);
                c.write(p, title, center(24).bold(), 380.0, y + 18.0, 520.0, WHITE);
                let whose = match (self.game.is_some(), self.outer.is_some()) {
                    (true, true) if self.inner == "Mouse settings" => "For a USB mouse, in this game",
                    (false, true) if self.inner == "Mouse settings" => "For a USB mouse, in every game and the menus",
                    (true, false) => "Controls, graphics and mouse here are for this game",
                    (true, true) => "Quality and AS3 engine here are for this game",
                    (false, _) => "Changes here are for every game",
                };
                c.write(p, whose, center(15), 380.0, y + 52.0, 520.0, DIM);
                for (n, item) in self.items.iter().enumerate() {
                    let y = y + 84.0 + n as f32 * 48.0;
                    let on = n == self.at;
                    c.fill(p, 400.0, y, 480.0, 40.0, if on { FOCUS } else { FIELD });
                    ui::hit(400.0, y, 480.0, 40.0, Hit::Item(n));
                    if *item == Item::UsbSensitivity {
                        // A bar of steps, as the controls' cursor speed has.
                        let speed = settings.usb_sensitivity(self.id());
                        let changed = speed != if self.game.is_some() { settings.usb_sensitivity(None) } else { USB_SENSITIVITY };
                        c.write(p, "Sensitivity", style(20), 414.0, y + 7.0, 170.0, if on { EDGE } else { WHITE });
                        for step in 0..USB_SENSITIVITIES {
                            let shade = match (on, step < speed) {
                                (true, true) => EDGE,
                                (true, false) => SOFT,
                                (false, true) => if changed { FOCUS } else { SOFT },
                                (false, false) => PANEL,
                            };
                            c.fill(p, 600.0 + f32::from(step) * 20.0, y + 12.0, 16.0, 15.0, shade);
                        }
                        let number = if on { EDGE } else if changed { FOCUS } else { SOFT };
                        c.write(p, &speed.to_string(), style(20).bold().align(Align::Right), 816.0, y + 7.0, 50.0, number);
                        continue;
                    }
                    let label = match item {
                        Item::Resume => "Resume".into(),
                        Item::Play => "Play".into(),
                        Item::Favorite if self.id().is_some_and(|id| settings.favorite(id)) => "Remove from favorites".into(),
                        Item::Favorite => "Add to favorites".into(),
                        Item::Quality => format!("Flash Player quality:  {}", quality_name(settings.quality(self.id()))),
                        Item::Recompiler => format!("AS3 engine:  {}", if settings.recompiler(self.id()) { "Recompiler" } else { "Interpreter" }),
                        Item::Controls => "Controls".into(),
                        Item::Graphics => "Graphics".into(),
                        Item::Nsfw => format!("Show NSFW games:  {}", if settings.nsfw { "Yes" } else { "No" }),
                        Item::Fps => format!("Show FPS:  {}", if settings.show_fps { "Yes" } else { "No" }),
                        Item::Swap => format!("Use swap when memory is full:  {}", if settings.swap { "Yes" } else { "No" }),
                        Item::Mouse => "Mouse settings".into(),
                        Item::UsbSensitivity => format!("Sensitivity:  {}", settings.usb_sensitivity(self.id())),
                        Item::UsbAcceleration => format!("Acceleration:  {}", ACCELERATIONS[(settings.usb_acceleration(self.id()) as usize).min(ACCELERATIONS.len() - 1)]),
                        Item::UsbRaw => format!("Raw input:  {}", if settings.usb_raw(self.id()) { "Yes" } else { "No" }),
                        Item::Type => "Type with a keyboard".into(),
                        Item::Restart => "Restart game".into(),
                        Item::Remove => "Remove from the console".into(),
                        Item::DeleteSaves => "Delete save".into(),
                        Item::Exit if self.game.is_none() => "Exit to the dashboard".into(),
                        Item::Exit => "Exit game".into(),
                        Item::Back => "Back".to_string(),
                    };
                    c.write(p, &label, center(20), 400.0, y + 7.0, 480.0, if on { EDGE } else { WHITE });
                }
                let note = match self.items[self.at] {
                    Item::Recompiler if self.only_running() => Some("Only for ActionScript 3 games, from the next start"),
                    Item::Recompiler => Some("Only for ActionScript 3 games"),
                    Item::Type => Some("Press LB + RB to open while in game"),
                    Item::UsbRaw if settings.usb_raw(self.id()) => Some("The mouse's own movement, no acceleration"),
                    Item::Mouse | Item::UsbSensitivity | Item::UsbAcceleration | Item::UsbRaw => Some(mouse_note()),
                    _ => None,
                };
                if let Some(note) = note {
                    c.write(p, note, center(15), 380.0, y + h - 62.0, 520.0, FOCUS);
                }
                let hints = if self.items[self.at] == Item::UsbSensitivity {
                    "Left / Right  Change      Y  Default      B  Close"
                } else if matches!(self.items[self.at], Item::Quality | Item::Recompiler | Item::UsbAcceleration | Item::UsbRaw) {
                    "Left / Right  Change      B  Close"
                } else {
                    "A  Choose      B  Close"
                };
                c.hints(p, hints, center(15), 380.0, y + h - 40.0, 520.0, DIM);
            }
            Page::Controls(player, at) => {
                ui::shade(c, p);
                c.fill(p, 180.0, 70.0, 920.0, 580.0, PANEL);
                c.frame(p, 180.0, 70.0, 920.0, 580.0, 1.0, TITLE);
                ui::hit(180.0, 70.0, 920.0, 580.0, Hit::Panel);
                c.write(p, &format!("Controls:  {}", self.game.as_ref().map_or("every game", |g| &g.1)), center(24).bold(), 200.0, 86.0, 880.0, WHITE);
                // Whose they are, LB and RB either side.
                for (x, label) in [(920.0, "LB"), (1042.0, "RB")] {
                    c.fill(p, x, 89.0, 30.0, 22.0, FIELD);
                    ui::hit(x - 4.0, 85.0, 38.0, 30.0, Hit::Press(if label == "LB" { LB } else { RB }));
                    c.write(p, label, center(13).bold(), x, 92.0, 30.0, SOFT);
                }
                c.write(p, &format!("Player {}", *player + 1), center(22).bold(), 950.0, 85.0, 92.0, WHITE);
                let (binds, usual) = (settings.binds(self.id(), *player), settings.binds(None, *player));
                for n in 0..=RESET {
                    let (x, y) = (204.0 + (n / ROWS) as f32 * 440.0, 132.0 + (n % ROWS) as f32 * 45.0);
                    let on = n == *at;
                    c.fill(p, x, y, 432.0, 39.0, if on { FOCUS } else { FIELD });
                    ui::hit(x, y, 432.0, 39.0, Hit::Control(n));
                    let color = if on { EDGE } else { WHITE };
                    if n == MOUSE {
                        let speed = settings.mouse_speed(self.id(), *player);
                        let usual = if self.game.is_some() { settings.mouse_speed(None, *player) } else { crate::settings::MOUSE_SPEED };
                        c.write(p, "Cursor speed", style(19), x + 14.0, y + 7.0, 150.0, color);
                        // A bar of steps, the speed's filled in.
                        for step in 0..MOUSE_SPEEDS {
                            let filled = step < speed;
                            let shade = match (on, filled) {
                                (true, true) => EDGE,
                                (true, false) => SOFT,
                                (false, true) => if speed != usual { FOCUS } else { SOFT },
                                (false, false) => PANEL,
                            };
                            c.fill(p, x + 176.0 + f32::from(step) * 20.0, y + 12.0, 16.0, 15.0, shade);
                        }
                        let number = if on { EDGE } else if speed != usual { FOCUS } else { SOFT };
                        c.write(p, &speed.to_string(), style(19).bold().align(Align::Right), x + 380.0, y + 7.0, 38.0, number);
                        continue;
                    }
                    let Some(input) = INPUTS.get(n) else {
                        c.write(p, "Return to default controls", center(19), x, y + 7.0, 432.0, color);
                        continue;
                    };
                    c.write(p, input.name, style(19), x + 14.0, y + 7.0, 190.0, color);
                    let changed = binds[n] != if self.game.is_some() { usual[n] } else { input.default };
                    let color = if on { EDGE } else if changed { FOCUS } else { SOFT };
                    c.write(p, &binds[n].name(), style(19).bold().align(Align::Right), x + 204.0, y + 7.0, 214.0, color);
                }
                let back = if self.game.is_some() { "Returning to default uses the controls of every game" } else { "Games with controls of their own keep them" };
                c.write(p, &format!("{back}.   Select always opens the menu."), center(15), 200.0, 590.0, 880.0, SOFT);
                let hints = if *at == MOUSE { "Left / Right  Change      Y  Default      B  Back" } else { "A  Change      Y  Clear      B  Back" };
                c.hints(p, hints, center(15), 200.0, 616.0, 880.0, DIM);
            }
            Page::Pick(player, input, row, column) => {
                ui::shade(c, p);
                c.fill(p, 60.0, 110.0, 1160.0, 500.0, PANEL);
                c.frame(p, 60.0, 110.0, 1160.0, 500.0, 1.0, TITLE);
                ui::hit(60.0, 110.0, 1160.0, 500.0, Hit::Panel);
                c.write(p, &format!("What does Player {}'s {} do?", player + 1, INPUTS[*input].name), center(24).bold(), 80.0, 126.0, 1120.0, WHITE);
                for (r, keys) in keyboard().iter().enumerate() {
                    for (n, k) in keys.iter().enumerate() {
                        let on = (r, n) == (*row, *column);
                        let (x, y) = (80.0 + k.x * 1120.0, 178.0 + r as f32 * 54.0);
                        c.fill(p, x, y, k.w * 1120.0 - 6.0, 48.0, if on { FOCUS } else { FIELD });
                        ui::hit(x, y, k.w * 1120.0 - 6.0, 48.0, Hit::Pick(r, n));
                        c.write(p, &k.bind.name(), center(18), x, y + 12.0, k.w * 1120.0 - 6.0, if on { EDGE } else { WHITE });
                    }
                }
                c.hints(p, "A  Choose      B  Cancel", center(15), 80.0, 572.0, 1120.0, DIM);
            }
            Page::Type { row, column, text, caret } => ui::draw_keyboard(c, p, "Type into the game", text, *caret, *row, *column),
        }
    }
}

/// A key of the keyboard that remaps are chosen from; x and w are parts of its row.
struct Cap {
    bind: Bind,
    x: f32,
    w: f32,
}
fn keyboard() -> Vec<Vec<Cap>> {
    const ROWS: [&[(&str, f32)]; 7] = [
        &[("Esc", 1.0), ("F1", 1.0), ("F2", 1.0), ("F3", 1.0), ("F4", 1.0), ("F5", 1.0), ("F6", 1.0), ("F7", 1.0), ("F8", 1.0), ("F9", 1.0), ("F10", 1.0), ("F11", 1.0), ("F12", 1.0)],
        &[("`1234567890-=", 1.0), ("Backspace", 2.0)],
        &[("Tab", 1.5), ("qwertyuiop[]", 1.0), ("\\", 1.5)],
        &[("Caps", 1.8), ("asdfghjkl;'", 1.0), ("Enter", 2.2)],
        &[("Shift", 2.5), ("zxcvbnm,./", 1.0), ("Delete", 2.5)],
        &[("Ctrl", 1.3), ("Alt", 1.3), ("Space", 4.4), ("Left", 1.0), ("Down", 1.0), ("Up", 1.0), ("Right", 1.0), ("Home", 1.0), ("End", 1.0), ("PgUp", 1.0), ("PgDn", 1.0)],
        &[("Left click", 5.0), ("Right click", 5.0), ("Nothing", 5.0)],
    ];
    let row = |caps: &[(&str, f32)]| {
        let mut out: Vec<Cap> = Vec::new();
        let mut x = 0.0;
        for (names, w) in caps {
            // A whole name is one key, and anything else is a key a letter.
            let binds = Bind::parse(names).map_or_else(|| names.chars().map(|c| Bind::Key(Key::Char(c))).collect(), |b| vec![b]);
            for bind in binds {
                out.push(Cap { bind, x, w: *w });
                x += w;
            }
        }
        for k in &mut out {
            (k.x, k.w) = (k.x / x, k.w / x);
        }
        out
    };
    ROWS.iter().map(|r| row(r)).collect()
}

/// Whether there's a USB mouse, for the mouse's options.
fn mouse_note() -> &'static str {
    if !crate::host::mouse_there() {
        "A USB mouse works only on system version 2.0.17559"
    } else if crate::host::mouse_plugged() {
        "A USB mouse is plugged in"
    } else {
        "Plug in a USB mouse; one already in needs plugging in again"
    }
}
