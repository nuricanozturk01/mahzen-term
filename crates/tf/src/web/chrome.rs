//! Finding and starting Chrome (or Chromium, Edge, Brave) for `tf web`.
//!
//! It runs headless with a private, throw-away profile (no cookies or history survive), its sandbox on, extensions,
//! sync and permission prompts off, and a debugging port on the loopback interface only.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Program names looked up on `PATH`, best first.
const NAMES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "chrome",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
];

/// Fixed places (macOS bundles, Windows installs, Linux packages that skip `PATH`).
const PLACES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
    "/opt/google/chrome/chrome",
    "/usr/bin/chromium",
];

/// The browser to use: `$MAHZENTERM_CHROME` if set, else the first one found.
pub fn find() -> Option<PathBuf> {
    find_with(
        std::env::var_os("MAHZENTERM_CHROME").map(PathBuf::from),
        std::env::var_os("PATH").as_deref(),
    )
}

fn find_with(custom: Option<PathBuf>, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if let Some(c) = custom {
        return c.is_file().then_some(c);
    }
    if let Some(path) = path {
        for dir in std::env::split_paths(path) {
            for name in NAMES {
                for ext in ["", ".exe"] {
                    let p = dir.join(format!("{name}{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    PLACES.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// The command line, for showing to the user and for starting.
pub fn args(profile: &Path, width: u32, height: u32) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--remote-debugging-port=0".into(),
        "--remote-debugging-address=127.0.0.1".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-sync".into(),
        "--disable-background-networking".into(),
        "--disable-component-update".into(),
        "--disable-default-apps".into(),
        "--disable-breakpad".into(),
        "--deny-permission-prompts".into(),
        // A person drives this browser: it should not announce itself as an automated one (`navigator.webdriver`).
        "--disable-blink-features=AutomationControlled".into(),
        // Pages may play sound (YouTube, music): it goes to the system audio output like in any browser.
        "--autoplay-policy=document-user-activation-required".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
        format!("--window-size={width},{height}"),
        "about:blank".into(),
    ]
}

/// Where the browser keeps its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// A throw-away folder, deleted when `tf web` ends.
    Temporary,
    /// A folder that stays (cookies, logins): `<config dir>/web-profile`, private to this user.
    Persistent(PathBuf),
}

/// A running browser. Dropping it stops the browser (and deletes a temporary profile).
pub struct Chrome {
    child: Child,
    profile: PathBuf,
    temporary: bool,
    /// `ws://127.0.0.1:PORT/devtools/browser/ID`.
    pub endpoint: String,
}

impl Chrome {
    pub fn start(program: &Path, width: u32, height: u32, kind: &Profile) -> Result<Self, String> {
        let (profile, temporary) = match kind {
            Profile::Persistent(dir) => {
                mahzenterm_platform::ensure_private_dir(dir)
                    .map_err(|e| format!("cannot use the profile folder {}: {e}", dir.display()))?;
                (dir.clone(), false)
            }
            Profile::Temporary => {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos());
                let dir = std::env::temp_dir()
                    .join(format!("mahzenterm-web-{}-{nanos}", std::process::id()));
                mahzenterm_platform::create_private_dir(&dir)
                    .map_err(|e| format!("cannot create a private profile folder: {e}"))?;
                (dir, true)
            }
        };
        let cleanup = |profile: &Path| {
            if temporary {
                let _ = std::fs::remove_dir_all(profile);
            }
        };
        let mut command = Command::new(program);
        command
            .args(args(&profile, width, height))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // The browser ends with us, even when we are killed outright.
        mahzenterm_platform::die_with_parent(&mut command);
        let mut child = command.spawn().map_err(|e| {
            cleanup(&profile);
            format!("cannot start {}: {e}", program.display())
        })?;
        let stderr = child.stderr.take();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Some(stderr) = stderr else { return };
            let mut sent = false;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !sent {
                    if let Some(url) = parse_endpoint(&line) {
                        let _ = tx.send(Ok(url));
                        sent = true;
                    }
                }
                // Keep reading so the browser never blocks on a full pipe.
            }
            if !sent {
                let _ = tx.send(Err("the browser exited before it was ready".to_owned()));
            }
        });
        let endpoint = match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(url)) => url,
            other => {
                let _ = child.kill();
                let _ = child.wait();
                cleanup(&profile);
                return Err(match other {
                    Ok(Err(e)) => format!(
                        "{e} (the profile may be in use by another browser, or, as root or in a container, Chrome's sandbox cannot start)"
                    ),
                    _ => "the browser did not become ready in 20 seconds".to_owned(),
                });
            }
        };
        Ok(Self {
            child,
            profile,
            temporary,
            endpoint,
        })
    }
}

