//! `tf web`: a real browser in the terminal. Chrome (or Chromium, Edge, Brave) renders the page, HTML, CSS and
//! JavaScript included, and its screencast is drawn in the pane with the Kitty graphics protocol. Mouse, keyboard and
//! paste go back to the page through the DevTools Protocol.
//!
//! Tabs, bookmarks, copy (OSC 52), downloads (asked first, fetched by `curl`), and a profile that stays between runs
//! (`--private` for a throw-away one).
//!
//! Safety: it asks before it starts (the exact command is shown), uses Chrome's own sandbox, listens only on loopback,
//! saves nothing without a question, denies permission prompts, and only follows http(s) addresses.

mod bookmarks;
mod cdp;
mod chrome;
mod download;
mod input;

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::browse::net;
use crate::play::RawMode;
use cdp::Cdp;
use input::{Input, Key, Mods, Pointer};

const HINT: &str = "Ctrl+L address \u{b7} Ctrl+T/W tab \u{b7} Ctrl+D bookmark \u{b7} Alt+\u{2190}/\u{2192} history \u{b7} F5 reload \u{b7} Ctrl+Q quit";
/// Where the browser starts when no address is given.
const HOME_PAGE: &str = "https://google.com";
/// Cell size assumed until the terminal tells (most terminals answer `CSI 16 t`).
const DEFAULT_CELL: (u32, u32) = (8, 17);
/// The Kitty image id of the page.
const IMAGE_ID: u32 = 4242;
/// Longest the pane goes without drawing a newer frame.
const FRAME_GAP: Duration = Duration::from_millis(33);

enum Msg {
    Cdp(Value),
    CdpClosed,
    Input(Vec<u8>),
    /// The terminal went away (the pane was closed).
    InputClosed,
    /// A download finished (or failed): what to tell the user.
    Download(String),
}

/// Whether a top-level address may be shown: the web, and the empty page.
pub fn allowed_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    // `chrome-error://chromewebdata/` is Chrome's own "this site can't be reached" page.
    u == "about:blank"
        || u == "chrome-error://chromewebdata/"
        || u.starts_with("http://")
        || u.starts_with("https://")
}

