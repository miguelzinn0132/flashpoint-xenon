//! The controller as a keyboard and mouse: what each button and stick does, unless the player says otherwise.

use crate::host::button;
use ruffle_core::events::{KeyDescriptor, KeyLocation, LogicalKey, NamedKey, PhysicalKey};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Char(char),
    /// An entry of NAMED.
    Named(&'static str),
}
type Named = (&'static str, PhysicalKey, NamedKey, KeyLocation);
macro_rules! named {
    ($($label:literal $physical:ident $logical:ident $location:ident,)*) => {
        const NAMED: &[Named] = &[$(($label, PhysicalKey::$physical, NamedKey::$logical, KeyLocation::$location),)*];
    };
}
named! {
    "Up" ArrowUp ArrowUp Standard, "Down" ArrowDown ArrowDown Standard, "Left" ArrowLeft ArrowLeft Standard,
    "Right" ArrowRight ArrowRight Standard, "Enter" Enter Enter Standard, "Esc" Escape Escape Standard,
    "Shift" ShiftLeft Shift Left, "Ctrl" ControlLeft Control Left, "Alt" AltLeft Alt Left, "Tab" Tab Tab Standard,
    "Caps" CapsLock CapsLock Standard, "Backspace" Backspace Backspace Standard, "Delete" Delete Delete Standard,
    "Home" Home Home Standard, "End" End End Standard, "PgUp" PageUp PageUp Standard, "PgDn" PageDown PageDown Standard,
    "F1" F1 F1 Standard, "F2" F2 F2 Standard, "F3" F3 F3 Standard, "F4" F4 F4 Standard, "F5" F5 F5 Standard,
    "F6" F6 F6 Standard, "F7" F7 F7 Standard, "F8" F8 F8 Standard, "F9" F9 F9 Standard, "F10" F10 F10 Standard,
    "F11" F11 F11 Standard, "F12" F12 F12 Standard,
}
pub const ENTER: Key = Key::Named("Enter");
pub const ESCAPE: Key = Key::Named("Esc");
pub const BACKSPACE: Key = Key::Named("Backspace");

macro_rules! letters {
    ($c:expr, $($l:literal $k:ident)*) => { match $c { $($l => PhysicalKey::$k,)* _ => PhysicalKey::Unknown } };
}
impl Key {
    pub fn descriptor(self) -> KeyDescriptor {
        match self {
            Self::Char(c) => {
                let physical_key = letters!(c.to_ascii_lowercase(),
                    'a' KeyA 'b' KeyB 'c' KeyC 'd' KeyD 'e' KeyE 'f' KeyF 'g' KeyG 'h' KeyH 'i' KeyI 'j' KeyJ 'k' KeyK 'l' KeyL
                    'm' KeyM 'n' KeyN 'o' KeyO 'p' KeyP 'q' KeyQ 'r' KeyR 's' KeyS 't' KeyT 'u' KeyU 'v' KeyV 'w' KeyW 'x' KeyX
                    'y' KeyY 'z' KeyZ '0' Digit0 '1' Digit1 '2' Digit2 '3' Digit3 '4' Digit4 '5' Digit5 '6' Digit6 '7' Digit7
                    '8' Digit8 '9' Digit9 ' ' Space '-' Minus '=' Equal '.' Period ',' Comma '/' Slash '\'' Quote
                    ';' Semicolon '[' BracketLeft ']' BracketRight '\\' Backslash '`' Backquote);
                KeyDescriptor { physical_key, logical_key: LogicalKey::Character(c), key_location: KeyLocation::Standard }
            }
            Self::Named(name) => {
                let n = NAMED.iter().find(|n| n.0 == name).unwrap_or(&NAMED[0]);
                KeyDescriptor { physical_key: n.1, logical_key: LogicalKey::Named(n.2), key_location: n.3 }
            }
        }
    }
}

/// A USB keyboard's key for Ruffle, from its Windows virtual key (Flash's key codes) and the character it types.
pub fn from_vk(vk: u16, ch: Option<char>) -> Option<KeyDescriptor> {
    use KeyLocation::{Left, Numpad, Right, Standard};
    let typed = |physical, plain: char| KeyDescriptor {
        physical_key: physical,
        logical_key: LogicalKey::Character(ch.filter(|c| !c.is_control()).unwrap_or(plain)),
        key_location: Standard,
    };
    let named = |physical, logical, key_location| KeyDescriptor { physical_key: physical, logical_key: LogicalKey::Named(logical), key_location };
    let pad = |physical, plain: char| KeyDescriptor { key_location: Numpad, ..typed(physical, plain) };
    const LETTERS: [PhysicalKey; 26] = [
        PhysicalKey::KeyA, PhysicalKey::KeyB, PhysicalKey::KeyC, PhysicalKey::KeyD, PhysicalKey::KeyE, PhysicalKey::KeyF,
        PhysicalKey::KeyG, PhysicalKey::KeyH, PhysicalKey::KeyI, PhysicalKey::KeyJ, PhysicalKey::KeyK, PhysicalKey::KeyL,
        PhysicalKey::KeyM, PhysicalKey::KeyN, PhysicalKey::KeyO, PhysicalKey::KeyP, PhysicalKey::KeyQ, PhysicalKey::KeyR,
        PhysicalKey::KeyS, PhysicalKey::KeyT, PhysicalKey::KeyU, PhysicalKey::KeyV, PhysicalKey::KeyW, PhysicalKey::KeyX,
        PhysicalKey::KeyY, PhysicalKey::KeyZ,
    ];
    const DIGITS: [PhysicalKey; 10] = [
        PhysicalKey::Digit0, PhysicalKey::Digit1, PhysicalKey::Digit2, PhysicalKey::Digit3, PhysicalKey::Digit4,
        PhysicalKey::Digit5, PhysicalKey::Digit6, PhysicalKey::Digit7, PhysicalKey::Digit8, PhysicalKey::Digit9,
    ];
    const NUMPAD: [PhysicalKey; 10] = [
        PhysicalKey::Numpad0, PhysicalKey::Numpad1, PhysicalKey::Numpad2, PhysicalKey::Numpad3, PhysicalKey::Numpad4,
        PhysicalKey::Numpad5, PhysicalKey::Numpad6, PhysicalKey::Numpad7, PhysicalKey::Numpad8, PhysicalKey::Numpad9,
    ];
    const F: [(PhysicalKey, NamedKey); 12] = [
        (PhysicalKey::F1, NamedKey::F1), (PhysicalKey::F2, NamedKey::F2), (PhysicalKey::F3, NamedKey::F3),
        (PhysicalKey::F4, NamedKey::F4), (PhysicalKey::F5, NamedKey::F5), (PhysicalKey::F6, NamedKey::F6),
        (PhysicalKey::F7, NamedKey::F7), (PhysicalKey::F8, NamedKey::F8), (PhysicalKey::F9, NamedKey::F9),
        (PhysicalKey::F10, NamedKey::F10), (PhysicalKey::F11, NamedKey::F11), (PhysicalKey::F12, NamedKey::F12),
    ];
    Some(match vk {
        0x41..=0x5A => typed(LETTERS[(vk - 0x41) as usize], (b'a' + (vk - 0x41) as u8) as char),
        0x30..=0x39 => typed(DIGITS[(vk - 0x30) as usize], (b'0' + (vk - 0x30) as u8) as char),
        0x60..=0x69 => pad(NUMPAD[(vk - 0x60) as usize], (b'0' + (vk - 0x60) as u8) as char),
        0x70..=0x7B => named(F[(vk - 0x70) as usize].0, F[(vk - 0x70) as usize].1, Standard),
        0x20 => typed(PhysicalKey::Space, ' '),
        0x08 => named(PhysicalKey::Backspace, NamedKey::Backspace, Standard),
        0x09 => named(PhysicalKey::Tab, NamedKey::Tab, Standard),
        0x0D => named(PhysicalKey::Enter, NamedKey::Enter, Standard),
        0x10 | 0xA0 => named(PhysicalKey::ShiftLeft, NamedKey::Shift, Left),
        0xA1 => named(PhysicalKey::ShiftRight, NamedKey::Shift, Right),
        0x11 | 0xA2 => named(PhysicalKey::ControlLeft, NamedKey::Control, Left),
        0xA3 => named(PhysicalKey::ControlRight, NamedKey::Control, Right),
        0x12 | 0xA4 => named(PhysicalKey::AltLeft, NamedKey::Alt, Left),
        0xA5 => named(PhysicalKey::AltRight, NamedKey::Alt, Right),
        0x14 => named(PhysicalKey::CapsLock, NamedKey::CapsLock, Standard),
        0x1B => named(PhysicalKey::Escape, NamedKey::Escape, Standard),
        0x21 => named(PhysicalKey::PageUp, NamedKey::PageUp, Standard),
        0x22 => named(PhysicalKey::PageDown, NamedKey::PageDown, Standard),
        0x23 => named(PhysicalKey::End, NamedKey::End, Standard),
        0x24 => named(PhysicalKey::Home, NamedKey::Home, Standard),
        0x25 => named(PhysicalKey::ArrowLeft, NamedKey::ArrowLeft, Standard),
        0x26 => named(PhysicalKey::ArrowUp, NamedKey::ArrowUp, Standard),
        0x27 => named(PhysicalKey::ArrowRight, NamedKey::ArrowRight, Standard),
        0x28 => named(PhysicalKey::ArrowDown, NamedKey::ArrowDown, Standard),
        0x2D => named(PhysicalKey::Insert, NamedKey::Insert, Standard),
        0x2E => named(PhysicalKey::Delete, NamedKey::Delete, Standard),
        0x90 => named(PhysicalKey::NumLock, NamedKey::NumLock, Numpad),
        0x6A => pad(PhysicalKey::NumpadMultiply, '*'),
        0x6B => pad(PhysicalKey::NumpadAdd, '+'),
        0x6D => pad(PhysicalKey::NumpadSubtract, '-'),
        0x6E => pad(PhysicalKey::NumpadDecimal, '.'),
        0x6F => pad(PhysicalKey::NumpadDivide, '/'),
        0xBA => typed(PhysicalKey::Semicolon, ';'),
        0xBB => typed(PhysicalKey::Equal, '='),
        0xBC => typed(PhysicalKey::Comma, ','),
        0xBD => typed(PhysicalKey::Minus, '-'),
        0xBE => typed(PhysicalKey::Period, '.'),
        0xBF => typed(PhysicalKey::Slash, '/'),
        0xC0 => typed(PhysicalKey::Backquote, '`'),
        0xDB => typed(PhysicalKey::BracketLeft, '['),
        0xDC => typed(PhysicalKey::Backslash, '\\'),
        0xDD => typed(PhysicalKey::BracketRight, ']'),
        0xDE => typed(PhysicalKey::Quote, '\''),
        0xE2 => typed(PhysicalKey::IntlBackslash, '\\'),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stick {
    Mouse,
    Arrows,
    Wasd,
    Ijkl,
}
/// What a button or stick does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bind {
    Nothing,
    Click,
    RightClick,
    Key(Key),
    Stick(Stick),
}
impl Bind {
    /// As shown, and as settings.txt has it.
    pub fn name(self) -> String {
        match self {
            Self::Nothing => "Nothing".into(),
            Self::Click => "Left click".into(),
            Self::RightClick => "Right click".into(),
            Self::Key(Key::Char(' ')) => "Space".into(),
            Self::Key(Key::Char(c)) => c.to_uppercase().to_string(),
            Self::Key(Key::Named(n)) => n.into(),
            Self::Stick(Stick::Mouse) => "Mouse".into(),
            Self::Stick(Stick::Arrows) => "Arrow keys".into(),
            Self::Stick(Stick::Wasd) => "WASD".into(),
            Self::Stick(Stick::Ijkl) => "IJKL".into(),
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        let others = [Self::Nothing, Self::Click, Self::RightClick, Self::Key(Key::Char(' '))];
        if name == "Mouse click" {
            // As settings.txt had it before.
            return Some(Self::Click);
        }
        if let Some(b) = others.iter().chain(&STICK_BINDS).find(|b| b.name() == name) {
            return Some(*b);
        }
        if let Some(n) = NAMED.iter().find(|n| n.0 == name) {
            return Some(Self::Key(Key::Named(n.0)));
        }
        let mut letters = name.chars();
        match (letters.next(), letters.next()) {
            (Some(c), None) => Some(Self::Key(Key::Char(c.to_ascii_lowercase()))),
            _ => None,
        }
    }
}
pub const STICK_BINDS: [Bind; 5] =
    [Bind::Stick(Stick::Wasd), Bind::Stick(Stick::Arrows), Bind::Stick(Stick::Ijkl), Bind::Stick(Stick::Mouse), Bind::Nothing];

/// What can be remapped. Select isn't here: it opens the menu.
pub struct Input {
    pub name: &'static str,
    /// Its bit in Pad::buttons, or 0 for a stick.
    pub button: u32,
    pub default: Bind,
}
const fn key(name: &'static str, button: u32, c: char) -> Input {
    Input { name, button, default: Bind::Key(Key::Char(c)) }
}
const fn named(name: &'static str, button: u32, key: &'static str) -> Input {
    Input { name, button, default: Bind::Key(Key::Named(key)) }
}
pub const LEFT_STICK: usize = 15;
pub const INPUTS: [Input; 17] = [
    key("A", button::A, ' '),
    named("B", button::B, "Ctrl"),
    key("X", button::X, 'z'),
    key("Y", button::Y, 'x'),
    named("LB", button::LB, "Shift"),
    key("RB", button::RB, 'c'),
    named("LT", button::LT, "Esc"),
    Input { name: "RT", button: button::RT, default: Bind::Click },
    named("Start", button::START, "Enter"),
    named("D-pad up", button::UP, "Up"),
    named("D-pad down", button::DOWN, "Down"),
    named("D-pad left", button::LEFT, "Left"),
    named("D-pad right", button::RIGHT, "Right"),
    key("Left stick press", button::LS, 'p'),
    Input { name: "Right stick press", button: button::RS, default: Bind::Click },
    Input { name: "Left stick", button: 0, default: Bind::Stick(Stick::Wasd) },
    Input { name: "Right stick", button: 0, default: Bind::Stick(Stick::Mouse) },
];
pub type Binds = [Bind; INPUTS.len()];
/// The controllers, each with controls of its own.
pub const PLAYERS: usize = 4;

/// The keys a stick holds down.
pub fn stick_keys(stick: Stick, at: (f32, f32)) -> Vec<Key> {
    let set = match stick {
        Stick::Mouse => return Vec::new(),
        Stick::Arrows => ["Left", "Right", "Up", "Down"].map(Key::Named),
        Stick::Wasd => ['a', 'd', 'w', 's'].map(Key::Char),
        Stick::Ijkl => ['j', 'l', 'i', 'k'].map(Key::Char),
    };
    let on = [at.0 < -0.45, at.0 > 0.45, at.1 < -0.45, at.1 > 0.45];
    set.into_iter().zip(on).filter(|k| k.1).map(|k| k.0).collect()
}