/// The user agent a normal Chrome sends: headless mode says `HeadlessChrome`, which sites (Google's CAPTCHA among them)
/// treat as a robot and answer with "please try again" forever.
pub fn normal_user_agent(reported: &str) -> String {
    reported.replace("HeadlessChrome", "Chrome")
}

/// `Accept-Language` from the locale (`tr_TR.UTF-8` -> `tr-TR,tr;q=0.9,en;q=0.8`).
pub fn accept_language(locale: Option<&str>) -> String {
    let tag = locale
        .and_then(|l| l.split(['.', '@']).next())
        .filter(|l| l.len() >= 2 && *l != "C" && *l != "POSIX")
        .map(|l| l.replace('_', "-"));
    match tag {
        Some(t) => {
            let lang = t.split('-').next().unwrap_or("en").to_owned();
            if lang == "en" {
                format!("{t},en;q=0.9")
            } else {
                format!("{t},{lang};q=0.9,en;q=0.8")
            }
        }
        None => "en-US,en;q=0.9".to_owned(),
    }
}

/// `DevTools listening on ws://127.0.0.1:41355/devtools/browser/abc` -> the address.
pub fn parse_endpoint(line: &str) -> Option<String> {
    let rest = line.split("DevTools listening on ").nth(1)?.trim();
    (rest.starts_with("ws://127.0.0.1:")
        || rest.starts_with("ws://localhost:")
        || rest.starts_with("ws://[::1]:"))
    .then(|| rest.to_owned())
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if !self.temporary {
            return;
        }
        // Chrome's helper processes need a moment to let go of the profile.
        for _ in 0..30 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listening_line_gives_a_loopback_address_only() {
        assert_eq!(
            parse_endpoint("DevTools listening on ws://127.0.0.1:41355/devtools/browser/ab-12")
                .as_deref(),
            Some("ws://127.0.0.1:41355/devtools/browser/ab-12")
        );
        assert!(
            parse_endpoint("DevTools listening on ws://10.0.0.5:9222/devtools/browser/x").is_none()
        );
        assert!(parse_endpoint("something else").is_none());
    }

    #[test]
    fn the_browser_presents_itself_as_a_normal_chrome() {
        assert_eq!(
            normal_user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/158.0.0.0 Safari/537.36"),
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
        );
        assert_eq!(
            accept_language(Some("tr_TR.UTF-8")),
            "tr-TR,tr;q=0.9,en;q=0.8"
        );
        assert_eq!(accept_language(Some("en_US.UTF-8")), "en-US,en;q=0.9");
        assert_eq!(accept_language(Some("C")), "en-US,en;q=0.9");
        assert_eq!(accept_language(None), "en-US,en;q=0.9");
        assert!(args(Path::new("/tmp/p"), 1, 1)
            .iter()
            .any(|a| a == "--disable-blink-features=AutomationControlled"));
    }

    #[test]
    fn the_command_line_is_private_and_local() {
        let a = args(Path::new("/tmp/p"), 800, 600);
        for must in [
            "--headless=new",
            "--remote-debugging-address=127.0.0.1",
            "--user-data-dir=/tmp/p",
            "--disable-extensions",
            "--deny-permission-prompts",
        ] {
            assert!(a.iter().any(|x| x == must), "{must}");
        }
        assert!(
            !a.iter().any(|x| x.contains("no-sandbox")),
            "the sandbox stays on"
        );
    }

    #[test]
    fn a_custom_browser_wins_and_must_exist() {
        let dir = std::env::temp_dir().join(format!("tf-chrome-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("chromium");
        std::fs::write(&fake, "").unwrap();
        let path = std::env::join_paths([&dir]).unwrap();
        assert_eq!(find_with(None, Some(&path)), Some(fake.clone()));
        assert_eq!(find_with(Some(fake.clone()), None), Some(fake));
        assert_eq!(find_with(Some(dir.join("missing")), Some(&path)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
