//! The Kitty keyboard protocol ("progressive enhancement"): programs that ask for it get every key unambiguously, so
//! that Shift+Enter differs from Enter, Ctrl+I from Tab and Escape from the start of a sequence.
//!
//! Keys that only change a modifier are not reported, and neither is the key's place on a US layout.

use std::fmt::Write;

use crate::keys::{encode_key, Key, Mods};

/// What happened to a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Press,
    Repeat,
    Release,
}

/// A key as the user pressed it, for both ways to report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    /// The key and modifiers in terms of the classic encoding.
    pub legacy: (Key, Mods),
    /// The key itself, as it is without modifiers.
    pub key: Key,
    pub mods: Mods,
    /// The character typed, when the press typed one.
    pub text: Option<char>,
}

/// The enhancements a program turned on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KittyFlags {
    pub disambiguate: bool,
    pub events: bool,
    pub alternates: bool,
    pub all_keys: bool,
    pub text: bool,
}

impl KittyFlags {
    /// Whether keys are reported in the new way at all.
    pub fn active(self) -> bool {
        self.disambiguate || self.all_keys
    }
}

/// How a key is written: `CSI 1 ; mods <letter>`, `CSI n ; mods ~` or `CSI code ; mods u`.
enum Form {
    Letter(char),
    Tilde(u8),
    Code(u32),
}

fn form(key: Key) -> Option<Form> {
    Some(match key {
        Key::Char(c) => Form::Code(c.to_lowercase().next().unwrap_or(c).into()),
        Key::Escape => Form::Code(27),
        Key::Enter => Form::Code(13),
        Key::Tab => Form::Code(9),
        Key::Backspace => Form::Code(127),
        Key::Up => Form::Letter('A'),
        Key::Down => Form::Letter('B'),
        Key::Right => Form::Letter('C'),
        Key::Left => Form::Letter('D'),
        Key::Home => Form::Letter('H'),
        Key::End => Form::Letter('F'),
        Key::Insert => Form::Tilde(2),
        Key::Delete => Form::Tilde(3),
        Key::PageUp => Form::Tilde(5),
        Key::PageDown => Form::Tilde(6),
        Key::F(1) => Form::Letter('P'),
        Key::F(2) => Form::Letter('Q'),
        // Not `R`: that is how a cursor position report ends.
        Key::F(3) => Form::Tilde(13),
        Key::F(4) => Form::Letter('S'),
        Key::F(5) => Form::Tilde(15),
        Key::F(n @ 6..=10) => Form::Tilde(n + 11),
        Key::F(n @ 11..=12) => Form::Tilde(n + 12),
        Key::F(_) => return None,
    })
}

