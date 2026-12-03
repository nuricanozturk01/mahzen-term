//! Terminal input for `tf web`: raw bytes become keys, mouse reports (SGR 1006), pastes and terminal answers.
//! Pure and incremental: bytes may arrive in pieces, an unfinished sequence waits for the next read.

/// A key, independent of how the terminal wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Function(u8),
}

/// Held modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// What the pointer did, in the terminal's own terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    Press(u8),
    Release(u8),
    Move,
    Drag(u8),
    WheelUp,
    WheelDown,
}

/// One thing the user (or the terminal) said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(Key, Mods),
    Mouse {
        what: Pointer,
        /// 0-based cell.
        col: u16,
        row: u16,
        mods: Mods,
    },
    Paste(String),
    /// The answer to `CSI 16 t`: the size of a cell in pixels (width, height).
    CellSize(u32, u32),
}

/// Longest paste kept.
const MAX_PASTE: usize = 1 << 20;

fn mods_from(code: u32) -> Mods {
    // xterm: 1 + (shift 1, alt 2, ctrl 4).
    let m = code.saturating_sub(1);
    Mods {
        shift: m & 1 != 0,
        alt: m & 2 != 0,
        ctrl: m & 4 != 0,
    }
}

/// Take what is complete from `buf` (left with an unfinished tail). `flush` says no more bytes are coming for now,
/// so a lone ESC is the Escape key.
pub fn parse(buf: &mut Vec<u8>, flush: bool) -> Vec<Input> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        if b == 0x1b {
            match parse_escape(&buf[i..]) {
                Escape::Done(n, input) => {
                    out.extend(input);
                    i += n;
                }
                Escape::Incomplete => {
                    if flush && buf.len() - i == 1 {
                        out.push(Input::Key(Key::Escape, Mods::default()));
                        i += 1;
                    } else if flush {
                        // A broken sequence: drop its ESC and read on.
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        // Plain bytes: control keys, then UTF-8 text.
        let (key, mods, n) = match b {
            b'\r' | b'\n' => (Some(Key::Enter), Mods::default(), 1),
            b'\t' => (Some(Key::Tab), Mods::default(), 1),
            0x7f | 0x08 => (Some(Key::Backspace), Mods::default(), 1),
            0x01..=0x1a => (
                Some(Key::Char((b + 0x60) as char)),
                Mods {
                    ctrl: true,
                    ..Mods::default()
                },
                1,
            ),
            0x00 | 0x1c..=0x1f => (None, Mods::default(), 1),
            _ => {
                let len = match b {
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => 1,
                };
                if buf.len() - i < len {
                    break; // a character cut by the read: wait for the rest
                }
                match std::str::from_utf8(&buf[i..i + len]) {
                    Ok(s) => (s.chars().next().map(Key::Char), Mods::default(), len),
                    Err(_) => (None, Mods::default(), 1),
                }
            }
        };
        if let Some(k) = key {
            out.push(Input::Key(k, mods));
        }
        i += n;
    }
    buf.drain(..i);
    out
}

enum Escape {
    Done(usize, Option<Input>),
    Incomplete,
}

fn parse_escape(b: &[u8]) -> Escape {
    if b.len() < 2 {
        return Escape::Incomplete;
    }
    match b[1] {
        b'[' => parse_csi(b),
        b'O' => {
            // SS3: application-mode arrows, Home, End and F1-F4.
            if b.len() < 3 {
                return Escape::Incomplete;
            }
            let key = match b[2] {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
                b'H' => Some(Key::Home),
                b'F' => Some(Key::End),
                b'P'..=b'S' => Some(Key::Function(b[2] - b'P' + 1)),
                _ => None,
            };
            Escape::Done(3, key.map(|k| Input::Key(k, Mods::default())))
        }
        // ESC then a character: Alt+character.
        0x20..=0x7e => Escape::Done(
            2,
            Some(Input::Key(
                Key::Char(b[1] as char),
                Mods {
                    alt: true,
                    ..Mods::default()
                },
            )),
        ),
        // ESC then a control byte or a high byte: the Escape key, then whatever follows on its own.
        _ => Escape::Done(1, Some(Input::Key(Key::Escape, Mods::default()))),
    }
}

fn parse_csi(b: &[u8]) -> Escape {
    // ESC [ params final
    let mut end = 2;
    while end < b.len() && !(0x40..=0x7e).contains(&b[end]) {
        end += 1;
    }
    if end >= b.len() {
        // Over-long garbage is cut so it cannot hold the parser forever.
        return if b.len() > 64 {
            Escape::Done(2, None)
        } else {
            Escape::Incomplete
        };
    }
    let fin = b[end];
    let body = std::str::from_utf8(&b[2..end]).unwrap_or("");
    let n = end + 1;
    // Bracketed paste: everything up to ESC [ 201 ~.
    if fin == b'~' && body == "200" {
        let rest = &b[n..];
        let tail = b"\x1b[201~";
        return match rest.windows(tail.len()).position(|w| w == tail) {
            Some(p) => {
                let text = String::from_utf8_lossy(&rest[..p.min(MAX_PASTE)])
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
                    .collect();
                Escape::Done(n + p + tail.len(), Some(Input::Paste(text)))
            }
            None if rest.len() > MAX_PASTE + 16 => Escape::Done(b.len(), None),
            None => Escape::Incomplete,
        };
    }
    // SGR mouse: ESC [ < b ; x ; y M|m
    if let Some(params) = body.strip_prefix('<') {
        if fin == b'M' || fin == b'm' {
            let nums: Vec<u32> = params.split(';').filter_map(|p| p.parse().ok()).collect();
            if let [code, x, y] = nums[..] {
                let mods = Mods {
                    shift: code & 4 != 0,
                    alt: code & 8 != 0,
                    ctrl: code & 16 != 0,
                };
                let button = (code & 3) as u8;
                let what = if code & 64 != 0 {
                    if code & 1 == 0 {
                        Pointer::WheelUp
                    } else {
                        Pointer::WheelDown
                    }
                } else if code & 32 != 0 {
                    if button == 3 {
                        Pointer::Move
                    } else {
                        Pointer::Drag(button)
                    }
                } else if fin == b'm' {
                    Pointer::Release(button)
                } else {
                    Pointer::Press(button)
                };
                return Escape::Done(
                    n,
                    Some(Input::Mouse {
                        what,
                        col: u16::try_from(x.saturating_sub(1)).unwrap_or(u16::MAX),
                        row: u16::try_from(y.saturating_sub(1)).unwrap_or(u16::MAX),
                        mods,
                    }),
                );
            }
        }
        return Escape::Done(n, None);
    }
    // The answer to CSI 16 t: ESC [ 6 ; height ; width t
    if fin == b't' {
        let nums: Vec<u32> = body.split(';').filter_map(|p| p.parse().ok()).collect();
        if let [6, h, w] = nums[..] {
            if w > 0 && h > 0 {
                return Escape::Done(n, Some(Input::CellSize(w, h)));
            }
        }
        return Escape::Done(n, None);
    }
    let nums: Vec<u32> = body.split(';').map(|p| p.parse().unwrap_or(0)).collect();
    let mods = nums.get(1).map_or(Mods::default(), |m| mods_from(*m));
    let first = nums.first().copied().unwrap_or(0);
    let key = match fin {
        b'A' => Some(Key::Up),
        b'B' => Some(Key::Down),
        b'C' => Some(Key::Right),
        b'D' => Some(Key::Left),
        b'H' => Some(Key::Home),
        b'F' => Some(Key::End),
        b'Z' => Some(Key::Tab), // Shift+Tab
        b'~' => match first {
            1 | 7 => Some(Key::Home),
            3 => Some(Key::Delete),
            4 | 8 => Some(Key::End),
            5 => Some(Key::PageUp),
            6 => Some(Key::PageDown),
            11..=15 => Some(Key::Function((first - 10) as u8)),
            17..=21 => Some(Key::Function((first - 11) as u8)),
            23 | 24 => Some(Key::Function((first - 12) as u8)),
            _ => None,
        },
        _ => None,
    };
    let mods = if fin == b'Z' {
        Mods {
            shift: true,
            ..mods
        }
    } else {
        mods
    };
    Escape::Done(n, key.map(|k| Input::Key(k, mods)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Vec<Input> {
        let mut b = bytes.to_vec();
        parse(&mut b, true)
    }

    fn key(k: Key) -> Input {
        Input::Key(k, Mods::default())
    }

    #[test]
    fn text_and_control_keys() {
        assert_eq!(
            all("aé日\r\t\x7f".as_bytes()),
            [
                key(Key::Char('a')),
                key(Key::Char('é')),
                key(Key::Char('日')),
                key(Key::Enter),
                key(Key::Tab),
                key(Key::Backspace)
            ]
        );
        assert_eq!(
            all(b"\x0c"),
            [Input::Key(
                Key::Char('l'),
                Mods {
                    ctrl: true,
                    ..Mods::default()
                }
            )]
        );
    }

    #[test]
    fn arrows_with_modifiers_and_function_keys() {
        assert_eq!(all(b"\x1b[A\x1bOB"), [key(Key::Up), key(Key::Down)]);
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(all(b"\x1b[1;3D"), [Input::Key(Key::Left, alt)]);
        assert_eq!(all(b"\x1b[15~"), [key(Key::Function(5))]);
        assert_eq!(
            all(b"\x1b[3~\x1b[5~\x1b[6~"),
            [key(Key::Delete), key(Key::PageUp), key(Key::PageDown)]
        );
        assert_eq!(all(b"\x1bb"), [Input::Key(Key::Char('b'), alt)]);
    }

    #[test]
    fn escape_followed_at_once_by_another_key_is_still_escape() {
        // Typing fast: Esc then Ctrl+W arrive in one read.
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(
            all(b"\x1b\x17"),
            [key(Key::Escape), Input::Key(Key::Char('w'), ctrl)]
        );
        assert_eq!(all(b"\x1b\r"), [key(Key::Escape), key(Key::Enter)]);
    }

    #[test]
    fn escape_alone_is_a_key_only_once_the_read_is_over() {
        let mut b = b"\x1b".to_vec();
        assert!(parse(&mut b, false).is_empty());
        assert_eq!(b, b"\x1b", "waits for more");
        assert_eq!(parse(&mut b, true), [key(Key::Escape)]);
        // A sequence split across reads is put together.
        let mut b = b"\x1b[".to_vec();
        assert!(parse(&mut b, false).is_empty());
        b.extend_from_slice(b"B");
        assert_eq!(parse(&mut b, false), [key(Key::Down)]);
        assert!(b.is_empty());
        // So is a character cut in two.
        let bytes = "日".as_bytes();
        let mut b = bytes[..1].to_vec();
        assert!(parse(&mut b, false).is_empty());
        b.extend_from_slice(&bytes[1..]);
        assert_eq!(parse(&mut b, false), [key(Key::Char('日'))]);
    }

    #[test]
    fn sgr_mouse_reports() {
        let m = |what, col, row| Input::Mouse {
            what,
            col,
            row,
            mods: Mods::default(),
        };
        assert_eq!(all(b"\x1b[<0;10;5M"), [m(Pointer::Press(0), 9, 4)]);
        assert_eq!(all(b"\x1b[<0;10;5m"), [m(Pointer::Release(0), 9, 4)]);
        assert_eq!(all(b"\x1b[<32;3;3M"), [m(Pointer::Drag(0), 2, 2)]);
        assert_eq!(all(b"\x1b[<35;3;3M"), [m(Pointer::Move, 2, 2)]);
        assert_eq!(all(b"\x1b[<64;1;1M"), [m(Pointer::WheelUp, 0, 0)]);
        assert_eq!(all(b"\x1b[<65;1;1M"), [m(Pointer::WheelDown, 0, 0)]);
        assert_eq!(all(b"\x1b[<2;1;1M"), [m(Pointer::Press(2), 0, 0)]);
        // Nonsense is dropped, not turned into keys.
        assert!(!all(b"\x1b[<x;y;zM")
            .iter()
            .any(|i| matches!(i, Input::Mouse { .. })));
        assert!(all(b"\x1b[<1;2M").is_empty(), "too few numbers");
    }

    #[test]
    fn pastes_and_the_cell_size_answer() {
        assert_eq!(
            all(b"\x1b[200~hello\x07\nworld\x1b[201~x"),
            [Input::Paste("hello\nworld".into()), key(Key::Char('x'))]
        );
        let mut b = b"\x1b[200~half".to_vec();
        assert!(parse(&mut b, false).is_empty(), "an unfinished paste waits");
        assert_eq!(all(b"\x1b[6;17;8t"), [Input::CellSize(8, 17)]);
        assert!(all(b"\x1b[6;0;0t").is_empty());
    }
}
