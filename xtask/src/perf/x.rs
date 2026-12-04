//! The X11 side: watching one pixel and typing with XTEST. Also owns a private Xephyr server.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, ImageFormat, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// An sRGB colour.
pub type Rgb = [u8; 3];

/// X keysyms used by the scenarios.
pub const KEY_C: u32 = 0x63;
pub const KEY_T: u32 = 0x74;
pub const KEY_X: u32 = 0x78;
pub const KEY_CONTROL: u32 = 0xffe3;
pub const KEY_SHIFT: u32 = 0xffe1;

/// How often the pixel is read while waiting for a colour.
const POLL: Duration = Duration::from_micros(200);

pub struct Screen {
    conn: RustConnection,
    root: u32,
    /// The watched point: the centre of the screen.
    at: (i16, i16),
}

impl Screen {
    pub fn open(display: &str) -> Result<Self> {
        let (conn, n) = x11rb::connect(Some(display))
            .with_context(|| format!("cannot connect to X display {display}"))?;
        let screen = conn.setup().roots.get(n).context("no X screen")?;
        let root = screen.root;
        let half = |v: u16| i16::try_from(v / 2).unwrap_or(0);
        let at = (half(screen.width_in_pixels), half(screen.height_in_pixels));
        Ok(Self { conn, root, at })
    }

    /// The colour currently shown at the watched point.
    pub fn pixel(&self) -> Result<Rgb> {
        let image = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                self.at.0,
                self.at.1,
                1,
                1,
                u32::MAX,
            )?
            .reply()?;
        match image.data.get(..3) {
            Some(&[b, g, r]) => Ok([r, g, b]),
            _ => bail!("unexpected pixel format"),
        }
    }

    /// Wait until the watched point shows `want` and return when that was first seen.
    pub fn wait_for(&self, want: Rgb, timeout: Duration) -> Result<Instant> {
        let start = Instant::now();
        loop {
            if close_to(self.pixel()?, want) {
                return Ok(Instant::now());
            }
            if start.elapsed() > timeout {
                bail!(
                    "the screen never showed {want:?} (last: {:?})",
                    self.pixel()?
                );
            }
            std::thread::sleep(POLL);
        }
    }

    fn keycode(&self, keysym: u32) -> Result<u8> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self
            .conn
            .get_keyboard_mapping(min, max - min + 1)?
            .reply()?;
        let per = usize::from(map.keysyms_per_keycode).max(1);
        map.keysyms
            .chunks(per)
            .position(|syms| syms.contains(&keysym))
            .and_then(|i| u8::try_from(i).ok())
            .map(|i| min + i)
            .with_context(|| format!("no key for keysym {keysym:#x}"))
    }

    /// Press the keys in order and release them in reverse (a chord), to the focused window.
    pub fn chord(&self, keysyms: &[u32]) -> Result<()> {
        let codes = keysyms
            .iter()
            .map(|&k| self.keycode(k))
            .collect::<Result<Vec<_>>>()?;
        let events = codes
            .iter()
            .map(|&c| (KEY_PRESS_EVENT, c))
            .chain(codes.iter().rev().map(|&c| (KEY_RELEASE_EVENT, c)));
        for (kind, code) in events {
            self.conn
                .xtest_fake_input(kind, code, 0, self.root, 0, 0, 0)?;
        }
        self.conn.flush()?;
        Ok(())
    }
}

/// Colours within a small distance count as equal (colour management and dithering).
pub fn close_to(a: Rgb, b: Rgb) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 12)
}

/// A private X server (Xephyr with a window manager), killed when dropped. Only these two children are ever killed.
pub struct Nested {
    pub display: String,
    children: Vec<Child>,
}

impl Nested {
    pub fn start(host_display: &str) -> Result<Self> {
        let number = (20..200)
            .find(|n| !in_use(*n))
            .context("no free X display number")?;
        let display = format!(":{number}");
        let quiet = |c: &mut Command| {
            c.stdout(Stdio::null()).stderr(Stdio::null());
        };
        let mut server = Command::new("Xephyr");
        server
            .args([&display, "-screen", "1920x1080", "-nolisten", "tcp"])
            .env("DISPLAY", host_display);
        quiet(&mut server);
        let mut nested = Self {
            children: vec![server.spawn().context("cannot start Xephyr")?],
            display,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Screen::open(&nested.display).is_err() {
            if Instant::now() > deadline {
                bail!("Xephyr did not come up on {}", nested.display);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut wm = Command::new("metacity");
        wm.arg("--no-composite").env("DISPLAY", &nested.display);
        quiet(&mut wm);
        nested
            .children
            .push(wm.spawn().context("cannot start metacity")?);
        std::thread::sleep(Duration::from_secs(1));
        Ok(nested)
    }
}

/// Whether a running X server holds display `n`. A lock file left by a server that died does not count: the next
/// server takes it over.
fn in_use(n: u32) -> bool {
    std::fs::read_to_string(format!("/tmp/.X{n}-lock"))
        .ok()
        .and_then(|pid| pid.trim().parse::<u32>().ok())
        .is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
}

impl Drop for Nested {
    fn drop(&mut self) {
        for child in self.children.iter_mut().rev() {
            // SIGTERM, so Xephyr removes its socket and lock file; `kill` is only the fallback.
            let asked = Command::new("kill")
                .arg(child.id().to_string())
                .status()
                .is_ok_and(|s| s.success());
            if !asked {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_colours_match_and_others_do_not() {
        assert!(close_to([255, 0, 255], [250, 5, 250]));
        assert!(!close_to([255, 0, 255], [0, 255, 0]));
    }
}
