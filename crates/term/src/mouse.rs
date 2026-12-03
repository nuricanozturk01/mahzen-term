//! Mouse reports to programs that ask for them (vim, tmux, htop, a text browser): xterm modes 1000/1002/1003 with the
//! SGR (1006), UTF-8 (1005) or classic X10 coordinate encodings.

/// What the pointer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Release,
    /// The middle and right buttons (Press and Release above are the left one).
    PressMiddle,
    ReleaseMiddle,
    PressRight,
    ReleaseRight,
    /// Moved with the button held.
    Drag,
    /// Moved with no button held.
    Move,
    WheelUp,
    WheelDown,
}

/// How much a program wants to hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseLevel {
    #[default]
    Off,
    /// 1000: presses, releases and the wheel.
    Click,
    /// 1002: also moves while a button is held.
    Drag,
    /// 1003: all moves.
    Motion,
}

/// How coordinates are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseEncoding {
    /// `ESC [ M` and three bytes, columns up to 223.
    #[default]
    X10,
    /// 1005: like X10 with UTF-8 coordinates.
    Utf8,
    /// 1006: `ESC [ < b ; x ; y M/m`, no limit.
    Sgr,
}

impl MouseLevel {
    /// Whether a program in this mode wants an event of this kind.
    pub fn wants(self, kind: MouseKind) -> bool {
        match (self, kind) {
            (MouseLevel::Off, _) => false,
            (_, MouseKind::Move) => self == MouseLevel::Motion,
            (MouseLevel::Click, MouseKind::Drag) => false,
            _ => true,
        }
    }
}

/// The bytes for one event at 0-based `col`/`row`, or `None` when the program did not ask for it.
pub fn encode_mouse(
    level: MouseLevel,
    encoding: MouseEncoding,
    kind: MouseKind,
    col: u16,
    row: u16,
) -> Option<Vec<u8>> {
    if !level.wants(kind) {
        return None;
    }
    let button = match kind {
        MouseKind::Press | MouseKind::Release => 0,
        MouseKind::PressMiddle | MouseKind::ReleaseMiddle => 1,
        MouseKind::PressRight | MouseKind::ReleaseRight => 2,
        MouseKind::Drag => 32,
        MouseKind::Move => 35,
        MouseKind::WheelUp => 64,
        MouseKind::WheelDown => 65,
    };
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    Some(match encoding {
        MouseEncoding::Sgr => {
            let released = matches!(
                kind,
                MouseKind::Release | MouseKind::ReleaseMiddle | MouseKind::ReleaseRight
            );
            let end = if released { 'm' } else { 'M' };
            format!("\x1b[<{button};{x};{y}{end}").into_bytes()
        }
        MouseEncoding::X10 | MouseEncoding::Utf8 => {
            // The classic encodings have no "which button was released": release is button 3.
            let b = if kind == MouseKind::Release {
                3
            } else {
                button
            };
            let mut out = b"\x1b[M".to_vec();
            let push = |out: &mut Vec<u8>, v: u32| {
                let v = v + 32;
                if encoding == MouseEncoding::Utf8 {
                    let mut buf = [0u8; 4];
                    if let Some(c) = char::from_u32(v) {
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                } else {
                    // One byte: positions past 223 cannot be written, so they stop at the edge.
                    out.push(v.min(255) as u8);
                }
            };
            push(&mut out, b);
            push(&mut out, x);
            push(&mut out, y);
            out
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_reports_press_release_wheel_and_drag() {
        let e = |l, k, c, r| {
            encode_mouse(l, MouseEncoding::Sgr, k, c, r).map(|v| String::from_utf8(v).unwrap())
        };
        assert_eq!(
            e(MouseLevel::Click, MouseKind::Press, 0, 0).as_deref(),
            Some("\x1b[<0;1;1M")
        );
        assert_eq!(
            e(MouseLevel::Click, MouseKind::Release, 9, 4).as_deref(),
            Some("\x1b[<0;10;5m")
        );
        assert_eq!(
            e(MouseLevel::Click, MouseKind::WheelUp, 2, 2).as_deref(),
            Some("\x1b[<64;3;3M")
        );
        assert_eq!(
            e(MouseLevel::Click, MouseKind::WheelDown, 2, 2).as_deref(),
            Some("\x1b[<65;3;3M")
        );
        assert_eq!(
            e(MouseLevel::Drag, MouseKind::Drag, 1, 1).as_deref(),
            Some("\x1b[<32;2;2M")
        );
        assert_eq!(
            e(MouseLevel::Motion, MouseKind::Move, 1, 1).as_deref(),
            Some("\x1b[<35;2;2M")
        );
        assert_eq!(
            e(MouseLevel::Click, MouseKind::Press, 300, 100).as_deref(),
            Some("\x1b[<0;301;101M")
        );
    }

    #[test]
    fn middle_and_right_buttons_have_their_own_codes() {
        let e = |k| {
            String::from_utf8(encode_mouse(MouseLevel::Click, MouseEncoding::Sgr, k, 0, 0).unwrap())
                .unwrap()
        };
        assert_eq!(e(MouseKind::PressMiddle), "\x1b[<1;1;1M");
        assert_eq!(e(MouseKind::ReleaseMiddle), "\x1b[<1;1;1m");
        assert_eq!(e(MouseKind::PressRight), "\x1b[<2;1;1M");
        assert_eq!(e(MouseKind::ReleaseRight), "\x1b[<2;1;1m");
        let x10 = encode_mouse(
            MouseLevel::Click,
            MouseEncoding::X10,
            MouseKind::PressRight,
            0,
            0,
        )
        .unwrap();
        assert_eq!(x10, b"\x1b[M\"!!");
    }

    #[test]
    fn only_what_was_asked_for_is_sent() {
        let e = |l, k| encode_mouse(l, MouseEncoding::Sgr, k, 0, 0);
        assert!(e(MouseLevel::Off, MouseKind::Press).is_none());
        assert!(e(MouseLevel::Click, MouseKind::Drag).is_none());
        assert!(e(MouseLevel::Click, MouseKind::Move).is_none());
        assert!(e(MouseLevel::Drag, MouseKind::Move).is_none());
        assert!(e(MouseLevel::Drag, MouseKind::Drag).is_some());
        assert!(e(MouseLevel::Motion, MouseKind::Move).is_some());
    }

    #[test]
    fn classic_encodings_offset_by_32_and_release_is_button_3() {
        let press = encode_mouse(
            MouseLevel::Click,
            MouseEncoding::X10,
            MouseKind::Press,
            0,
            0,
        )
        .unwrap();
        assert_eq!(press, b"\x1b[M !!");
        let release = encode_mouse(
            MouseLevel::Click,
            MouseEncoding::X10,
            MouseKind::Release,
            0,
            0,
        )
        .unwrap();
        assert_eq!(release, b"\x1b[M#!!");
        // Far to the right X10 stops at the last byte it can write; UTF-8 keeps going.
        let far = encode_mouse(
            MouseLevel::Click,
            MouseEncoding::X10,
            MouseKind::Press,
            400,
            0,
        )
        .unwrap();
        assert_eq!(far[4], 255);
        let utf8 = encode_mouse(
            MouseLevel::Click,
            MouseEncoding::Utf8,
            MouseKind::Press,
            400,
            0,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(utf8[3..].to_vec())
                .unwrap()
                .chars()
                .nth(1),
            char::from_u32(401 + 32)
        );
    }
}