/// Encode a key for a program that turned on `flags`. `None` when it did not ask to hear about this.
pub fn encode_kitty(input: &KeyInput, action: KeyAction, flags: KittyFlags) -> Option<Vec<u8>> {
    let KeyInput {
        key, mods, text, ..
    } = *input;
    let released = action == KeyAction::Release;
    if released && !flags.events {
        return None;
    }
    let types = text.filter(|_| !mods.ctrl && !mods.alt);
    if !flags.all_keys {
        if let (Some(c), false) = (types, released) {
            return Some(c.to_string().into_bytes());
        }
        if matches!(key, Key::Enter | Key::Tab | Key::Backspace) {
            // A shell left behind by a crashed program must still understand these.
            if released {
                return None;
            }
            if mods == Mods::default() {
                return encode_key(key, mods, false);
            }
        }
    }
    let mut modifiers = String::new();
    let event = match action {
        KeyAction::Press => 1,
        KeyAction::Repeat => 2,
        KeyAction::Release => 3,
    };
    let with_event = flags.events && action != KeyAction::Press;
    if mods != Mods::default() || with_event {
        let _ = write!(modifiers, "{}", mods.param());
    }
    if with_event {
        let _ = write!(modifiers, ":{event}");
    }
    let mut out = String::from("\x1b[");
    match form(key)? {
        Form::Letter(letter) => {
            if !modifiers.is_empty() {
                let _ = write!(out, "1;{modifiers}");
            }
            out.push(letter);
        }
        Form::Tilde(n) => {
            let _ = write!(out, "{n}");
            if !modifiers.is_empty() {
                let _ = write!(out, ";{modifiers}");
            }
            out.push('~');
        }
        Form::Code(code) => {
            let _ = write!(out, "{code}");
            if let Some(shifted) =
                text.filter(|&c| flags.alternates && mods.shift && u32::from(c) != code)
            {
                let _ = write!(out, ":{}", u32::from(shifted));
            }
            let typed = types.filter(|_| flags.all_keys && flags.text && !released);
            if !modifiers.is_empty() || typed.is_some() {
                let _ = write!(out, ";{modifiers}");
            }
            if let Some(c) = typed {
                let _ = write!(out, ";{}", u32::from(c));
            }
            out.push('u');
        }
    }
    Some(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: Mods = Mods {
        shift: true,
        alt: false,
        ctrl: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: true,
    };
    const BASIC: KittyFlags = KittyFlags {
        disambiguate: true,
        events: false,
        alternates: false,
        all_keys: false,
        text: false,
    };

    fn enc(key: Key, mods: Mods, text: Option<char>, action: KeyAction, f: KittyFlags) -> String {
        let input = KeyInput {
            legacy: (key, mods),
            key,
            mods,
            text,
        };
        encode_kitty(&input, action, f).map_or("none".into(), |b| {
            String::from_utf8(b).unwrap().replace('\x1b', "^")
        })
    }

    #[test]
    fn ambiguous_keys_are_told_apart_and_text_stays_text() {
        let press = |k, m, t| enc(k, m, t, KeyAction::Press, BASIC);
        assert_eq!(press(Key::Enter, Mods::default(), None), "\r");
        assert_eq!(press(Key::Enter, SHIFT, None), "^[13;2u");
        assert_eq!(press(Key::Escape, Mods::default(), None), "^[27u");
        assert_eq!(press(Key::Char('i'), CTRL, None), "^[105;5u");
        assert_eq!(press(Key::Char('a'), SHIFT, Some('A')), "A");
        assert_eq!(press(Key::Char('q'), Mods::default(), Some('@')), "@");
        assert_eq!(press(Key::Up, Mods::default(), None), "^[A");
        assert_eq!(press(Key::Up, CTRL, None), "^[1;5A");
        assert_eq!(press(Key::F(3), Mods::default(), None), "^[13~");
        assert_eq!(press(Key::F(12), SHIFT, None), "^[24;2~");
        assert_eq!(enc(Key::Up, CTRL, None, KeyAction::Release, BASIC), "none");
    }

    #[test]
    fn repeats_and_releases_are_marked_when_asked_for() {
        let f = KittyFlags {
            events: true,
            ..BASIC
        };
        let none = Mods::default();
        assert_eq!(enc(Key::Up, none, None, KeyAction::Repeat, f), "^[1;1:2A");
        assert_eq!(enc(Key::Up, none, None, KeyAction::Release, f), "^[1;1:3A");
        assert_eq!(
            enc(Key::Char('a'), none, Some('a'), KeyAction::Release, f),
            "^[97;1:3u"
        );
        assert_eq!(enc(Key::Enter, none, None, KeyAction::Release, f), "none");
    }

    #[test]
    fn all_keys_carry_their_text_and_shifted_form() {
        let f = KittyFlags {
            alternates: true,
            all_keys: true,
            text: true,
            ..BASIC
        };
        let press = |k, m, t| enc(k, m, t, KeyAction::Press, f);
        assert_eq!(
            press(Key::Char('a'), Mods::default(), Some('a')),
            "^[97;;97u"
        );
        assert_eq!(press(Key::Char('a'), SHIFT, Some('A')), "^[97:65;2;65u");
        assert_eq!(press(Key::Enter, Mods::default(), None), "^[13u");
    }
}
