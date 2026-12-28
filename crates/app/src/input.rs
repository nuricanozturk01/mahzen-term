//! Maps Iced keyboard events to terminal keys.

use iced::keyboard::key::Named;
use iced::keyboard::{Key as IKey, Modifiers};
use mahzenterm_term::{Key, KeyInput, Mods};

/// Convert a key press into a terminal key plus modifiers (the classic encoding).
/// `text` is the layout-aware text produced by the press (handles dead keys, AltGr, Turkish letters).
#[cfg(test)]
fn to_term_key(key: &IKey, text: Option<&str>, modifiers: Modifiers) -> Option<(Key, Mods)> {
    term_key(key, text, modifiers, mahzenterm_platform::is_macos())
}

/// A key press for a terminal: the classic encoding, plus the key as it is without modifiers, which programs with
/// the enhanced keyboard want to know.
pub fn key_input(key: &IKey, text: Option<&str>, modifiers: Modifiers) -> Option<KeyInput> {
    input_for(key, text, modifiers, mahzenterm_platform::is_macos())
}

fn input_for(
    key: &IKey,
    text: Option<&str>,
    modifiers: Modifiers,
    macos: bool,
) -> Option<KeyInput> {
    let legacy = term_key(key, text, modifiers, macos)?;
    let all = Mods {
        shift: modifiers.shift(),
        alt: modifiers.alt(),
        ctrl: modifiers.control(),
    };
    let base = match key {
        IKey::Named(Named::Space) => Some(Key::Char(' ')),
        IKey::Named(named) => named_key(*named),
        IKey::Character(s) => s.chars().next().map(Key::Char),
        IKey::Unidentified => None,
    };
    let (key, mods, text) = match (base, legacy) {
        // Cmd never reaches a program: what stands for it does.
        _ if modifiers.logo() => (legacy.0, legacy.1, None),
        // Typed text; Option or AltGr only chose the character.
        (Some(Key::Char(base)), (Key::Char(typed), mods))
            if !mods.alt && !mods.ctrl && typed != '\0' =>
        {
            let shift = Mods {
                shift: all.shift,
                ..Mods::default()
            };
            (Key::Char(base), shift, Some(typed))
        }
        (Some(base), _) => (base, all, None),
        (None, (Key::Char(typed), mods)) => (Key::Char(typed), mods, Some(typed)),
        (None, _) => return None,
    };
    Some(KeyInput {
        legacy,
        key,
        mods,
        text,
    })
}

/// Text of a press that gave several characters at once (an accent that does not combine with the next letter).
pub fn composed_text(text: Option<&str>, modifiers: Modifiers) -> Option<&str> {
    text.filter(|t| {
        !modifiers.control()
            && !modifiers.logo()
            && t.chars().nth(1).is_some()
            && !t.chars().any(char::is_control)
    })
}

/// The Mac keys for moving on a command line, as the control keys every shell knows. Sent as arrows with a modifier,
/// most shells print `;3D` instead of moving.
fn mac_editing_key(named: Named, modifiers: Modifiers) -> Option<(Key, Mods)> {
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    match (named, modifiers) {
        (Named::ArrowLeft, Modifiers::LOGO) => Some((Key::Char('a'), ctrl)),
        (Named::ArrowRight, Modifiers::LOGO) => Some((Key::Char('e'), ctrl)),
        (Named::Backspace, Modifiers::LOGO) => Some((Key::Char('u'), ctrl)),
        (Named::ArrowLeft, Modifiers::ALT) => Some((Key::Char('b'), alt)),
        (Named::ArrowRight, Modifiers::ALT) => Some((Key::Char('f'), alt)),
        _ => None,
    }
}