/// The CDP events for one key press. Printable keys send text; ctrl and alt combinations are shortcuts without text.
pub fn key_events(key: &Key, mods: Mods) -> Vec<Value> {
    let modifiers = u8::from(mods.alt) | (u8::from(mods.ctrl) << 1) | (u8::from(mods.shift) << 3);
    let special = |name: &str, vk: u32, text: Option<&str>| {
        let mut down = json!({"type": if text.is_some() {"keyDown"} else {"rawKeyDown"}, "key": name,
            "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": modifiers});
        if let Some(t) = text {
            down["text"] = json!(t);
            down["unmodifiedText"] = json!(t);
        }
        vec![
            down,
            json!({"type": "keyUp", "key": name, "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
        ]
    };
    match key {
        Key::Enter => special("Enter", 13, Some("\r")),
        Key::Tab => special("Tab", 9, None),
        Key::Backspace => special("Backspace", 8, None),
        Key::Escape => special("Escape", 27, None),
        Key::Up => special("ArrowUp", 38, None),
        Key::Down => special("ArrowDown", 40, None),
        Key::Left => special("ArrowLeft", 37, None),
        Key::Right => special("ArrowRight", 39, None),
        Key::Home => special("Home", 36, None),
        Key::End => special("End", 35, None),
        Key::PageUp => special("PageUp", 33, None),
        Key::PageDown => special("PageDown", 34, None),
        Key::Delete => special("Delete", 46, None),
        Key::Function(n) if (1..=12).contains(n) => {
            special(&format!("F{n}"), 111 + u32::from(*n), None)
        }
        Key::Function(_) => Vec::new(),
        Key::Char(c) => {
            let vk = match c.to_ascii_uppercase() {
                u @ ('A'..='Z' | '0'..='9') => u as u32,
                ' ' => 32,
                _ => 0,
            };
            let name = c.to_string();
            if mods.ctrl || mods.alt {
                let mut down = json!({"type": "rawKeyDown", "key": name, "windowsVirtualKeyCode": vk,
                    "modifiers": modifiers});
                if mods.ctrl && !mods.alt && c.eq_ignore_ascii_case(&'a') {
                    down["commands"] = json!(["selectAll"]);
                }
                return vec![
                    down,
                    json!({"type": "keyUp", "key": name, "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
                ];
            }
            let text = name.clone();
            vec![
                json!({"type": "keyDown", "key": name, "text": text, "unmodifiedText": text,
                    "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
                json!({"type": "keyUp", "key": name, "windowsVirtualKeyCode": vk, "modifiers": modifiers}),
            ]
        }
    }
}

/// A cell of the terminal to a point in the page, in CSS pixels. The picture fills the cells exactly, so the
/// position inside the area is the same fraction in both, whatever the real cell size is.
pub fn page_point(
    col: u16,
    row: u16,
    cols: u16,
    page_rows: u16,
    view: (u32, u32),
) -> Option<(f64, f64)> {
    // Row 0 is the status line.
    let r = row.checked_sub(1)?;
    if col >= cols || r >= page_rows {
        return None;
    }
    let x = (f64::from(col) + 0.5) / f64::from(cols) * f64::from(view.0);
    let y = (f64::from(r) + 0.5) / f64::from(page_rows) * f64::from(view.1);
    Some((x, y))
}

/// The Kitty escape sequences for one PNG (already base64) drawn over `cols` x `rows` cells, replacing the
/// placement with the same id and leaving the cursor where it is.
pub fn png_frame(b64: &str, cols: u16, rows: u16) -> Option<Vec<u8>> {
    // Chrome's data is base64; anything else would be an escape sequence smuggled into the terminal.
    if b64.is_empty()
        || !b64
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
    let mut out = Vec::with_capacity(b64.len() + chunks.len() * 24 + 64);
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let ctl = if i == 0 {
            format!("a=T,f=100,i={IMAGE_ID},C=1,q=2,c={cols},r={rows},m={more}")
        } else {
            format!("q=2,m={more}")
        };
        out.extend_from_slice(b"\x1b_G");
        out.extend_from_slice(ctl.as_bytes());
        out.push(b';');
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    Some(out)
}

fn cut(s: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut w = 0;
    let mut out = String::new();
    for c in s.chars().filter(|c| !c.is_control()) {
        let cw = c.width().unwrap_or(0);
        if w + cw > width {
            break;
        }
        w += cw;
        out.push(c);
    }
    out
}

/// One open page.
struct Tab {
    target: String,
    session: String,
    title: String,
    title_from_page: bool,
    url: String,
    loading: bool,
    frame: Option<String>,
    /// The id Chrome gave the last frame. It is acknowledged only once the frame is drawn, so Chrome makes pictures
    /// no faster than they are shown (every frame costs it a PNG encode and costs us a base64 parse).
    unacked: Option<i64>,
}

impl Tab {
    fn new(target: String, session: String) -> Self {
        Self {
            target,
            session,
            title: String::new(),
            title_from_page: false,
            url: String::new(),
            loading: false,
            frame: None,
            unacked: None,
        }
    }
}

#[derive(Debug)]
enum Pending {
    History(i32),
    Title(String),
    Copy,
    /// A tab was created: attach to it. `prompt` opens the address bar in it.
    NewTarget {
        prompt: bool,
    },
    Attach {
        target: String,
        prompt: bool,
    },
    Cookies {
        url: String,
        name: String,
    },
}

/// The address bar: what is typed and which suggestion is chosen.
#[derive(Default)]
struct Prompt {
    text: String,
    sel: Option<usize>,
}

/// A question with a yes or no answer, shown in the bottom line.
enum Question {
    Download { url: String, name: String },
}

struct App {
    cdp: Cdp,
    tabs: Vec<Tab>,
    active: usize,
    cols: u16,
    rows: u16,
    cell: (u32, u32),
    note: Option<(String, Instant)>,
    frame_dirty: bool,
    last_draw: Instant,
    status_dirty: bool,
    prompt: Option<Prompt>,
    question: Option<Question>,
    pending: HashMap<u64, Pending>,
    attaching: HashSet<String>,
    last_click: Option<(Instant, u16, u16, u32)>,
    buttons: u8,
    pending_move: Option<(f64, f64, Instant)>,
    last_move: Instant,
    user_agent: Option<(String, String)>,
    history: Vec<String>,
    bookmarks: Vec<String>,
    bookmark_file: Option<std::path::PathBuf>,
    /// Bytes for the terminal that are not drawing (a copy to the clipboard), sent at the next draw.
    out_extra: Vec<u8>,
    sink: mpsc::Sender<Msg>,
}

impl App {
    fn page_rows(&self) -> u16 {
        self.rows.saturating_sub(2).max(1)
    }

    fn view(&self) -> (u32, u32) {
        (
            u32::from(self.cols) * self.cell.0,
            u32::from(self.page_rows()) * self.cell.1,
        )
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// A command for the tab being shown.
    fn page(&self, method: &str, params: Value) -> u64 {
        self.cdp.send(method, params, Some(&self.tab().session))
    }

    fn page_in(&self, session: &str, method: &str, params: Value) -> u64 {
        self.cdp.send(method, params, Some(session))
    }

    /// Tell Chrome a frame was taken care of, so it may send the next one.
    fn ack_frame(&self, session: &str, ack: Option<i64>) {
        if let Some(ack) = ack {
            self.page_in(
                session,
                "Page.screencastFrameAck",
                json!({"sessionId": ack}),
            );
        }
    }

    /// The shown tab's picture was drawn (or could not be): Chrome may make the next one.
    fn ack_drawn_frame(&mut self) {
        let Some(t) = self.tabs.get_mut(self.active) else {
            return;
        };
        let (session, ack) = (t.session.clone(), t.unacked.take());
        self.ack_frame(&session, ack);
    }

    fn set_note(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
        self.status_dirty = true;
    }

    fn index_of_session(&self, session: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.session == session)
    }

    /// Size, language and the like for a page that was just attached.
    fn setup_tab(&mut self, session: &str) {
        self.page_in(session, "Page.enable", json!({}));
        if let Some((ua, lang)) = self.user_agent.clone() {
            self.page_in(
                session,
                "Network.setUserAgentOverride",
                json!({"userAgent": ua, "acceptLanguage": lang}),
            );
        }
        let (w, h) = self.view();
        self.page_in(
            session,
            "Emulation.setDeviceMetricsOverride",
            json!({"width": w, "height": h, "deviceScaleFactor": 1, "mobile": false}),
        );
    }

    fn start_screencast(&mut self) {
        // A new screencast numbers its frames afresh: an id from the old one must not be acknowledged.
        for t in &mut self.tabs {
            t.unacked = None;
        }
        let (w, h) = self.view();
        self.page(
            "Page.startScreencast",
            json!({"format": "png", "maxWidth": w, "maxHeight": h, "everyNthFrame": 2}),
        );
    }

    /// The pane changed size: every page gets the new size, the shown one starts its picture again.
    fn apply_size(&mut self) {
        let (w, h) = self.view();
        for t in &self.tabs {
            self.page_in(
                &t.session,
                "Emulation.setDeviceMetricsOverride",
                json!({"width": w, "height": h, "deviceScaleFactor": 1, "mobile": false}),
            );
        }
        self.page("Page.stopScreencast", json!({}));
        self.start_screencast();
    }

    /// Show tab `i`: the old one stops sending pictures, the new one starts.
    fn activate(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i != self.active {
            self.page("Page.stopScreencast", json!({}));
        }
        self.active = i;
        self.page("Page.bringToFront", json!({}));
        self.start_screencast();
        self.frame_dirty = true;
        self.status_dirty = true;
    }

    /// Open the page of a tab that was just attached.
    fn add_tab(&mut self, target: String, session: String, prompt: bool) {
        self.attaching.remove(&target);
        if self.tabs.iter().any(|t| t.target == target) {
            return;
        }
        self.setup_tab(&session);
        self.tabs.push(Tab::new(target, session));
        let last = self.tabs.len() - 1;
        self.activate(last);
        if prompt {
            self.prompt = Some(Prompt::default());
        }
    }

    fn new_tab(&mut self) {
        if self.tabs.len() >= 20 {
            self.set_note("20 tabs is the limit");
            return;
        }
        let id = self
            .cdp
            .send("Target.createTarget", json!({"url": "about:blank"}), None);
        self.pending.insert(id, Pending::NewTarget { prompt: true });
    }

    /// Close the shown tab. Returns true when it was the last one.
    fn close_tab(&mut self) -> bool {
        if self.tabs.len() == 1 {
            return true;
        }
        let tab = self.tabs.remove(self.active);
        self.cdp
            .send("Target.closeTarget", json!({"targetId": tab.target}), None);
        self.active = self.active.min(self.tabs.len() - 1);
        self.start_screencast();
        self.page("Page.bringToFront", json!({}));
        self.frame_dirty = true;
        self.status_dirty = true;
        false
    }

    fn navigate(&mut self, text: &str) {
        let target = net::parse_input(text).unwrap_or_else(|| net::search_url(text));
        self.page("Page.navigate", json!({"url": target.as_str()}));
        self.set_note(format!("opening {}", cut(target.as_str(), 60)));
    }

    fn suggestions(&self) -> Vec<String> {
        match &self.prompt {
            Some(p) => bookmarks::suggestions(&p.text, &self.bookmarks, &self.history),
            None => Vec::new(),
        }
    }

    fn on_reply(&mut self, id: u64, v: &Value) {
        let Some(kind) = self.pending.remove(&id) else {
            return;
        };
        if v.get("error").is_some() && !matches!(kind, Pending::Title(_) | Pending::Copy) {
            self.set_note("the browser could not do that");
            return;
        }
        let result = v.get("result");
        match kind {
            Pending::History(dir) => self.step_history(result, dir),
            Pending::Title(session) => {
                // Chrome announces the address as the title until the page's own `<title>` is known.
                if let (Some(i), Some(t)) = (
                    self.index_of_session(&session),
                    v["result"]["result"]["value"]
                        .as_str()
                        .filter(|t| !t.trim().is_empty()),
                ) {
                    self.tabs[i].title = t.to_owned();
                    self.tabs[i].title_from_page = true;
                }
            }
            Pending::Copy => {
                let text = v["result"]["result"]["value"].as_str().unwrap_or("");
                if text.is_empty() {
                    self.set_note("nothing is selected");
                } else {
                    let text: String = text.chars().take(1 << 20).collect();
                    use base64::Engine;
                    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
                    self.out_extra
                        .extend_from_slice(format!("\x1b]52;c;{b64}\x1b\\").as_bytes());
                    self.set_note(format!(
                        "copied {} characters (the terminal may ask first)",
                        text.chars().count()
                    ));
                }
            }
            Pending::NewTarget { prompt } => {
                if let Some(target) = result
                    .and_then(|r| r.get("targetId"))
                    .and_then(Value::as_str)
                {
                    self.attach(target, prompt);
                }
            }
            Pending::Attach { target, prompt } => {
                if let Some(session) = result
                    .and_then(|r| r.get("sessionId"))
                    .and_then(Value::as_str)
                {
                    self.add_tab(target, session.to_owned(), prompt);
                }
            }
            Pending::Cookies { url, name } => {
                let cookie = result
                    .and_then(|r| r.get("cookies"))
                    .and_then(Value::as_array)
                    .map(|c| {
                        c.iter()
                            .filter_map(|c| {
                                Some(format!(
                                    "{}={}",
                                    c.get("name")?.as_str()?,
                                    c.get("value")?.as_str()?
                                ))
                            })
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .filter(|c| !c.is_empty());
                self.start_download(&url, &name, cookie);
            }
        }
    }

    fn attach(&mut self, target: &str, prompt: bool) {
        if !self.attaching.insert(target.to_owned()) {
            return;
        }
        let id = self.cdp.send(
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
            None,
        );
        self.pending.insert(
            id,
            Pending::Attach {
                target: target.to_owned(),
                prompt,
            },
        );
    }

    fn on_cdp(&mut self, v: &Value) {
        if let Some(id) = v.get("id").and_then(Value::as_u64) {
            self.on_reply(id, v);
            return;
        }
        let Some(method) = v.get("method").and_then(Value::as_str) else {
            return;
        };
        let p = v.get("params").cloned().unwrap_or(Value::Null);
        let session = v.get("sessionId").and_then(Value::as_str).unwrap_or("");
        let tab = self.index_of_session(session);
        match method {
            "Page.screencastFrame" => {
                let ack = p.get("sessionId").and_then(Value::as_i64);
                match (tab, p.get("data").and_then(Value::as_str)) {
                    (Some(i), Some(data)) if i == self.active => {
                        self.tabs[i].frame = Some(data.to_owned());
                        self.tabs[i].unacked = ack;
                        self.frame_dirty = true;
                    }
                    (Some(i), Some(data)) => {
                        self.tabs[i].frame = Some(data.to_owned());
                        self.ack_frame(session, ack);
                    }
                    _ => self.ack_frame(session, ack),
                }
            }
            "Target.targetInfoChanged" => {
                let info = &p["targetInfo"];
                let id = info.get("targetId").and_then(Value::as_str).unwrap_or("");
                if let Some(t) = self.tabs.iter_mut().find(|t| t.target == id) {
                    if let Some(u) = info.get("url").and_then(Value::as_str) {
                        if t.url != u {
                            t.title_from_page = false;
                            let web = matches!(u.split("://").next(), Some("http" | "https"));
                            if web && self.history.last().map(String::as_str) != Some(u) {
                                self.history.push(u.to_owned());
                                if self.history.len() > 200 {
                                    self.history.remove(0);
                                }
                            }
                        }
                        t.url = u.to_owned();
                    }
                    // The announced title is only the address until the page's own title is read.
                    if let Some(title) = info
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|_| !t.title_from_page)
                    {
                        t.title = title.to_owned();
                    }
                }
            }
            // A page opened by another page (a link with target=_blank, window.open) becomes a tab.
            "Target.targetCreated" => {
                let info = &p["targetInfo"];
                if info.get("type").and_then(Value::as_str) == Some("page")
                    && info.get("openerId").is_some()
                {
                    if let Some(t) = info.get("targetId").and_then(Value::as_str) {
                        if self.tabs.len() < 20 {
                            self.attach(t, false);
                        }
                    }
                }
            }
            "Target.targetDestroyed" => {
                // The page closed itself (`window.close()`).
                if let Some(id) = p.get("targetId").and_then(Value::as_str) {
                    if let Some(i) = self.tabs.iter().position(|t| t.target == id) {
                        if self.tabs.len() > 1 {
                            self.tabs.remove(i);
                            if self.active >= self.tabs.len() || i < self.active {
                                self.active =
                                    self.active.saturating_sub(1).min(self.tabs.len() - 1);
                            }
                            self.start_screencast();
                            self.frame_dirty = true;
                        }
                    }
                }
            }
            "Page.frameStartedLoading" => {
                if let Some(i) = tab {
                    self.tabs[i].loading = true;
                }
            }
            "Page.frameStoppedLoading" | "Page.loadEventFired" => {
                if let Some(i) = tab {
                    self.tabs[i].loading = false;
                    let id = self.page_in(
                        session,
                        "Runtime.evaluate",
                        json!({"expression": "document.title", "returnByValue": true}),
                    );
                    self.pending.insert(id, Pending::Title(session.to_owned()));
                }
            }
            "Page.frameNavigated" => {
                let frame = &p["frame"];
                // Only the top frame decides what the pane shows.
                if frame.get("parentId").is_none() {
                    if let Some(u) = frame.get("url").and_then(Value::as_str) {
                        if !allowed_url(u) {
                            self.page_in(session, "Page.navigate", json!({"url": "about:blank"}));
                            self.set_note(format!("blocked: {} is not a web address", cut(u, 40)));
                        }
                    }
                }
            }
            "Page.javascriptDialogOpening" => {
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("alert");
                let text = p.get("message").and_then(Value::as_str).unwrap_or("");
                // alert and "leave this page?" are accepted; questions are answered "no" (nothing can be typed here).
                let accept = matches!(kind, "alert" | "beforeunload");
                self.page_in(
                    session,
                    "Page.handleJavaScriptDialog",
                    json!({"accept": accept}),
                );
                self.set_note(format!("page says: {}", cut(text, 70)));
            }
            "Browser.downloadWillBegin" => {
                let url = p
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let name = download::safe_name(
                    p.get("suggestedFilename")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                );
                if self.question.is_none() {
                    self.question = Some(Question::Download { url, name });
                    self.status_dirty = true;
                }
            }
            "Inspector.targetCrashed" => {
                self.set_note("the page crashed; press F5 to load it again")
            }
            _ => {}
        }
    }

    fn step_history(&mut self, result: Option<&Value>, dir: i32) {
        let Some(r) = result else { return };
        let current = r.get("currentIndex").and_then(Value::as_i64).unwrap_or(0);
        let Some(entries) = r.get("entries").and_then(Value::as_array) else {
            return;
        };
        let want = current + i64::from(dir);
        match usize::try_from(want).ok().and_then(|i| entries.get(i)) {
            Some(e) => {
                if let Some(id) = e.get("id").and_then(Value::as_i64) {
                    self.page("Page.navigateToHistoryEntry", json!({"entryId": id}));
                }
            }
            None => self.set_note(if dir < 0 {
                "nothing before this page"
            } else {
                "nothing after this page"
            }),
        }
    }

    /// The user said yes to a download: fetch the cookies for the address, then the file.
    fn confirm_download(&mut self, url: String, name: String) {
        let id = self.page("Network.getCookies", json!({"urls": [url]}));
        self.set_note(format!("starting {name}"));
        self.pending.insert(id, Pending::Cookies { url, name });
    }

    fn start_download(&mut self, url: &str, name: &str, cookie: Option<String>) {
        let Ok(parsed) = url::Url::parse(url) else {
            self.set_note("that download has no address this browser can fetch");
            return;
        };
        let Some(dir) = download::downloads_dir() else {
            self.set_note("no downloads folder found");
            return;
        };
        let name = name.to_owned();
        let sink = self.sink.clone();
        self.set_note(format!("downloading {name} ..."));
        std::thread::spawn(move || {
            let result = (|| {
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("cannot use {}: {e}", dir.display()))?;
                let dest = download::unique_path(&dir, &name);
                let size = net::download(&parsed, &dest, cookie.as_deref(), download::MAX_SIZE)?;
                let sum = download::sha256_file(&dest).map_err(|e| e.to_string())?;
                Ok::<String, String>(format!(
                    "saved {} ({}), sha256 {}",
                    dest.display(),
                    download::human(size),
                    &sum[..16]
                ))
            })();
            let _ = sink.send(Msg::Download(
                result.unwrap_or_else(|e| format!("download failed: {e}")),
            ));
        });
    }

    fn mouse(&mut self, what: Pointer, col: u16, row: u16, mods: Mods) {
        let Some((x, y)) = page_point(col, row, self.cols, self.page_rows(), self.view()) else {
            return;
        };
        let modifiers =
            u8::from(mods.alt) | (u8::from(mods.ctrl) << 1) | (u8::from(mods.shift) << 3);
        let name = |b: u8| match b {
            1 => "middle",
            2 => "right",
            _ => "left",
        };
        match what {
            Pointer::Press(b) => {
                let now = Instant::now();
                let clicks = match self.last_click {
                    Some((t, c, r, n))
                        if c == col
                            && r == row
                            && now.duration_since(t) < Duration::from_millis(450) =>
                    {
                        n + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((now, col, row, clicks.min(3)));
                self.buttons |= 1 << b.min(2);
                self.page(
                    "Input.dispatchMouseEvent",
                    json!({"type": "mousePressed", "x": x, "y": y, "button": name(b), "clickCount": clicks.min(3), "modifiers": modifiers}),
                );
            }
            Pointer::Release(b) => {
                let clicks = self.last_click.map_or(1, |c| c.3);
                self.buttons &= !(1 << b.min(2));
                self.page(
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseReleased", "x": x, "y": y, "button": name(b), "clickCount": clicks, "modifiers": modifiers}),
                );
            }
            Pointer::Move | Pointer::Drag(_) => {
                // Moves are many: only the newest is kept and sent at a steady pace.
                self.pending_move = Some((x, y, Instant::now()));
            }
            Pointer::WheelUp | Pointer::WheelDown => {
                let step = f64::from(self.cell.1) * 3.0;
                self.page(
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": if what == Pointer::WheelUp { -step } else { step }, "modifiers": modifiers}),
                );
            }
        }
    }

    fn flush_move(&mut self) {
        if self.last_move.elapsed() < Duration::from_millis(25) {
            return;
        }
        if let Some((x, y, _)) = self.pending_move.take() {
            let held = if self.buttons & 1 != 0 {
                "left"
            } else if self.buttons & 4 != 0 {
                "right"
            } else {
                "none"
            };
            self.page(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x, "y": y, "button": held, "buttons": self.buttons & 7}),
            );
            self.last_move = Instant::now();
        }
    }

    /// One input event. Returns true to quit.
    fn on_input(&mut self, input: Input) -> bool {
        match input {
            Input::CellSize(w, h) => {
                let (w, h) = (w.clamp(4, 64), h.clamp(8, 128));
                if (w, h) != self.cell {
                    self.cell = (w, h);
                    self.apply_size();
                }
            }
            Input::Mouse {
                what,
                col,
                row,
                mods,
            } => {
                if self.prompt.is_none() && self.question.is_none() {
                    self.mouse(what, col, row, mods);
                }
            }
            Input::Paste(text) => {
                if let Some(p) = self.prompt.as_mut() {
                    p.text.push_str(text.lines().next().unwrap_or(""));
                    p.sel = None;
                } else if self.question.is_none() {
                    self.page("Input.insertText", json!({"text": text}));
                }
            }
            Input::Key(key, mods) => return self.on_key(&key, mods),
        }
        false
    }

    fn on_key(&mut self, key: &Key, mods: Mods) -> bool {
        // A question takes the next key: `y` is yes, anything else is no.
        if let Some(q) = self.question.take() {
            match (q, key) {
                (Question::Download { url, name }, Key::Char('y' | 'Y')) => {
                    self.confirm_download(url, name)
                }
                (Question::Download { .. }, _) => self.set_note("download cancelled"),
            }
            self.status_dirty = true;
            return false;
        }
        if self.prompt.is_some() {
            return self.on_prompt_key(key, mods);
        }
        let ctrl = mods.ctrl && !mods.alt;
        match key {
            Key::Char('q') if ctrl => return true,
            Key::Char('l') if ctrl => self.prompt = Some(Prompt::default()),
            Key::Char('t') if ctrl => self.new_tab(),
            Key::Char('w') if ctrl => return self.close_tab(),
            Key::Char('r') if ctrl => {
                self.page("Page.reload", json!({}));
            }
            Key::Function(5) => {
                self.page("Page.reload", json!({}));
            }
            Key::Char('d') if ctrl => self.bookmark_current(),
            Key::Char('c') if ctrl => {
                let id = self.page(
                    "Runtime.evaluate",
                    json!({"expression": "window.getSelection().toString()", "returnByValue": true}),
                );
                self.pending.insert(id, Pending::Copy);
            }
            Key::PageUp if ctrl => {
                let n = self.tabs.len();
                self.activate((self.active + n - 1) % n);
            }
            Key::PageDown if ctrl => {
                let n = self.tabs.len();
                self.activate((self.active + 1) % n);
            }
            Key::Left | Key::Right if mods.alt => {
                let dir = if *key == Key::Left { -1 } else { 1 };
                let id = self.page("Page.getNavigationHistory", json!({}));
                self.pending.insert(id, Pending::History(dir));
            }
            _ => {
                for ev in key_events(key, mods) {
                    self.page("Input.dispatchKeyEvent", ev);
                }
            }
        }
        false
    }

    fn on_prompt_key(&mut self, key: &Key, mods: Mods) -> bool {
        let suggestions = self.suggestions();
        let Some(p) = self.prompt.as_mut() else {
            return false;
        };
        match key {
            Key::Escape => self.prompt = None,
            Key::Enter => {
                let chosen = p.sel.and_then(|i| suggestions.get(i).cloned());
                let text = chosen.unwrap_or_else(|| p.text.trim().to_owned());
                self.prompt = None;
                if !text.is_empty() {
                    self.navigate(&text);
                }
            }
            Key::Backspace => {
                p.text.pop();
                p.sel = None;
            }
            Key::Char('u') if mods.ctrl => {
                p.text.clear();
                p.sel = None;
            }
            // Down, Tab and Up walk through the suggestions.
            Key::Down | Key::Tab => {
                if !suggestions.is_empty() {
                    p.sel = Some(p.sel.map_or(0, |i| (i + 1) % suggestions.len()));
                }
            }
            Key::Up => {
                if !suggestions.is_empty() {
                    p.sel = Some(p.sel.map_or(suggestions.len() - 1, |i| {
                        (i + suggestions.len() - 1) % suggestions.len()
                    }));
                }
            }
            Key::Char(c) if !mods.ctrl && !mods.alt => {
                p.text.push(*c);
                p.sel = None;
            }
            _ => {}
        }
        false
    }

    fn bookmark_current(&mut self) {
        let url = self.tab().url.clone();
        let Some(file) = self.bookmark_file.clone() else {
            self.set_note("no configuration folder to keep bookmarks in");
            return;
        };
        match bookmarks::add(&file, &url) {
            Ok(true) => {
                self.bookmarks = bookmarks::load(&file);
                self.set_note(format!(
                    "bookmarked ({} saved); Ctrl+L then Down finds them",
                    self.bookmarks.len()
                ));
            }
            Ok(false) => self.set_note("already bookmarked"),
            Err(e) => self.set_note(e),
        }
    }

    fn draw(&mut self, out: &mut impl Write, force: bool) {
        use unicode_width::UnicodeWidthStr;
        let width = usize::from(self.cols);
        // Top line: title and address, or the tabs when there are several.
        let status = if self.tabs.len() == 1 {
            let t = self.tab();
            let mark = if t.loading { "\u{25cc} " } else { "" };
            let title = if t.title.is_empty() {
                "(loading)"
            } else {
                &t.title
            };
            let left = format!(" {mark}{title}");
            let mut s = cut(&left, width / 2);
            let room = width.saturating_sub(s.width());
            s.push_str(&cut(&format!("  {}", t.url), room));
            let pad = width.saturating_sub(s.width());
            format!("{s}{}", " ".repeat(pad))
        } else {
            let each = (width / self.tabs.len()).clamp(8, 28);
            let mut s = String::new();
            for (i, t) in self.tabs.iter().enumerate() {
                let title = if t.title.is_empty() {
                    "(loading)"
                } else {
                    &t.title
                };
                let label = cut(
                    &format!(
                        " {}{} {title}",
                        if t.loading { "\u{25cc}" } else { "" },
                        i + 1
                    ),
                    each - 1,
                );
                let pad = each.saturating_sub(label.width());
                if i == self.active {
                    s.push_str(&format!("\x1b[1;4m{label}{}\x1b[22;24m", " ".repeat(pad)));
                } else {
                    s.push_str(&format!("{label}{}", " ".repeat(pad)));
                }
            }
            let used = each * self.tabs.len();
            format!("{s}{}", " ".repeat(width.saturating_sub(used)))
        };
        let _ = write!(out, "\x1b[1;1H\x1b[7m{status}\x1b[0m");
        // Page.
        // A status redraw does not carry a new picture along unless the pace allows one.
        if force || (self.frame_dirty && self.last_draw.elapsed() >= FRAME_GAP) {
            if let Some(png) = self
                .tab()
                .frame
                .as_deref()
                .and_then(|f| png_frame(f, self.cols, self.page_rows()))
            {
                let _ = write!(out, "\x1b[2;1H");
                let _ = out.write_all(&png);
            }
            self.frame_dirty = false;
            self.last_draw = Instant::now();
            self.ack_drawn_frame();
        }
        // Bottom line: a question, the address being typed, a note, the address (with several tabs), or the hints.
        let line = if let Some(Question::Download { name, url }) = &self.question {
            let host = url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default();
            format!(" Download {name} from {host}?  y = yes, any other key = no")
        } else if let Some(p) = &self.prompt {
            let sugg = self.suggestions();
            match p.sel.and_then(|i| sugg.get(i).map(|s| (i, s))) {
                Some((i, s)) => format!(
                    " go to: {}\u{258f}  \u{2193} {}/{} {s}",
                    p.text,
                    i + 1,
                    sugg.len()
                ),
                None if !sugg.is_empty() => format!(
                    " go to: {}\u{258f}  \u{2193} {} suggestions",
                    p.text,
                    sugg.len()
                ),
                None => format!(" go to: {}\u{258f}", p.text),
            }
        } else if let Some((n, _)) = self
            .note
            .as_ref()
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(5))
        {
            format!(" {n}")
        } else if self.tabs.len() > 1 {
            format!(" {}", self.tab().url)
        } else {
            format!(" {HINT}")
        };
        let body = cut(&line, width);
        let pad = width.saturating_sub(body.width());
        let _ = write!(
            out,
            "\x1b[{};1H\x1b[2m{body}{}\x1b[0m",
            self.rows,
            " ".repeat(pad)
        );
        if !self.out_extra.is_empty() {
            let _ = out.write_all(&std::mem::take(&mut self.out_extra));
        }
        let _ = out.flush();
    }
}

/// Puts the terminal in its browsing state and puts it back, whatever way `run` ends.
struct Screen;

impl Screen {
    fn enter() -> Self {
        let mut o = std::io::stdout().lock();
        // Alternate screen, no cursor, all mouse moves (SGR), bracketed paste, then ask the cell size.
        let _ = write!(
            o,
            "\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1006h\x1b[?2004h\x1b[2J\x1b[16t"
        );
        let _ = o.flush();
        Self
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut o = std::io::stdout().lock();
        let _ = write!(
            o,
            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b[?2004l\x1b[?1006l\x1b[?1003l\x1b[?25h\x1b[?1049l"
        );
        let _ = o.flush();
    }
}

fn consent_file() -> Option<std::path::PathBuf> {
    mahzenterm_platform::config_dir().map(|d| d.join("web-consent"))
}

/// Where the browser's data stays between runs.
fn profile_dir() -> Option<std::path::PathBuf> {
    mahzenterm_platform::config_dir().map(|d| d.join("web-profile"))
}

/// Show what will run and ask once. `a` remembers the answer.
fn confirm(program: &std::path::Path, yes: bool, profile: &chrome::Profile) -> Result<(), String> {
    if yes || consent_file().is_some_and(|f| f.is_file()) {
        return Ok(());
    }
    let shown = match profile {
        chrome::Profile::Persistent(p) => p.clone(),
        chrome::Profile::Temporary => std::path::PathBuf::from("<private temporary profile>"),
    };
    println!("tf web starts a real browser to show pages with their HTML, CSS and JavaScript:");
    println!(
        "  {} {}",
        program.display(),
        chrome::args(&shown, 0, 0).join(" ")
    );
    match profile {
        chrome::Profile::Persistent(p) => println!(
            "Cookies and logins stay in {} (only you can read it); `--private` uses a throw-away profile instead.",
            p.display()
        ),
        chrome::Profile::Temporary => println!("Nothing is kept afterwards."),
    }
    println!("Pages you open can run scripts and reach any address your machine can. Downloads always ask first.");
    print!("Start it? [y]es once / [a]lways / [N]o ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        "a" | "always" => {
            if let Some(f) = consent_file() {
                let _ = f.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(&f, "tf web may start the browser\n");
            }
            Ok(())
        }
        _ => Err("cancelled".into()),
    }
}

fn dims() -> (u16, u16) {
    terminal_size::terminal_size()
        .map_or((100, 30), |(w, h)| (w.0.clamp(20, 400), h.0.clamp(6, 200)))
}

/// Wait for the answer to request `id` during setup; other messages are kept for later.
fn wait_reply(
    rx: &mpsc::Receiver<Msg>,
    id: u64,
    backlog: &mut Vec<Value>,
) -> Result<Value, String> {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.max(Duration::from_millis(1))) {
            Ok(Msg::Cdp(v)) => {
                if v.get("id").and_then(Value::as_u64) == Some(id) {
                    if let Some(e) = v.get("error") {
                        let m = e
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("the browser said no");
                        return Err(m.to_owned());
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                backlog.push(v);
            }
            Ok(Msg::CdpClosed) => return Err("the browser closed the connection".into()),
            Ok(Msg::Input(_) | Msg::InputClosed | Msg::Download(_)) => {}
            Err(_) => return Err("the browser did not answer in time".into()),
        }
    }
}

struct Args {
    yes: bool,
    fallback: bool,
    private: bool,
    start: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        yes: false,
        fallback: false,
        private: false,
        start: None,
    };
    let mut words = Vec::new();
    for x in args {
        match x.as_str() {
            "--yes" | "-y" => a.yes = true,
            "--fallback" => a.fallback = true,
            "--private" => a.private = true,
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            w => words.push(w),
        }
    }
    if !words.is_empty() {
        a.start = Some(words.join(" "));
    }
    Ok(a)
}

/// Start the browser with the profile asked for; when a kept profile cannot be used (another browser has it open),
/// a throw-away one is used and the second value says so.
fn start_chrome(
    program: &std::path::Path,
    w: u32,
    h: u32,
    private: bool,
) -> Result<(chrome::Chrome, Option<String>), String> {
    if !private {
        if let Some(dir) = profile_dir() {
            match chrome::Chrome::start(program, w, h, &chrome::Profile::Persistent(dir)) {
                Ok(c) => return Ok((c, None)),
                Err(_) => {
                    let c = chrome::Chrome::start(program, w, h, &chrome::Profile::Temporary)?;
                    return Ok((c, Some("your saved profile is in use by another browser: this window is private".into())));
                }
            }
        }
    }
    Ok((
        chrome::Chrome::start(program, w, h, &chrome::Profile::Temporary)?,
        None,
    ))
}

/// The entry point of `tf web`.
pub fn run(args: &[String]) -> Result<(), String> {
    let a = parse_args(args)?;
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return Err("web draws into a terminal".into());
    }
    let fall_back = |why: &str, start: Option<String>| {
        eprintln!("tf: {why}; opening the text browser instead");
        let rest: Vec<String> = start.into_iter().collect();
        crate::browse::run(&rest)
    };
    let Some(program) = chrome::find() else {
        let why = "no Chrome, Chromium, Edge or Brave found (set MAHZENTERM_CHROME to its path)";
        if a.fallback {
            return fall_back(why, a.start);
        }
        return Err(why.into());
    };
    // The page is read key by key: `stty` on Unix terminals, the console mode on Windows.
    if !RawMode::available() {
        let why = "this terminal cannot be switched to key-by-key input (`stty` is missing); the real browser needs it";
        if a.fallback {
            return fall_back(why, a.start);
        }
        return Err(why.into());
    }
    let kind = if a.private || profile_dir().is_none() {
        chrome::Profile::Temporary
    } else {
        chrome::Profile::Persistent(profile_dir().unwrap_or_default())
    };
    confirm(&program, a.yes, &kind)?;
    let (cols, rows) = dims();
    let cell = DEFAULT_CELL;
    let (vw, vh) = (
        u32::from(cols) * cell.0,
        u32::from(rows.saturating_sub(2).max(1)) * cell.1,
    );
    println!("starting the browser...");
    let (chrome, profile_note) = start_chrome(&program, vw, vh, a.private)?;
    let (tx, rx) = mpsc::channel::<Msg>();
    let cdp = Cdp::connect(&chrome.endpoint, tx.clone(), |v| match v {
        Some(v) => Msg::Cdp(v),
        None => Msg::CdpClosed,
    })?;
    let mut backlog = Vec::new();
    // The browser's first page: a tab of its own that we open and drive.
    let id = cdp.send("Target.createTarget", json!({"url": "about:blank"}), None);
    let target = wait_reply(&rx, id, &mut backlog)?
        .get("targetId")
        .and_then(Value::as_str)
        .ok_or("the browser opened no page")?
        .to_owned();
    let id = cdp.send(
        "Target.attachToTarget",
        json!({"targetId": target, "flatten": true}),
        None,
    );
    let session = wait_reply(&rx, id, &mut backlog)?
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or("the browser gave no page session")?
        .to_owned();
    cdp.send("Target.setDiscoverTargets", json!({"discover": true}), None);
    // Downloads are refused by the browser and offered to the user instead.
    cdp.send(
        "Browser.setDownloadBehavior",
        json!({"behavior": "deny", "eventsEnabled": true}),
        None,
    );
    // Not "HeadlessChrome": sites take that for a robot (Google's CAPTCHA never accepts it).
    let id = cdp.send("Browser.getVersion", json!({}), None);
    let user_agent = wait_reply(&rx, id, &mut backlog)
        .ok()
        .and_then(|v| {
            v.get("userAgent")
                .and_then(Value::as_str)
                .map(chrome::normal_user_agent)
        })
        .map(|ua| {
            let lang = chrome::accept_language(
                std::env::var("LC_ALL")
                    .ok()
                    .filter(|v| !v.is_empty())
                    .or_else(|| std::env::var("LANG").ok())
                    .as_deref(),
            );
            (ua, lang)
        });
    let bookmark_file = bookmarks::file();
    let mut app = App {
        cdp,
        tabs: vec![Tab::new(target, session.clone())],
        active: 0,
        cols,
        rows,
        cell,
        note: profile_note.map(|n| (n, Instant::now())),
        frame_dirty: false,
        last_draw: Instant::now(),
        status_dirty: true,
        prompt: None,
        question: None,
        pending: HashMap::new(),
        attaching: HashSet::new(),
        last_click: None,
        buttons: 0,
        pending_move: None,
        last_move: Instant::now(),
        user_agent,
        history: Vec::new(),
        bookmarks: bookmark_file
            .as_deref()
            .map(bookmarks::load)
            .unwrap_or_default(),
        bookmark_file,
        out_extra: Vec::new(),
        sink: tx.clone(),
    };
    app.setup_tab(&session);
    app.start_screencast();
    // Without an address the browser opens its home page.
    app.navigate(a.start.as_deref().unwrap_or(HOME_PAGE));
    // SIGHUP (the pane closed) and SIGTERM end the loop below, so the browser is stopped and its profile closed.
    let stop = mahzenterm_platform::termination_flag();
    // `-ixon`: Ctrl+Q must reach us, not the terminal's flow control; `-isig`: Ctrl+C is a key too.
    let _raw = RawMode::enter_with(&["-ixon", "-isig"]);
    let _screen = Screen::enter();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut b = [0u8; 4096];
        while let Ok(n) = stdin.read(&mut b) {
            if n == 0 {
                if mahzenterm_platform::console::empty_read_is_end() {
                    break;
                }
                continue;
            }
            if tx.send(Msg::Input(b[..n].to_vec())).is_err() {
                break;
            }
        }
        let _ = tx.send(Msg::InputClosed);
    });
    let mut out = std::io::stdout().lock();
    let mut buf: Vec<u8> = Vec::new();
    let mut size = (cols, rows);
    for v in backlog {
        app.on_cdp(&v);
    }
    app.draw(&mut out, true);
    loop {
        let quit = match rx.recv_timeout(Duration::from_millis(30)) {
            Ok(Msg::Cdp(v)) => {
                app.on_cdp(&v);
                app.status_dirty = true;
                false
            }
            Ok(Msg::InputClosed) => true,
            Ok(Msg::CdpClosed) => {
                app.set_note("the browser closed");
                app.draw(&mut out, false);
                std::thread::sleep(Duration::from_millis(800));
                true
            }
            Ok(Msg::Download(text)) => {
                app.set_note(text);
                false
            }
            Ok(Msg::Input(bytes)) => {
                buf.extend_from_slice(&bytes);
                // More bytes may already be on their way (a long paste): do not read ESC as the Escape key yet.
                let events = input::parse(&mut buf, false);
                app.status_dirty = true;
                events.into_iter().any(|e| app.on_input(e))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Quiet: a lone ESC left in the buffer is the Escape key.
                let events = input::parse(&mut buf, true);
                app.status_dirty |= !events.is_empty();
                events.into_iter().any(|e| app.on_input(e))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => true,
        };
        if quit || stop.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        app.flush_move();
        let now = dims();
        if now != size {
            size = now;
            (app.cols, app.rows) = now;
            app.apply_size();
            let _ = write!(out, "\x1b[2J");
            for t in &mut app.tabs {
                t.frame = None;
            }
            app.status_dirty = true;
        }
        // A note fades after a few seconds.
        if app
            .note
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(5))
        {
            app.note = None;
            app.status_dirty = true;
        }
        // Nothing is drawn while nothing changed; a newer frame goes out at most every FRAME_GAP.
        let due = app.frame_dirty && app.last_draw.elapsed() >= FRAME_GAP;
        if due || app.status_dirty {
            app.draw(&mut out, due);
            app.status_dirty = false;
        }
    }
    drop(out);
    drop(app);
    drop(chrome);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_shown() {
        assert!(allowed_url("https://example.com/x"));
        assert!(allowed_url("HTTP://a.b"));
        assert!(allowed_url("about:blank"));
        assert!(
            allowed_url("chrome-error://chromewebdata/"),
            "errors are shown, not hidden"
        );
        for bad in [
            "file:///etc/passwd",
            "chrome://settings",
            "view-source:https://a.b",
            "javascript:alert(1)",
            "data:text/html,hi",
            "ftp://a.b",
            "chrome-extension://x/y",
        ] {
            assert!(!allowed_url(bad), "{bad}");
        }
    }

    #[test]
    fn text_keys_send_text_and_shortcuts_do_not() {
        let plain = key_events(&Key::Char('a'), Mods::default());
        assert_eq!(plain[0]["type"], "keyDown");
        assert_eq!(plain[0]["text"], "a");
        assert_eq!(plain[0]["windowsVirtualKeyCode"], 65);
        assert_eq!(plain[1]["type"], "keyUp");
        let ctrl_a = key_events(
            &Key::Char('a'),
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        );
        assert_eq!(ctrl_a[0]["type"], "rawKeyDown");
        assert!(ctrl_a[0].get("text").is_none());
        assert_eq!(ctrl_a[0]["modifiers"], 2);
        assert_eq!(ctrl_a[0]["commands"][0], "selectAll");
        let enter = key_events(&Key::Enter, Mods::default());
        assert_eq!(
            (enter[0]["key"].as_str(), enter[0]["text"].as_str()),
            (Some("Enter"), Some("\r"))
        );
        assert_eq!(
            key_events(&Key::Left, Mods::default())[0]["windowsVirtualKeyCode"],
            37
        );
        assert_eq!(
            key_events(&Key::Function(5), Mods::default())[0]["windowsVirtualKeyCode"],
            116
        );
        assert!(key_events(&Key::Function(40), Mods::default()).is_empty());
        let shifted = key_events(
            &Key::Char('A'),
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        assert_eq!(shifted[0]["modifiers"], 8);
    }

    #[test]
    fn cells_map_to_the_same_fraction_of_the_page() {
        // 80 columns x 22 page rows over an 800 x 440 page: cell (0, 1) is the top left corner cell.
        let (x, y) = page_point(0, 1, 80, 22, (800, 440)).unwrap();
        assert!((x - 5.0).abs() < 1e-9 && (y - 10.0).abs() < 1e-9, "{x} {y}");
        let (x, y) = page_point(79, 22, 80, 22, (800, 440)).unwrap();
        assert!((x - 795.0).abs() < 1e-9 && (y - 430.0).abs() < 1e-9);
        assert!(
            page_point(5, 0, 80, 22, (800, 440)).is_none(),
            "the status line is not the page"
        );
        assert!(page_point(80, 3, 80, 22, (800, 440)).is_none());
        assert!(
            page_point(5, 23, 80, 22, (800, 440)).is_none(),
            "the hint line is not the page"
        );
    }

    #[test]
    fn frames_are_chunked_and_only_base64_is_drawn() {
        let data = "A".repeat(10_000);
        let seq = png_frame(&data, 80, 22).unwrap();
        let text = String::from_utf8(seq).unwrap();
        assert_eq!(text.matches("\x1b_G").count(), 3);
        assert!(text.starts_with("\x1b_Ga=T,f=100,i=4242,C=1,q=2,c=80,r=22,m=1;"));
        assert!(text.contains("\x1b_Gq=2,m=0;"));
        assert!(
            png_frame("AAAA\x1b]52;c;x", 1, 1).is_none(),
            "no escape sequences from a page"
        );
        assert!(png_frame("", 1, 1).is_none());
    }

    #[test]
    fn arguments_are_read() {
        let v = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let a = parse_args(&v(&["--yes", "--fallback", "example.com"])).unwrap();
        assert!(a.yes && a.fallback && a.start.as_deref() == Some("example.com"));
        assert!(parse_args(&v(&["--nope"])).is_err());
        assert!(parse_args(&v(&[])).unwrap().start.is_none());
        assert_eq!(
            net::parse_input(HOME_PAGE)
                .map(|u| u.to_string())
                .as_deref(),
            Some("https://google.com/")
        );
    }
}
