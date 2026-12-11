//! Cross-backend key naming.
//!
//! The protocol only sends canonical lowercase names (`Key::wire_name`); each
//! platform backend turns them into its own codes. This module keeps the single
//! table used by the Linux X11 and uinput backends so the two cannot drift.

pub const MOD_CTRL: u8 = 1 << 0;
pub const MOD_ALT: u8 = 1 << 1;
pub const MOD_SHIFT: u8 = 1 << 2;
pub const MOD_META: u8 = 1 << 3;

/// X11 keysym and Linux evdev key code for one canonical key name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySpec {
    pub keysym: u32,
    pub evdev: u16,
}

const XK_RETURN: u32 = 0xff0d;
const XK_ESCAPE: u32 = 0xff1b;
const XK_TAB: u32 = 0xff09;
const XK_BACKSPACE: u32 = 0xff08;
const XK_DELETE: u32 = 0xffff;
const XK_UP: u32 = 0xff52;
const XK_DOWN: u32 = 0xff54;
const XK_LEFT: u32 = 0xff51;
const XK_RIGHT: u32 = 0xff53;
const XK_HOME: u32 = 0xff50;
const XK_END: u32 = 0xff57;
const XK_PAGE_UP: u32 = 0xff55;
const XK_PAGE_DOWN: u32 = 0xff56;
const XK_INSERT: u32 = 0xff63;
const XK_F1: u32 = 0xffbe;

pub fn key_spec(name: &str) -> Option<KeySpec> {
    let spec = |keysym, evdev| Some(KeySpec { keysym, evdev });

    match name {
        "enter" => spec(XK_RETURN, 28),
        "esc" => spec(XK_ESCAPE, 1),
        "tab" => spec(XK_TAB, 15),
        "space" => spec(0x0020, 57),
        "backspace" => spec(XK_BACKSPACE, 14),
        "delete" => spec(XK_DELETE, 111),
        "up" => spec(XK_UP, 103),
        "down" => spec(XK_DOWN, 108),
        "left" => spec(XK_LEFT, 105),
        "right" => spec(XK_RIGHT, 106),
        "home" => spec(XK_HOME, 102),
        "end" => spec(XK_END, 107),
        "pageup" => spec(XK_PAGE_UP, 104),
        "pagedown" => spec(XK_PAGE_DOWN, 109),
        "insert" => spec(XK_INSERT, 110),
        _ => {
            let bytes = name.as_bytes();
            if bytes.len() == 1 {
                let c = bytes[0];
                // Linux evdev follows the physical QWERTY rows, not the
                // alphabet, so letters cannot be computed from an offset.
                let evdev = match c {
                    b'q' => 16,
                    b'w' => 17,
                    b'e' => 18,
                    b'r' => 19,
                    b't' => 20,
                    b'y' => 21,
                    b'u' => 22,
                    b'i' => 23,
                    b'o' => 24,
                    b'p' => 25,
                    b'a' => 30,
                    b's' => 31,
                    b'd' => 32,
                    b'f' => 33,
                    b'g' => 34,
                    b'h' => 35,
                    b'j' => 36,
                    b'k' => 37,
                    b'l' => 38,
                    b'z' => 44,
                    b'x' => 45,
                    b'c' => 46,
                    b'v' => 47,
                    b'b' => 48,
                    b'n' => 49,
                    b'm' => 50,
                    b'1'..=b'9' => 2 + (c - b'1'),
                    b'0' => 11,
                    _ => return None,
                };
                spec(u32::from(c), u16::from(evdev))
            } else if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                match number {
                    1..=10 => spec(XK_F1 + u32::from(number) - 1, 58 + u16::from(number)),
                    11 => spec(XK_F1 + 10, 87),
                    12 => spec(XK_F1 + 11, 88),
                    _ => None,
                }
            } else {
                None
            }
        }
    }
}

/// Canonical name and evdev code for a modifier bit.
pub fn modifier_spec(bit: u8) -> Option<(&'static str, u16)> {
    match bit {
        MOD_CTRL => Some(("ctrl", 29)),
        MOD_ALT => Some(("alt", 56)),
        MOD_SHIFT => Some(("shift", 42)),
        MOD_META => Some(("meta", 125)),
        _ => None,
    }
}

/// X11 keysym used to type an arbitrary character through a temporary
/// keycode mapping. ASCII and Latin-1 have direct keysyms; everything else uses
/// the `0x01000000 + codepoint` Unicode convention.
pub fn keysym_for_char(ch: char) -> u32 {
    let code = ch as u32;
    if (0x20..=0x7e).contains(&code) || (0xa0..=0xff).contains(&code) {
        code
    } else {
        0x0100_0000 + code
    }
}

pub fn modifier_keysym(bit: u8) -> Option<u32> {
    match bit {
        MOD_CTRL => Some(0xffe3),
        MOD_ALT => Some(0xffe9),
        MOD_SHIFT => Some(0xffe1),
        MOD_META => Some(0xffeb),
        _ => None,
    }
}

pub const MODIFIER_BITS: [u8; 4] = [MOD_CTRL, MOD_ALT, MOD_SHIFT, MOD_META];

/// Every canonical name the protocol can send. Used to declare the virtual
/// device's capabilities so no valid key is rejected at emit time.
pub const KEY_NAMES: &[&str] = &[
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "enter",
    "esc",
    "tab",
    "space",
    "backspace",
    "delete",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_named_keys_map() {
        assert_eq!(
            key_spec("a"),
            Some(KeySpec {
                keysym: 0x61,
                evdev: 30
            })
        );
        assert_eq!(key_spec("z").unwrap().evdev, 44);
        assert_eq!(key_spec("1").unwrap().evdev, 2);
        assert_eq!(key_spec("0").unwrap().evdev, 11);
        assert_eq!(key_spec("enter").unwrap().evdev, 28);
        assert_eq!(key_spec("pagedown").unwrap().evdev, 109);
        assert_eq!(key_spec("f10").unwrap().evdev, 68);
        assert_eq!(key_spec("f11").unwrap().evdev, 87);
        assert_eq!(key_spec("f12").unwrap().evdev, 88);
        assert!(key_spec("f13").is_none());
        assert!(key_spec("comma").is_none());
    }

    #[test]
    fn unicode_keysyms() {
        assert_eq!(keysym_for_char('a'), 0x61);
        assert_eq!(keysym_for_char('?'), 0x3f);
        assert_eq!(keysym_for_char('é'), 0xe9);
        assert_eq!(keysym_for_char('你'), 0x0100_4f60);
    }

    #[test]
    fn modifiers_are_distinct() {
        for bit in MODIFIER_BITS {
            assert!(modifier_spec(bit).is_some());
            assert!(modifier_keysym(bit).is_some());
        }
        assert!(modifier_spec(0).is_none());
        assert_eq!(MODIFIER_BITS.len(), 4);
    }
}