fn named_key(named: Named) -> Option<Key> {
    Some(match named {
        Named::Enter => Key::Enter,
        Named::Tab => Key::Tab,
        Named::Backspace => Key::Backspace,
        Named::Escape => Key::Escape,
        Named::ArrowUp => Key::Up,
        Named::ArrowDown => Key::Down,
        Named::ArrowLeft => Key::Left,
        Named::ArrowRight => Key::Right,
        Named::Home => Key::Home,
        Named::End => Key::End,
        Named::PageUp => Key::PageUp,
        Named::PageDown => Key::PageDown,
        Named::Insert => Key::Insert,
        Named::Delete => Key::Delete,
        Named::Space => Key::Char(' '),
        Named::F1 => Key::F(1),
        Named::F2 => Key::F(2),
        Named::F3 => Key::F(3),
        Named::F4 => Key::F(4),
        Named::F5 => Key::F(5),
        Named::F6 => Key::F(6),
        Named::F7 => Key::F(7),
        Named::F8 => Key::F(8),
        Named::F9 => Key::F(9),
        Named::F10 => Key::F(10),
        Named::F11 => Key::F(11),
        Named::F12 => Key::F(12),
        _ => return None,
    })
}

fn term_key(
    key: &IKey,
    text: Option<&str>,
    modifiers: Modifiers,
    macos: bool,
) -> Option<(Key, Mods)> {
    if macos {
        if let IKey::Named(named) = key {
            if let Some(k) = mac_editing_key(*named, modifiers) {
                return Some(k);
            }
        }
    }
    // Cmd (Super) is for the application and the desktop: an unbound Cmd+K must not type a "k".
    if modifiers.logo() {
        return None;
    }
    let mods = Mods {
        shift: modifiers.shift(),
        alt: modifiers.alt(),
        ctrl: modifiers.control(),
    };

    if let IKey::Named(named) = key {
        return Some((named_key(*named)?, mods));
    }

    // Ctrl (and Alt) shortcuts need the unmodified base key; Windows reports AltGr as Ctrl+Alt,
    // in which case the produced text must win.
    let altgr_like = modifiers.control() && modifiers.alt();
    if (modifiers.control() || modifiers.alt()) && !altgr_like {
        if let IKey::Character(s) = key {
            let base = s.chars().next()?;
            let mut produced = text.unwrap_or_default().chars();
            let produced = match (produced.next(), produced.next()) {
                (Some(c), None) if !c.is_control() => Some(c),
                _ => None,
            };
            let c = if modifiers.control() {
                base.to_ascii_lowercase()
            } else {
                match produced {
                    // Option types the symbols missing on the keys of many layouts: `@ # { } [ ] \ | ~` on a Turkish
                    // or German Mac. Other characters (Option+B gives `∫`) leave Option to work as Alt.
                    Some(c)
                        if macos && c.is_ascii_punctuation() && !base.eq_ignore_ascii_case(&c) =>
                    {
                        return Some((Key::Char(c), Mods::default()));
                    }
                    Some(c) if !macos && modifiers.shift() => c,
                    _ if modifiers.shift() => base.to_uppercase().next().unwrap_or(base),
                    _ => base,
                }
            };
            return Some((
                Key::Char(c),
                Mods {
                    shift: false,
                    ..mods
                },
            ));
        }
    }

    let t = text?;
    let mut chars = t.chars();
    let c = chars.next()?;
    if c.is_control() {
        return None;
    }
    // Several characters are not a key: see `composed_text`.
    if chars.next().is_some() {
        return None;
    }
    Some((Key::Char(c), Mods::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> IKey {
        IKey::Character(s.into())
    }

    #[test]
    fn plain_text_uses_layout_text() {
        let r = to_term_key(&ch("s"), Some("ş"), Modifiers::empty());
        assert_eq!(r, Some((Key::Char('ş'), Mods::default())));
    }

    #[test]
    fn ctrl_c_is_base_key_with_ctrl() {
        let r = to_term_key(&ch("c"), Some("\u{3}"), Modifiers::CTRL).unwrap();
        assert_eq!(r.0, Key::Char('c'));
        assert!(r.1.ctrl);
    }

    #[test]
    fn altgr_as_ctrl_alt_keeps_produced_text() {
        let r = to_term_key(&ch("q"), Some("@"), Modifiers::CTRL | Modifiers::ALT);
        assert_eq!(r, Some((Key::Char('@'), Mods::default())));
    }

    #[test]
    fn option_types_the_symbols_of_the_layout_on_a_mac() {
        let mac = |k: &str, t: &str, m| term_key(&ch(k), Some(t), m, true);
        let plain = |c| Some((Key::Char(c), Mods::default()));
        // Turkish Q: Option+Q, Option+7, Option+Shift+7.
        assert_eq!(mac("q", "@", Modifiers::ALT), plain('@'));
        assert_eq!(mac("7", "{", Modifiers::ALT), plain('{'));
        assert_eq!(
            mac("7", "\\", Modifiers::ALT | Modifiers::SHIFT),
            plain('\\')
        );
        // Still Alt where the character is not one a command line needs.
        let (k, m) = mac("b", "∫", Modifiers::ALT).unwrap();
        assert_eq!((k, m.alt), (Key::Char('b'), true));
        let (k, m) = mac(".", ".", Modifiers::ALT).unwrap();
        assert_eq!((k, m.alt), (Key::Char('.'), true));
    }

    #[test]
    fn shift_counts_together_with_alt() {
        let both = Modifiers::ALT | Modifiers::SHIFT;
        let (k, m) = term_key(&ch("."), Some(">"), both, false).unwrap();
        assert_eq!((k, m.alt), (Key::Char('>'), true));
        let (k, _) = term_key(&ch("b"), Some("ı"), both, true).unwrap();
        assert_eq!(k, Key::Char('B'));
    }

    #[test]
    fn mac_keys_move_on_the_command_line_and_cmd_types_nothing() {
        let named =
            |n, m| term_key(&IKey::Named(n), None, m, true).map(|(k, m)| (k, m.ctrl, m.alt));
        assert_eq!(
            named(Named::ArrowLeft, Modifiers::ALT),
            Some((Key::Char('b'), false, true))
        );
        assert_eq!(
            named(Named::ArrowRight, Modifiers::LOGO),
            Some((Key::Char('e'), true, false))
        );
        assert_eq!(
            named(Named::Backspace, Modifiers::LOGO),
            Some((Key::Char('u'), true, false))
        );
        assert_eq!(term_key(&ch("k"), Some("k"), Modifiers::LOGO, true), None);
        let linux = term_key(&IKey::Named(Named::ArrowLeft), None, Modifiers::ALT, false);
        assert_eq!(linux.unwrap().0, Key::Left);
    }

    #[test]
    fn the_key_without_modifiers_is_known_too() {
        let shift = Modifiers::SHIFT;
        let i = input_for(&IKey::Named(Named::Enter), None, shift, true).unwrap();
        assert_eq!((i.key, i.mods.shift, i.text), (Key::Enter, true, None));
        let i = input_for(&ch("i"), Some("\t"), Modifiers::CTRL | shift, true).unwrap();
        assert_eq!(
            (i.key, i.mods.ctrl, i.mods.shift),
            (Key::Char('i'), true, true)
        );
        let i = input_for(&ch("a"), Some("A"), shift, true).unwrap();
        assert_eq!((i.key, i.text), (Key::Char('a'), Some('A')));
        // Option typed a symbol: the program sees text, not Alt.
        let i = input_for(&ch("q"), Some("@"), Modifiers::ALT, true).unwrap();
        assert_eq!((i.mods, i.text), (Mods::default(), Some('@')));
        // Option+Left is a word jump for shells and the plain key for programs that know it.
        let i = input_for(&IKey::Named(Named::ArrowLeft), None, Modifiers::ALT, true).unwrap();
        assert_eq!(
            (i.legacy.0, i.key, i.mods.alt),
            (Key::Char('b'), Key::Left, true)
        );
    }

    #[test]
    fn several_characters_at_once_are_text() {
        assert_eq!(composed_text(Some("´x"), Modifiers::empty()), Some("´x"));
        assert_eq!(composed_text(Some("x"), Modifiers::empty()), None);
        assert_eq!(composed_text(Some("ab"), Modifiers::CTRL), None);
        assert_eq!(composed_text(Some("a\n"), Modifiers::empty()), None);
    }

    #[test]
    fn named_keys_map() {
        let r = to_term_key(&IKey::Named(Named::ArrowUp), None, Modifiers::SHIFT).unwrap();
        assert_eq!(r.0, Key::Up);
        assert!(r.1.shift);
        assert_eq!(
            to_term_key(&IKey::Named(Named::Shift), None, Modifiers::SHIFT),
            None
        );
    }

    #[test]
    fn bare_control_text_is_dropped() {
        assert_eq!(
            to_term_key(
                &IKey::Named(Named::CapsLock),
                Some("\u{1}"),
                Modifiers::empty()
            ),
            None
        );
    }
}
