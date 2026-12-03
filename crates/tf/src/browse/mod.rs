//! `tf browse`: a text browser for the terminal. Pages are fetched by [`net`] (public addresses only, size and time
//! limits), turned into readable text by [`html`], and followed by link number from the keyboard.
//!
//! No JavaScript runs and nothing is saved: pictures are drawn in the terminal, videos go to `tf play`, PDFs are opened
//! only after a question. Commands are lines typed at the prompt (the same style as `tf pdf`), so nothing here asks the
//! terminal anything and a slow terminal cannot stall the page.

pub mod html;
pub mod net;

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

use url::Url;

use crate::img;
use html::Page;

const HELP: &str = "\
Enter next screen    p previous      t top      e end
NUMBER follow link   l list links    i N show image N
g ADDRESS go         s WORDS search the web    (an address typed alone also works)
b back   f forward   r reload        /TEXT find   / next match
bm save bookmark     bms list        bm N open bookmark N
h help               q quit";

/// What a typed line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Cmd {
    Quit,
    Down,
    Up,
    Top,
    End,
    Follow(usize),
    Go(String),
    Search(String),
    Back,
    Forward,
    Reload,
    Find(String),
    FindNext,
    Links,
    Image(usize),
    BookmarkAdd,
    Bookmarks,
    BookmarkOpen(usize),
    Help,
    Unknown(String),
}

/// Read one typed line.
pub fn parse_command(line: &str) -> Cmd {
    let t = line.trim();
    if t.is_empty() {
        return Cmd::Down;
    }
    if let Some(rest) = t.strip_prefix('/') {
        let q = rest.trim();
        return if q.is_empty() {
            Cmd::FindNext
        } else {
            Cmd::Find(q.to_owned())
        };
    }
    if let Some(rest) = t.strip_prefix('?') {
        return Cmd::Search(rest.trim().to_owned());
    }
    if let Ok(n) = t.parse::<usize>() {
        return Cmd::Follow(n);
    }
    let (word, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    let rest = rest.trim();
    match (word, rest) {
        ("q" | "quit", "") => Cmd::Quit,
        ("p" | "u", "") => Cmd::Up,
        ("t", "") => Cmd::Top,
        ("e", "") => Cmd::End,
        ("b", "") => Cmd::Back,
        ("f", "") => Cmd::Forward,
        ("r", "") => Cmd::Reload,
        ("l", "") => Cmd::Links,
        ("h" | "help", "") => Cmd::Help,
        ("bm", "") => Cmd::BookmarkAdd,
        ("bms", "") => Cmd::Bookmarks,
        ("bm", n) => n
            .parse()
            .map_or_else(|_| Cmd::Unknown(t.to_owned()), Cmd::BookmarkOpen),
        ("i", n) => n
            .parse()
            .map_or_else(|_| Cmd::Unknown(t.to_owned()), Cmd::Image),
        ("g" | "o", a) if !a.is_empty() => Cmd::Go(a.to_owned()),
        ("s", w) if !w.is_empty() => Cmd::Search(w.to_owned()),
        _ if net::parse_input(t).is_some() => Cmd::Go(t.to_owned()),
        _ => Cmd::Unknown(t.to_owned()),
    }
}

/// Remove ANSI styling, to search the text that is seen.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_seq = false;
    for c in s.chars() {
        match (in_seq, c) {
            (false, '\x1b') => in_seq = true,
            (true, 'm') => in_seq = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// The line index of the first line at or after `from` (wrapping once) that contains `needle`, ignoring case.
pub fn find_line(lines: &[String], needle: &str, from: usize) -> Option<usize> {
    let needle = needle.to_lowercase();
    let n = lines.len();
    (0..n)
        .map(|i| (from + i) % n)
        .find(|i| strip_ansi(&lines[*i]).to_lowercase().contains(&needle))
}

/// What the page came from, kept so it can be laid out again when the pane changes size.
enum Source {
    Html(String),
    Text(String),
}

struct Entry {
    url: Url,
    source: Source,
    status: u16,
    note: String,
    page: Page,
    width: usize,
    scroll: usize,
}

/// Decode a body: the charset of the header, else of a `<meta>`, else UTF-8 (bad bytes become `?`).
fn decode(body: &[u8], content_type: &str) -> String {
    let from_header = content_type
        .split(';')
        .skip(1)
        .find_map(|p| p.trim().strip_prefix("charset="))
        .map(|c| c.trim_matches(['"', '\'']).to_owned());
    let label = from_header.or_else(|| {
        let head = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_ascii_lowercase();
        let i = head.find("charset=")? + 8;
        let rest = head[i..].trim_start_matches(['"', '\'']);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        Some(rest[..end].to_owned())
    });
    let enc = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    enc.decode(body).0.into_owned()
}

fn is_html(content_type: &str, body: &[u8]) -> bool {
    let media = content_type.split(';').next().unwrap_or("").trim();
    if matches!(media, "text/html" | "application/xhtml+xml") {
        return true;
    }
    if media.is_empty() {
        let head = String::from_utf8_lossy(&body[..body.len().min(512)]).to_ascii_lowercase();
        return head.contains("<html") || head.contains("<!doctype html") || head.contains("<body");
    }
    false
}

const MEDIA_EXT: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "flv", "wmv", "mpg", "mpeg", "ogv", "mp3", "flac",
    "ogg", "opus", "wav", "m4a", "aac",
];

fn path_ext(url: &Url) -> String {
    url.path()
        .rsplit('.')
        .next()
        .filter(|e| e.len() <= 5 && !url.path().ends_with('/'))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Whether the address names a video or audio file (played by `tf play` instead of being fetched here).
pub fn is_media_url(url: &Url) -> bool {
    let e = path_ext(url);
    MEDIA_EXT.contains(&e.as_str())
}

fn bookmark_file() -> Option<PathBuf> {
    mahzenterm_platform::config_dir().map(|d| d.join("browser-bookmarks.txt"))
}

fn load_bookmarks(path: &std::path::Path) -> Vec<Url> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| Url::parse(l.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .take(500)
        .collect()
}

struct Browser {
    allow_local: bool,
    color: bool,
    history: Vec<Entry>,
    pos: usize,
    last_find: String,
    message: String,
    bookmarks: Option<PathBuf>,
}

fn terminal_dims() -> (usize, usize) {
    terminal_size::terminal_size().map_or((100, 30), |(w, h)| {
        (
            usize::from(w.0).clamp(20, 240),
            usize::from(h.0).clamp(8, 200),
        )
    })
}

fn read_line() -> Option<String> {
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

fn ask(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    read_line().is_some_and(|l| matches!(l.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

/// What loading an address gave.
enum Loaded {
    Entry(Box<Entry>),
    /// The address was an image, shown already.
    Shown,
}

impl Browser {
    fn layout(&self, source: &Source, url: &Url, width: usize) -> Page {
        match source {
            Source::Html(h) => html::render(h, url, width, self.color),
            Source::Text(t) => html::render_plain(t, width),
        }
    }

    fn load(&mut self, url: &Url) -> Result<Loaded, String> {
        if is_media_url(url) {
            self.play(url);
            return Ok(Loaded::Shown);
        }
        println!("loading {} ...", html::clean(url.as_str()));
        let _ = std::io::stdout().flush();
        let resp = net::fetch(url, self.allow_local)?;
        let media = resp.content_type.split(';').next().unwrap_or("").trim();
        let (width, _) = terminal_dims();
        let mut note = String::new();
        if resp.truncated {
            note.push_str(" (cut at 8 MiB)");
        }
        if media.starts_with("image/") {
            self.show_image(&resp.body, resp.url.as_str())?;
            return Ok(Loaded::Shown);
        }
        if media == "application/pdf" {
            self.open_pdf(&resp);
            return Ok(Loaded::Shown);
        }
        if media.starts_with("video/") || media.starts_with("audio/") {
            self.play(&resp.url);
            return Ok(Loaded::Shown);
        }
        let source = if is_html(&resp.content_type, &resp.body) {
            Source::Html(decode(&resp.body, &resp.content_type))
        } else if media.starts_with("text/")
            || media.is_empty()
            || media.ends_with("json")
            || media.ends_with("xml")
        {
            Source::Text(decode(&resp.body, &resp.content_type))
        } else {
            return Err(format!(
                "this is {media}, not a page; the browser does not save files (copy the address to download it)"
            ));
        };
        if resp.status >= 400 && resp.body.is_empty() {
            return Err(format!("HTTP {}: the server sent no page", resp.status));
        }
        let page = self.layout(&source, &resp.url, width);
        Ok(Loaded::Entry(Box::new(Entry {
            url: resp.url,
            source,
            status: resp.status,
            note,
            page,
            width,
            scroll: 0,
        })))
    }

    fn play(&self, url: &Url) {
        let Ok(exe) = std::env::current_exe() else {
            eprintln!("tf: cannot find myself to start the player");
            return;
        };
        if let Err(e) = std::process::Command::new(exe)
            .arg("play")
            .arg(url.as_str())
            .status()
        {
            eprintln!("tf: cannot start the player: {e}");
        }
    }

    fn show_image(&self, bytes: &[u8], name: &str) -> Result<(), String> {
        let l = img::load(bytes, name)?;
        let fit = img::fit_cols(l.width, l.height, 3);
        let mut out = std::io::stdout().lock();
        let mut seq = img::kitty_sequences(&l.png, fit);
        seq.extend_from_slice(
            format!("\n{}  {}x{}\n", html::clean(name), l.width, l.height).as_bytes(),
        );
        out.write_all(&seq).map_err(|e| e.to_string())?;
        write!(out, "-- press Enter to go back --").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        let _ = read_line();
        Ok(())
    }

    /// PDFs need a file for poppler: ask first, keep it in a private temporary file, delete it afterwards.
    fn open_pdf(&self, resp: &net::Response) {
        let size = resp.body.len() / 1024;
        if !ask(&format!(
            "{} is a PDF ({size} KiB). Keep it in a temporary file while you read it?",
            html::clean(resp.url.as_str())
        )) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mahzenterm-browse-{}", std::process::id()));
        let result = (|| -> Result<(), String> {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let file = dir.join("page.pdf");
            std::fs::write(&file, &resp.body).map_err(|e| e.to_string())?;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            std::process::Command::new(exe)
                .arg("pdf")
                .arg(&file)
                .status()
                .map_err(|e| e.to_string())?;
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(e) = result {
            eprintln!("tf: {e}");
        }
    }

    fn visit(&mut self, url: &Url) {
        match self.load(url) {
            Ok(Loaded::Entry(e)) => {
                // Going somewhere new drops what was "forward".
                self.history.truncate(self.pos + 1);
                if self.history.is_empty() {
                    self.pos = 0;
                } else {
                    self.pos += 1;
                }
                self.history.push(*e);
                if self.history.len() > 60 {
                    self.history.remove(0);
                    self.pos = self.history.len() - 1;
                }
                self.message.clear();
            }
            Ok(Loaded::Shown) => {}
            Err(e) => self.message = e,
        }
    }

    fn current(&self) -> Option<&Entry> {
        self.history.get(self.pos)
    }

    fn draw(&mut self) {
        let (width, rows) = terminal_dims();
        let body_rows = rows.saturating_sub(4).max(3);
        if let Some(e) = self.history.get_mut(self.pos) {
            if e.width != width {
                e.width = width;
                let source = std::mem::replace(&mut e.source, Source::Text(String::new()));
                let page = match &source {
                    Source::Html(h) => html::render(h, &e.url, width, self.color),
                    Source::Text(t) => html::render_plain(t, width),
                };
                e.source = source;
                e.page = page;
            }
            e.scroll = e.scroll.min(e.page.lines.len().saturating_sub(1));
        }
        let mut out = String::new();
        if std::io::stdout().is_terminal() {
            out.push_str("\x1b[2J\x1b[H");
        }
        let cut = |s: &str| -> String { s.chars().take(width.saturating_sub(1)).collect() };
        match self.current() {
            Some(e) => {
                let title = if e.page.title.is_empty() {
                    "(no title)"
                } else {
                    &e.page.title
                };
                let (b, d, r) = if self.color {
                    ("\x1b[1m", "\x1b[2m", "\x1b[0m")
                } else {
                    ("", "", "")
                };
                out.push_str(&format!("{b}{}{r}\n", cut(title)));
                out.push_str(&format!("{d}{}{r}\n", cut(&html::clean(e.url.as_str()))));
                let end = (e.scroll + body_rows).min(e.page.lines.len());
                for l in &e.page.lines[e.scroll..end] {
                    out.push_str(l);
                    out.push('\n');
                }
                for _ in end - e.scroll..body_rows {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "{d}lines {}-{} of {}  \u{b7}  HTTP {}{}  \u{b7}  {} links  \u{b7}  h help{r}\n",
                    if e.page.lines.is_empty() { 0 } else { e.scroll + 1 },
                    end,
                    e.page.lines.len(),
                    e.status,
                    e.note,
                    e.page.links.len()
                ));
            }
            None => {
                out.push_str("MahzenTerm text browser: g ADDRESS, s WORDS to search, h for help\n")
            }
        }
        if !self.message.is_empty() {
            out.push_str(&format!("{}\n", cut(&html::clean(&self.message))));
        }
        out.push_str("> ");
        let mut so = std::io::stdout().lock();
        let _ = so.write_all(out.as_bytes());
        let _ = so.flush();
    }

    fn pause(&self) {
        print!("-- press Enter --");
        let _ = std::io::stdout().flush();
        let _ = read_line();
    }

    fn handle(&mut self, cmd: Cmd) -> bool {
        let (_, rows) = terminal_dims();
        let page_rows = rows.saturating_sub(4).max(3);
        self.message.clear();
        match cmd {
            Cmd::Quit => return false,
            Cmd::Help => {
                println!("\n{HELP}");
                self.pause();
            }
            Cmd::Down | Cmd::Up | Cmd::Top | Cmd::End => {
                if let Some(e) = self.history.get_mut(self.pos) {
                    let last = e.page.lines.len().saturating_sub(1);
                    e.scroll = match cmd {
                        Cmd::Down => (e.scroll + page_rows).min(last),
                        Cmd::Up => e.scroll.saturating_sub(page_rows),
                        Cmd::Top => 0,
                        _ => last.saturating_sub(page_rows - 1),
                    };
                }
            }
            Cmd::Follow(n) => match self
                .current()
                .and_then(|e| e.page.links.get(n.wrapping_sub(1)).cloned())
            {
                Some(url) => self.visit(&url),
                None => self.message = format!("there is no link {n}; `l` lists them"),
            },
            Cmd::Go(input) => match net::parse_input(&input) {
                Some(url) => self.visit(&url),
                None => {
                    self.message =
                        format!("`{input}` is not an address; `s WORDS` searches the web")
                }
            },
            Cmd::Search(words) => {
                if words.is_empty() {
                    self.message = "search for what? `s WORDS`".into();
                } else {
                    self.visit(&net::search_url(&words));
                }
            }
            Cmd::Back => {
                if self.pos > 0 {
                    self.pos -= 1;
                } else {
                    self.message = "nothing before this page".into();
                }
            }
            Cmd::Forward => {
                if self.pos + 1 < self.history.len() {
                    self.pos += 1;
                } else {
                    self.message = "nothing after this page".into();
                }
            }
            Cmd::Reload => {
                if let Some(url) = self.current().map(|e| e.url.clone()) {
                    match self.load(&url) {
                        Ok(Loaded::Entry(e)) => self.history[self.pos] = *e,
                        Ok(Loaded::Shown) => {}
                        Err(e) => self.message = e,
                    }
                }
            }
            Cmd::Find(q) => {
                self.last_find = q;
                self.find(0);
            }
            Cmd::FindNext => {
                if self.last_find.is_empty() {
                    self.message = "find what? `/text`".into();
                } else {
                    self.find(1);
                }
            }
            Cmd::Links => {
                if let Some(e) = self.current() {
                    println!();
                    for (i, l) in e.page.links.iter().enumerate() {
                        println!("[{}] {}", i + 1, html::clean(l.as_str()));
                    }
                    for (i, im) in e.page.images.iter().enumerate() {
                        println!("(image {}) {}", i + 1, html::clean(im.url.as_str()));
                    }
                    if e.page.links.is_empty() && e.page.images.is_empty() {
                        println!("(no links on this page)");
                    }
                }
                self.pause();
            }
            Cmd::Image(n) => match self
                .current()
                .and_then(|e| e.page.images.get(n.wrapping_sub(1)).cloned())
            {
                Some(im) => self.fetch_image(&im.url),
                None => self.message = format!("there is no image {n}"),
            },
            Cmd::BookmarkAdd => self.bookmark_add(),
            Cmd::Bookmarks => {
                let list = self
                    .bookmarks
                    .as_deref()
                    .map(load_bookmarks)
                    .unwrap_or_default();
                println!();
                for (i, u) in list.iter().enumerate() {
                    println!("{}. {}", i + 1, html::clean(u.as_str()));
                }
                if list.is_empty() {
                    println!("(no bookmarks yet; `bm` saves the current page)");
                }
                self.pause();
            }
            Cmd::BookmarkOpen(n) => {
                let list = self
                    .bookmarks
                    .as_deref()
                    .map(load_bookmarks)
                    .unwrap_or_default();
                match list.get(n.wrapping_sub(1)) {
                    Some(u) => self.visit(&u.clone()),
                    None => self.message = format!("there is no bookmark {n}; `bms` lists them"),
                }
            }
            Cmd::Unknown(t) => {
                self.message = format!("`{}` is not a command; h shows the list", html::clean(&t));
            }
        }
        true
    }

    fn find(&mut self, skip: usize) {
        let Some(e) = self.history.get_mut(self.pos) else {
            return;
        };
        match find_line(&e.page.lines, &self.last_find, e.scroll + skip) {
            Some(i) => e.scroll = i,
            None => {
                self.message = format!("`{}` is not on this page", html::clean(&self.last_find))
            }
        }
    }

    fn fetch_image(&mut self, url: &Url) {
        println!("loading {} ...", html::clean(url.as_str()));
        match net::fetch(url, self.allow_local)
            .and_then(|r| self.show_image(&r.body, r.url.as_str()))
        {
            Ok(()) => {}
            Err(e) => self.message = e,
        }
    }

    fn bookmark_add(&mut self) {
        let (Some(path), Some(url)) = (
            self.bookmarks.clone(),
            self.current().map(|e| e.url.clone()),
        ) else {
            self.message = "no page to save, or no configuration folder".into();
            return;
        };
        let mut list = load_bookmarks(&path);
        if list.contains(&url) {
            self.message = "already saved".into();
            return;
        }
        if list.len() >= 500 {
            self.message = "500 bookmarks is the limit; edit the file to remove some".into();
            return;
        }
        list.push(url);
        let text: String = list.iter().map(|u| format!("{u}\n")).collect();
        let saved = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text));
        self.message = match saved {
            Ok(()) => format!("saved as bookmark {}", list.len()),
            Err(e) => format!("cannot save to {}: {e}", path.display()),
        };
    }
}

struct Args {
    allow_local: bool,
    dump: bool,
    width: Option<usize>,
    start: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        allow_local: false,
        dump: false,
        width: None,
        start: None,
    };
    let mut words: Vec<&str> = Vec::new();
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--allow-local" => a.allow_local = true,
            "--dump" => a.dump = true,
            "--width" => {
                a.width = Some(
                    it.next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|w| (20..=500).contains(w))
                        .ok_or("--width must be a number from 20 to 500")?,
                );
            }
            f if f.starts_with("--") => return Err(format!("unknown option {f}")),
            w => words.push(w),
        }
    }
    if !words.is_empty() {
        a.start = Some(words.join(" "));
    }
    Ok(a)
}

/// The entry point of `tf browse`.
pub fn run(args: &[String]) -> Result<(), String> {
    let a = parse_args(args)?;
    let tty_out = std::io::stdout().is_terminal();
    let mut b = Browser {
        allow_local: a.allow_local,
        color: tty_out,
        history: Vec::new(),
        pos: 0,
        last_find: String::new(),
        message: String::new(),
        bookmarks: bookmark_file(),
    };
    if a.dump || !tty_out || !std::io::stdin().is_terminal() {
        let start = a.start.ok_or("browse --dump needs an address")?;
        let url = net::parse_input(&start).unwrap_or_else(|| net::search_url(&start));
        let resp = net::fetch(&url, a.allow_local)?;
        let media = resp
            .content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        if !(is_html(&resp.content_type, &resp.body)
            || media.starts_with("text/")
            || media.is_empty())
        {
            return Err(format!("this is {media}, not a page"));
        }
        let text = decode(&resp.body, &resp.content_type);
        let width = a.width.unwrap_or_else(|| terminal_dims().0);
        let page = if is_html(&resp.content_type, &resp.body) {
            html::render(&text, &resp.url, width, false)
        } else {
            html::render_plain(&text, width)
        };
        let mut out = std::io::stdout().lock();
        let mut w = |s: String| out.write_all(s.as_bytes()).is_ok();
        if !page.title.is_empty() && !w(format!("{}\n\n", page.title)) {
            return Ok(());
        }
        for l in &page.lines {
            if !w(format!("{l}\n")) {
                return Ok(());
            }
        }
        if !page.links.is_empty() && w("\nLinks:\n".into()) {
            for (i, l) in page.links.iter().enumerate() {
                if !w(format!("[{}] {}\n", i + 1, html::clean(l.as_str()))) {
                    break;
                }
            }
        }
        return Ok(());
    }
    match a.start.as_deref() {
        Some(s) => {
            let url = net::parse_input(s).unwrap_or_else(|| net::search_url(s));
            b.visit(&url);
        }
        None => b.message = "g ADDRESS to open, s WORDS to search, h for help".into(),
    }
    loop {
        b.draw();
        let Some(line) = read_line() else {
            return Ok(());
        };
        if !b.handle(parse_command(&line)) {
            println!();
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read() {
        assert_eq!(parse_command(""), Cmd::Down);
        assert_eq!(parse_command("  q "), Cmd::Quit);
        assert_eq!(parse_command("12"), Cmd::Follow(12));
        assert_eq!(
            parse_command("g example.com"),
            Cmd::Go("example.com".into())
        );
        assert_eq!(
            parse_command("s rust lifetimes"),
            Cmd::Search("rust lifetimes".into())
        );
        assert_eq!(parse_command("?rust"), Cmd::Search("rust".into()));
        assert_eq!(parse_command("/needle x"), Cmd::Find("needle x".into()));
        assert_eq!(parse_command("/"), Cmd::FindNext);
        assert_eq!(parse_command("i 3"), Cmd::Image(3));
        assert_eq!(parse_command("bm"), Cmd::BookmarkAdd);
        assert_eq!(parse_command("bm 2"), Cmd::BookmarkOpen(2));
        assert_eq!(parse_command("bms"), Cmd::Bookmarks);
        assert_eq!(
            parse_command("https://a.b/c"),
            Cmd::Go("https://a.b/c".into())
        );
        assert_eq!(parse_command("a.org"), Cmd::Go("a.org".into()));
        assert_eq!(parse_command("nonsense"), Cmd::Unknown("nonsense".into()));
        assert_eq!(parse_command("i x"), Cmd::Unknown("i x".into()));
    }

    #[test]
    fn find_wraps_and_ignores_style_and_case() {
        let lines: Vec<String> = ["alpha", "\x1b[1mBe\x1b[0mta", "gamma"]
            .map(String::from)
            .to_vec();
        assert_eq!(find_line(&lines, "beta", 0), Some(1));
        assert_eq!(find_line(&lines, "ALPHA", 2), Some(0));
        assert_eq!(find_line(&lines, "zeta", 0), None);
        assert_eq!(find_line(&[], "x", 0), None);
    }

    #[test]
    fn bodies_are_decoded_by_their_charset() {
        assert_eq!(decode(b"caf\xc3\xa9", "text/html; charset=utf-8"), "café");
        assert_eq!(decode(b"caf\xe9", "text/html; charset=iso-8859-1"), "café");
        assert_eq!(
            decode(b"<meta charset=\"windows-1254\">\xfe", ""),
            "<meta charset=\"windows-1254\">ş"
        );
        assert!(decode(b"bad \xff byte", "text/plain").contains('\u{fffd}'));
    }

    #[test]
    fn page_kinds_are_told_apart() {
        assert!(is_html("text/html; charset=utf-8", b""));
        assert!(is_html("", b"<!DOCTYPE html><p>"));
        assert!(!is_html("text/plain", b"<html>"));
        let u = |s| Url::parse(s).expect("url");
        assert!(is_media_url(&u("https://a.b/x/clip.MP4?t=1")));
        assert!(!is_media_url(&u("https://a.b/x/")));
        assert!(!is_media_url(&u("https://a.b/page.html")));
    }

    #[test]
    fn arguments_are_checked() {
        let v = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let a = parse_args(&v(&["--allow-local", "--width", "60", "rust", "lang"])).expect("valid");
        assert!(a.allow_local && a.width == Some(60) && a.start.as_deref() == Some("rust lang"));
        assert!(parse_args(&v(&["--width", "5"])).is_err());
        assert!(parse_args(&v(&["--nope"])).is_err());
    }

    #[test]
    fn bookmarks_keep_only_web_addresses() {
        let dir = std::env::temp_dir().join(format!("tf-bm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let f = dir.join("b.txt");
        std::fs::write(
            &f,
            "https://a.b/\nfile:///etc/passwd\nnot a url\nhttp://c.d/x\n",
        )
        .expect("write");
        let list = load_bookmarks(&f);
        std::fs::remove_dir_all(&dir).expect("cleanup");
        assert_eq!(list.len(), 2);
    }
}
