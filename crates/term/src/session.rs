//! A running terminal session: child process on a PTY plus VT emulation state.

use crate::governor::Governor;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::blocks::{self, Block, Fold, ViewRow};
use crate::compact::{self, Frozen};
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::Direction as SearchDirection;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell as VtCell, Flags};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use thiserror::Error;

use crate::gfx::{self, Action as GfxAction, CellPx, Image, Kitty};
use crate::integration;
use crate::keys::{encode_key, Key, Mods};
use crate::kitty::{encode_kitty, KeyAction, KeyInput, KittyFlags};
use crate::osc133::{self, CwdReport, Scanner};
use crate::palette::{readable, Palette, Rgb};

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("failed to open pty: {0}")]
    Pty(String),
    #[error("failed to start `{command}`: {reason}")]
    Spawn { command: String, reason: String },
}

/// Terminal size in cells plus cell pixel size (reported to programs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            cell_width: 8,
            cell_height: 16,
        }
    }
}

struct Dims {
    cols: usize,
    rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// How to start a session.
#[derive(Default)]
pub struct SpawnOptions {
    /// Program and arguments; `None` starts the platform default shell.
    pub command: Option<Vec<String>>,
    pub cwd: Option<PathBuf>,
    pub palette: Palette,
    /// Extra environment variables for the child (a profile's), applied after the terminal's own.
    pub env: Vec<(String, String)>,
    /// Lines of history to keep; `None` keeps [`DEFAULT_SCROLLBACK`].
    pub scrollback: Option<usize>,
    /// Let a shell mark its prompts and commands (see `integration`).
    pub shell_integration: bool,
    /// Lowest contrast of text on its background, 1 to 21; up to 1 leaves colours alone.
    pub minimum_contrast: f32,
}

/// History kept when the caller does not say.
pub const DEFAULT_SCROLLBACK: usize = 10_000;

/// Room above the history limit. Lines beyond the limit are dropped here and not by the grid, which would not say how
/// many went: stored rows (prompts, images, the selection's start) could not follow their text.
const HISTORY_SLACK: usize = 1024;

/// How a cell is underlined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

impl Underline {
    fn of(flags: Flags) -> Self {
        if !flags.intersects(Flags::ALL_UNDERLINES) {
            Self::None
        } else if flags.contains(Flags::UNDERCURL) {
            Self::Curly
        } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
            Self::Double
        } else if flags.contains(Flags::DOTTED_UNDERLINE) {
            Self::Dotted
        } else if flags.contains(Flags::DASHED_UNDERLINE) {
            Self::Dashed
        } else {
            Self::Single
        }
    }
}

/// Display attributes of a cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    pub wide: bool,
}

/// One resolved screen cell. Wide-char spacer cells have `ch == '\0'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    /// Combining marks drawn over `ch`; `'\0'` where there is none (further ones are not shown).
    pub marks: [char; 2],
    /// Colour of the underline, when it is not the text's.
    pub underline_color: Option<Rgb>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: CellFlags,
    /// Part of the current mouse selection.
    pub selected: bool,
    /// Search highlight state.
    pub mark: Mark,
    /// 0 for none, else 1 + index into [`Snapshot::links`] (an OSC 8 hyperlink).
    pub link: u16,
}

/// How a cell relates to the active search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    /// Part of some match.
    Found,
    /// Part of the match the user is on.
    Current,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShapeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShapeKind {
    Block,
    Underline,
    Beam,
    Hollow,
}

/// An image anchored to the text: `line` counts from the top of the scrollback, so it scrolls with the text.
#[derive(Debug, Clone)]
struct Placement {
    image: Arc<Image>,
    /// The program's image id (0 when it has none).
    client_id: u32,
    line: i64,
    col: u16,
    cols: u16,
    rows: u16,
    /// Placed on the alternate screen (dropped when that screen is left).
    alt: bool,
}

/// An image to draw: its top-left cell on screen (the row may be above the screen when it is partly scrolled out)
/// and its size in cells.
#[derive(Debug, Clone)]
pub struct ImageView {
    pub image: Arc<Image>,
    pub col: u16,
    pub row: i32,
    pub cols: u16,
    pub rows: u16,
}

/// Most images kept on screen at once.
const MAX_PLACEMENTS: usize = 256;

/// Immutable copy of what is on screen, ready for rendering.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub cols: u16,
    pub rows: u16,
    /// Row-major, `rows * cols` cells.
    pub cells: Vec<Cell>,
    pub cursor: Option<Cursor>,
    pub bg: Rgb,
    /// Cursor colour from the active palette.
    pub cursor_color: Rgb,
    pub display_offset: usize,
    /// Lines of scrollback above the screen (none on the alternate screen).
    pub history: usize,
    /// Targets of OSC 8 hyperlinks on screen, indexed by `Cell::link - 1`.
    pub links: Vec<String>,
    /// Images to draw over the cells they cover.
    pub images: Vec<ImageView>,
    /// What the program on this screen asked to hear about the mouse.
    pub mouse: crate::mouse::MouseLevel,
}

/// A link found on screen: its cells and target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub row: u16,
    pub start: u16,
    /// Last column, inclusive.
    pub end: u16,
    pub url: String,
}

/// Schemes that may be opened from the terminal.
pub const OPENABLE_SCHEMES: &[&str] = &["https://", "http://", "ftp://", "mailto:"];

/// Whether `url` starts with a scheme MahzenTerm is willing to open.
pub fn is_openable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    OPENABLE_SCHEMES.iter().any(|s| lower.starts_with(s))
}

/// Find a plain-text URL covering `at` in `chars`: returns its inclusive column range.
fn scan_url(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let stop = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '\\' | '|');
    if at >= chars.len() || stop(chars[at]) {
        return None;
    }
    let (mut a, mut b) = (at, at);
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    while b + 1 < chars.len() && !stop(chars[b + 1]) {
        b += 1;
    }
    while a <= b && matches!(chars[a], '(' | '[' | '{' | '\'') {
        a += 1;
    }
    let token = |a: usize, b: usize| chars[a..=b].iter().collect::<String>();
    loop {
        if a > b {
            return None;
        }
        let last = chars[b];
        let t = token(a, b);
        let unbalanced = |open: char, close: char| {
            last == close && t.matches(close).count() > t.matches(open).count()
        };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*')
            || unbalanced('(', ')')
            || unbalanced('[', ']')
            || unbalanced('{', '}')
        {
            if b == 0 {
                return None;
            }
            b -= 1;
        } else {
            break;
        }
    }
    let t = token(a, b);
    // Longest scheme prefix must start the token and leave something after it.
    let lower = t.to_ascii_lowercase();
    let ok = OPENABLE_SCHEMES
        .iter()
        .any(|s| lower.starts_with(s) && lower.len() > s.len());
    (ok && (a..=b).contains(&at)).then_some((a, b))
}

fn mouse_level_of(mode: TermMode) -> crate::mouse::MouseLevel {
    use crate::mouse::MouseLevel;
    if mode.contains(TermMode::MOUSE_MOTION) {
        MouseLevel::Motion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseLevel::Drag
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseLevel::Click
    } else {
        MouseLevel::Off
    }
}

impl Snapshot {
    /// The link under a cell: an OSC 8 hyperlink if the program set one, else a URL in the visible text.
    pub fn link_at(&self, col: u16, row: u16) -> Option<LinkSpan> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let id = self.cell(col, row).link;
        if id != 0 {
            let same = |c: u16| self.cell(c, row).link == id;
            let (mut a, mut b) = (col, col);
            while a > 0 && same(a - 1) {
                a -= 1;
            }
            while b + 1 < self.cols && same(b + 1) {
                b += 1;
            }
            let url = self.links.get(usize::from(id) - 1)?.clone();
            return is_openable(&url).then_some(LinkSpan {
                row,
                start: a,
                end: b,
                url,
            });
        }
        let chars: Vec<char> = (0..self.cols)
            .map(|c| match self.cell(c, row).ch {
                '\0' => ' ',
                ch => ch,
            })
            .collect();
        let (a, b) = scan_url(&chars, usize::from(col))?;
        Some(LinkSpan {
            row,
            start: a as u16,
            end: b as u16,
            url: chars[a..=b].iter().collect(),
        })
    }
}

impl Snapshot {
    /// The whitespace-delimited word under a cell (quotes and angle brackets also end a word), for callers
    /// that interpret it themselves, such as `file:line` references.
    pub fn token_at(&self, col: u16, row: u16) -> Option<String> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let stop =
            |c: char| c.is_whitespace() || c == '\0' || matches!(c, '<' | '>' | '"' | '`' | '|');
        let ch = |c: u16| self.cell(c, row).ch;
        if stop(ch(col)) {
            return None;
        }
        let (mut a, mut b) = (col, col);
        while a > 0 && !stop(ch(a - 1)) {
            a -= 1;
        }
        while b + 1 < self.cols && !stop(ch(b + 1)) {
            b += 1;
        }
        Some((a..=b).map(ch).collect())
    }

    pub fn cell(&self, col: u16, row: u16) -> &Cell {
        &self.cells[usize::from(row) * usize::from(self.cols) + usize::from(col)]
    }

    /// Text of one row with trailing blanks trimmed (test and copy helper).
    pub fn row_text(&self, row: u16) -> String {
        let s: String = (0..self.cols)
            .flat_map(|c| {
                let cell = self.cell(c, row);
                [cell.ch, cell.marks[0], cell.marks[1]]
            })
            .filter(|&c| c != '\0')
            .collect();
        s.trim_end().to_string()
    }
}

/// The cell a drag selection started in; the line counts from the top of the history.
#[derive(Debug, Clone, Copy)]
struct SelectionAnchor {
    line: i64,
    col: usize,
    block: bool,
}

struct Shared {
    /// Input for the program, written by its own thread: a program that does not read must never block the caller.
    input: mpsc::Sender<Vec<u8>>,
    /// Bytes handed to the writer thread and not yet written.
    queued: Arc<AtomicUsize>,
    title: Mutex<Option<String>>,
    size: Mutex<Size>,
    palette: Mutex<Palette>,
    /// Text a program asked to put on the clipboard (OSC 52); the UI decides whether to honour it.
    clipboard: Mutex<Option<String>>,
    /// Shell-integration state (OSC 133).
    prompts: Mutex<Prompts>,
    /// Latest working directory the shell reported (OSC 7).
    cwd: Mutex<Option<CwdReport>>,
    /// Pixel size of one cell (set by the UI), to size images.
    cell_px: Mutex<CellPx>,
    /// Images on screen (Kitty graphics, iTerm2 inline images).
    placements: Mutex<Vec<Placement>>,
    /// The history while it is packed away (see `compact`). Locked only with the terminal lock held.
    frozen: Mutex<Option<Frozen>>,
    /// When the program last wrote something.
    last_output: Mutex<Instant>,
    /// Counts changes of the terminal's text, so that search results are found again only when they can differ.
    generation: AtomicU64,
    /// Lines of history kept.
    history_cap: usize,
    /// Lines of history at the last look; fewer than that means the history was cleared.
    last_history: AtomicUsize,
    /// [`SpawnOptions::minimum_contrast`] as bits.
    minimum_contrast: AtomicU32,
    /// Where the running drag selection began.
    anchor: Mutex<Option<SelectionAnchor>>,
    /// The program rang the bell since the app last looked.
    bell: AtomicBool,
    pending: AtomicBool,
    exited: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    /// Unpack the history, if packed, before anything reads or changes it.
    fn thaw(&self, term: &mut Term<Listener>) {
        let frozen = self.frozen.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(frozen) = frozen {
            compact::thaw(term, &frozen);
        }
    }

    fn record_mark(&self, term: &Term<Listener>, mark: osc133::Mark) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let Ok(mut p) = self.prompts.lock() else {
            return;
        };
        let cursor = term.grid().cursor.point;
        let row = term.history_size() + cursor.line.0.max(0) as usize;
        match mark {
            osc133::Mark::PromptStart => {
                // Rows at or below this one are left over from before the screen or the history was cleared.
                p.rows.retain(|&r| r < row);
                p.rows.push(row);
                p.blocks.retain(|b| b.prompt < row);
                p.folds.retain(|f| f.end <= row);
                p.blocks.push(Block {
                    prompt: row,
                    output: None,
                    end: None,
                    command: String::new(),
                });
                p.at_prompt = true;
            }
            osc133::Mark::PromptEnd => p.input = Some((row as i64, cursor.column.0)),
            osc133::Mark::OutputStart(sent) => {
                p.at_prompt = false;
                let from = p.input.take();
                let Some(command) = sent.or_else(|| from.map(|from| typed(term, from))) else {
                    return;
                };
                let command: String = command.chars().take(MAX_COMMAND).collect();
                if let Some(b) = p.blocks.last_mut().filter(|b| b.output.is_none()) {
                    b.output = Some(row);
                    b.command.clone_from(&command);
                }
                if !command.is_empty() {
                    p.open = Some((command, Instant::now()));
                }
            }
            osc133::Mark::CommandDone(code) => {
                p.last_exit = code;
                if let Some(b) = p
                    .blocks
                    .last_mut()
                    .filter(|b| b.output.is_some() && b.end.is_none())
                {
                    b.end = Some(row + usize::from(cursor.column.0 > 0));
                }
                if let Some((command, began)) = p.open.take() {
                    if p.done.len() >= MAX_PENDING_COMMANDS {
                        p.done.remove(0);
                    }
                    p.done.push(CommandRecord {
                        command,
                        exit: code,
                        took: began.elapsed(),
                    });
                }
            }
        }
    }

    /// The shell has the terminal again: undo what a program that crashed or lost its connection left on (the
    /// alternate screen, mouse reports, the enhanced keyboard), which would garble what is typed next.
    fn restore_modes(term: &mut Term<Listener>, parser: &mut Processor) {
        if parser.sync_timeout().sync_timeout().is_some() {
            return;
        }
        let mode = *term.mode();
        let left_on = [
            (TermMode::ALT_SCREEN, "\x1b[?1049l"),
            (
                TermMode::MOUSE_MODE,
                "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l",
            ),
            (TermMode::KITTY_KEYBOARD_PROTOCOL, "\x1b[<99u\x1b[=0u"),
        ];
        for (flag, off) in left_on {
            if mode.intersects(flag) {
                parser.advance(term, off.as_bytes());
            }
        }
    }

    /// Drop the lines beyond the history limit and move everything stored by row along with its text.
    fn settle_history(&self, term: &mut Term<Listener>) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return; // no history here; the main screen's cannot grow meanwhile
        }
        let (history, cap) = (term.history_size(), self.history_cap);
        if history < self.last_history.load(Ordering::Acquire) {
            self.forget_prompts(); // the history was cleared
        }
        self.last_history.store(history.min(cap), Ordering::Release);
        if history <= cap {
            return;
        }
        if history >= cap + HISTORY_SLACK {
            // The grid itself dropped lines, nobody knows how many.
            self.forget_prompts();
            self.forget_graphics();
            self.set_anchor(None);
        } else {
            self.shift_rows(history - cap);
        }
        self.trim_history(term);
    }

    fn trim_history(&self, term: &mut Term<Listener>) {
        let grid = term.grid_mut();
        grid.update_history(self.history_cap);
        grid.update_history(self.history_cap + HISTORY_SLACK);
    }

    /// The folds in effect: none on the alternate screen.
    fn folds(&self, term: &Term<Listener>) -> Vec<Fold> {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return Vec::new();
        }
        self.prompts
            .lock()
            .map(|p| p.folds.clone())
            .unwrap_or_default()
    }

    /// The top `by` lines of the history are gone.
    fn shift_rows(&self, by: usize) {
        let lines = by as i64;
        if let Ok(mut p) = self.prompts.lock() {
            p.remap(|row| row.checked_sub(by));
        }
        if let Ok(mut g) = self.placements.lock() {
            g.iter_mut()
                .filter(|p| !p.alt)
                .for_each(|p| p.line -= lines);
            g.retain(|p| p.line + i64::from(p.rows) > 0);
        }
        if let Ok(mut a) = self.anchor.lock() {
            if let Some(a) = a.as_mut() {
                a.line -= lines;
            }
        }
    }

    fn set_anchor(&self, anchor: Option<SelectionAnchor>) {
        *self.anchor.lock().unwrap_or_else(|p| p.into_inner()) = anchor;
    }

    fn forget_graphics(&self) {
        if let Ok(mut g) = self.placements.lock() {
            g.clear();
        }
    }

    /// Carry out a graphics command: place an image at the cursor, or delete placements.
    fn apply_graphics(&self, term: &mut Term<Listener>, parser: &mut Processor, action: GfxAction) {
        match action {
            GfxAction::None => {}
            GfxAction::Delete { id, free: _ } => {
                if let Ok(mut g) = self.placements.lock() {
                    g.retain(|p| id.is_some_and(|i| p.client_id != i));
                }
            }
            GfxAction::Place {
                image,
                id,
                cols,
                rows,
                stay,
            } => {
                let cell = self.cell_px.lock().map(|c| *c).unwrap_or_default();
                let max_cols = term.columns() as u32;
                let (cols, rows) =
                    gfx::layout(image.width, image.height, cell, cols, rows, max_cols);
                let cursor = term.grid().cursor.point;
                let line = term.history_size() as i64 + i64::from(cursor.line.0);
                let alt = term.mode().contains(TermMode::ALT_SCREEN);
                if let Ok(mut g) = self.placements.lock() {
                    // Showing an image id again replaces its earlier placement (this is how video frames animate).
                    if id != 0 {
                        g.retain(|p| p.client_id != id);
                    }
                    g.push(Placement {
                        image,
                        client_id: id,
                        line,
                        col: u16::try_from(cursor.column.0).unwrap_or(0),
                        cols,
                        rows,
                        alt,
                    });
                    let extra = g.len().saturating_sub(MAX_PLACEMENTS);
                    g.drain(..extra);
                }
                if !stay {
                    // Leave the cursor on the line below the image, like the protocol describes.
                    let lines = "\n".repeat(usize::from(rows));
                    parser.advance(&mut *term, lines.as_bytes());
                }
            }
        }
    }

    fn forget_prompts(&self) {
        if let Ok(mut p) = self.prompts.lock() {
            p.rows.clear();
            p.input = None;
            p.blocks.clear();
            p.folds.clear();
        }
    }

    /// Current palette (cloned: it is small and read rarely).
    fn palette(&self) -> Palette {
        self.palette
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn write(&self, bytes: &[u8]) {
        // Input beyond the bound is dropped: a program that asks questions and never reads the answers must not use up
        // the memory.
        if self.queued.load(Ordering::Acquire) > MAX_QUEUED_INPUT {
            return;
        }
        self.queued.fetch_add(bytes.len(), Ordering::AcqRel);
        let _ = self.input.send(bytes.to_vec());
    }

    fn notify(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }
}

#[derive(Clone)]
struct Listener(Arc<Shared>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let sh = &self.0;
        match event {
            Event::PtyWrite(s) => sh.write(s.as_bytes()),
            Event::Title(t) => {
                if let Ok(mut g) = sh.title.lock() {
                    *g = Some(t);
                }
                sh.notify();
            }
            Event::ClipboardStore(_, text) => {
                if let Ok(mut g) = sh.clipboard.lock() {
                    *g = Some(text.chars().take(MAX_CLIPBOARD_CHARS).collect());
                }
                sh.notify();
            }
            Event::ResetTitle => {
                if let Ok(mut g) = sh.title.lock() {
                    *g = None;
                }
                sh.notify();
            }
            Event::ColorRequest(idx, fmt) => {
                let palette = sh.palette();
                let rgb = match idx {
                    256 => palette.fg,
                    257 => palette.bg,
                    258 => palette.cursor,
                    i if i < 256 => palette.indexed(i as u8),
                    _ => palette.fg,
                };
                let v = alacritty_terminal::vte::ansi::Rgb {
                    r: rgb.0,
                    g: rgb.1,
                    b: rgb.2,
                };
                sh.write(fmt(v).as_bytes());
            }
            Event::TextAreaSizeRequest(fmt) => {
                if let Ok(s) = sh.size.lock() {
                    let ws = WindowSize {
                        num_lines: s.rows,
                        num_cols: s.cols,
                        cell_width: s.cell_width,
                        cell_height: s.cell_height,
                    };
                    sh.write(fmt(ws).as_bytes());
                }
            }
            Event::Exit | Event::ChildExit(_) => {
                sh.exited.store(true, Ordering::Release);
                sh.notify();
            }
            Event::Bell => {
                sh.bell.store(true, Ordering::Release);
                sh.notify();
            }
            // Clipboard requests are ignored until the clipboard policy UI exists (PLAN.md section 7).
            _ => {}
        }
    }
}

/// A live terminal.
pub struct Session {
    term: Arc<Mutex<Term<Listener>>>,
    shared: Arc<Shared>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    search: Mutex<Option<Box<Search>>>,
}

/// Where prompts are, as rows counted from the top of the history, plus the last exit status.
#[derive(Debug, Default)]
struct Prompts {
    rows: Vec<usize>,
    last_exit: Option<i32>,
    /// Where the user's input began: line from the top of the history, and column.
    input: Option<(i64, usize)>,
    /// The command that runs now.
    open: Option<(String, Instant)>,
    done: Vec<CommandRecord>,
    /// Commands whose prompt is still in the history, oldest first.
    blocks: Vec<Block>,
    /// Output folded away, in order.
    folds: Vec<Fold>,
    /// The shell waits for a command.
    at_prompt: bool,
}

impl Prompts {
    /// Rows moved: `to` gives the new one, `None` for a line that is gone.
    fn remap(&mut self, to: impl Fn(usize) -> Option<usize>) {
        self.rows = self.rows.iter().filter_map(|&r| to(r)).collect();
        self.input = self
            .input
            .and_then(|(line, col)| Some((to(usize::try_from(line).ok()?)? as i64, col)));
        // Output that lost its first lines is still worth copying.
        self.blocks.retain_mut(|b| {
            b.prompt = to(b.prompt).unwrap_or(0);
            b.output = b.output.map(|r| to(r).unwrap_or(0));
            b.end = b.end.map(|r| to(r).unwrap_or(0));
            b.end != Some(0)
        });
        self.folds.retain_mut(|f| {
            f.start = to(f.start).unwrap_or(0);
            f.end = to(f.end).unwrap_or(0);
            f.end > f.start
        });
    }

    /// The command to act on: the one at the top of the screen while the user looks back (`top`), else the last one
    /// that is done.
    fn target(&self, top: Option<usize>) -> Option<(&Block, Fold)> {
        let mut done = self.blocks.iter().filter_map(|b| {
            let (start, end) = (b.output?, b.end?);
            Some((b, Fold { start, end }))
        });
        match top {
            Some(top) => done.find(|(_, out)| out.end > top),
            None => done.next_back(),
        }
    }
}

/// Rows at which a logical (unwrapped) line starts, and the index of the one the cursor is in.
fn logical_lines(term: &Term<Listener>) -> (Vec<usize>, usize) {
    let history = term.history_size();
    let last = Column(term.columns() - 1);
    let mut starts = vec![0];
    for row in 1..history + term.screen_lines() {
        let above = Line(row as i32 - 1 - history as i32);
        if !term.grid()[above][last].flags.contains(Flags::WRAPLINE) {
            starts.push(row);
        }
    }
    let cursor = (history as i32 + term.grid().cursor.point.line.0).max(0) as usize;
    let at = starts.partition_point(|&s| s <= cursor) - 1;
    (starts, at)
}

/// A command the shell ran, as reported by shell integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    pub command: String,
    pub exit: Option<i32>,
    pub took: Duration,
}

/// Finished commands kept until the app takes them.
const MAX_PENDING_COMMANDS: usize = 64;
/// Longest command line kept (characters).
const MAX_COMMAND: usize = 2000;

/// The text between where input began and the cursor: the command line the user entered.
fn typed(term: &Term<Listener>, from: (i64, usize)) -> String {
    let history = term.history_size() as i64;
    let cursor = history + i64::from(term.grid().cursor.point.line.0);
    let mut out = String::new();
    for line in from.0.max(0)..=cursor.min(from.0 + 20) {
        let start = if line == from.0 { from.1 } else { 0 };
        out.extend(line_text(term, line - history).chars().skip(start));
    }
    out.trim().chars().take(MAX_COMMAND).collect()
}

/// Whether `ch` is something to read: not a blank, and not a shape whose colour has to match its neighbours (lines,
/// blocks, Braille pictures, prompt separators).
fn is_text(ch: char) -> bool {
    !matches!(ch, ' ' | '\0' | '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}' | '\u{e000}'..='\u{f8ff}'
        | '\u{1fb00}'..='\u{1fbff}')
}

/// One grid line (negative: history) as text, wide-character spacers removed.
fn line_text(term: &Term<Listener>, line: i64) -> String {
    let top = -(term.history_size() as i64);
    if line < top || line >= term.screen_lines() as i64 {
        return String::new();
    }
    let row = &term.grid()[Line(line as i32)];
    (0..term.columns())
        .map(|c| &row[Column(c)])
        .filter(|c| !c.flags.contains(Flags::WIDE_CHAR_SPACER))
        .map(|c| c.c)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Most input kept waiting for a program that is not reading (one larger paste still goes through).
const MAX_QUEUED_INPUT: usize = 8 * 1024 * 1024;

/// Longest clipboard request kept (characters).
const MAX_CLIPBOARD_CHARS: usize = 1_000_000;

/// Most matches kept for one search (keeps a huge scrollback responsive).
const MAX_MATCHES: usize = 20_000;

/// Active scrollback search.
struct Search {
    regex: RegexSearch,
    /// Keep only matches that are not part of a longer word.
    whole_word: bool,
    matches: Vec<Match>,
    current: usize,
    /// [`Shared::generation`] the matches belong to.
    generation: u64,
}

/// Escape regex metacharacters: the user types plain text, not a pattern.
fn escape(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether the match is delimited by non-word cells (or the line edges) on both sides.
fn is_whole_word(term: &Term<Listener>, m: &Match) -> bool {
    let (a, b) = (m.start(), m.end());
    let grid = term.grid();
    let before =
        a.column.0 == 0 || !is_word_char(grid[Point::new(a.line, Column(a.column.0 - 1))].c);
    let after = b.column.0 + 1 >= term.columns()
        || !is_word_char(grid[Point::new(b.line, Column(b.column.0 + 1))].c);
    before && after
}

fn find_all(term: &Term<Listener>, regex: &mut RegexSearch, whole_word: bool) -> Vec<Match> {
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(
        term.bottommost_line(),
        Column(term.columns().saturating_sub(1)),
    );
    RegexIter::new(start, end, SearchDirection::Right, term, regex)
        .filter(|m| !whole_word || is_whole_word(term, m))
        .take(MAX_MATCHES)
        .collect()
}

impl Session {
    /// Start a session. `wake` is invoked (coalesced) whenever new output should be redrawn.
    pub fn spawn(
        opts: SpawnOptions,
        size: Size,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Session, SessionError> {
        let pair = native_pty_system()
            .openpty(pty_size(size))
            .map_err(|e| SessionError::Pty(e.to_string()))?;

        let mut argv = opts
            .command
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| vec![mahzenterm_platform::default_shell()]);
        if argv.len() == 1 {
            argv.extend(mahzenterm_platform::login_shell_args(&argv[0]));
        }
        let launch = opts
            .shell_integration
            .then(|| {
                let zdotdir = opts
                    .env
                    .iter()
                    .rfind(|(k, _)| k == "ZDOTDIR")
                    .map(|(_, v)| v.clone())
                    .or_else(|| std::env::var("ZDOTDIR").ok());
                let dir = mahzenterm_platform::cache_dir()?.join("shell-integration");
                integration::prepare(&argv[0], &argv[1..], zdotdir, &dir)
            })
            .flatten();
        if let Some(launch) = &launch {
            argv.truncate(1);
            argv.extend_from_slice(&launch.args);
        }
        let mut cmd = CommandBuilder::new(&argv[0]);
        cmd.args(&argv[1..]);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "MahzenTerm");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if let Some(locale) = mahzenterm_platform::missing_locale() {
            cmd.env("LANG", locale);
        }
        let integration_env = launch.iter().flat_map(|l| &l.env);
        for (k, v) in opts.env.iter().chain(integration_env) {
            cmd.env(k, v);
        }
        if let Some(dir) = opts.cwd.or_else(mahzenterm_platform::launch_dir) {
            cmd.cwd(dir);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| SessionError::Spawn {
                command: argv[0].clone(),
                reason: e.to_string(),
            })?;
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| SessionError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| SessionError::Pty(e.to_string()))?;

        let (input, queued) = spawn_writer(writer)?;
        let history_cap = opts.scrollback.unwrap_or(DEFAULT_SCROLLBACK);
        let shared = Arc::new(Shared {
            input,
            queued,
            title: Mutex::new(None),
            size: Mutex::new(size),
            palette: Mutex::new(opts.palette),
            clipboard: Mutex::new(None),
            prompts: Mutex::new(Prompts::default()),
            cwd: Mutex::new(None),
            cell_px: Mutex::new(CellPx::default()),
            placements: Mutex::new(Vec::new()),
            frozen: Mutex::new(None),
            last_output: Mutex::new(Instant::now()),
            generation: AtomicU64::new(0),
            history_cap,
            last_history: AtomicUsize::new(0),
            minimum_contrast: AtomicU32::new(opts.minimum_contrast.to_bits()),
            anchor: Mutex::new(None),
            bell: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            wake: Arc::new(wake),
        });
        let config = Config {
            scrolling_history: history_cap + HISTORY_SLACK,
            // Programs may ask to write the clipboard (the UI asks the user); reading it is never possible.
            osc52: Osc52::OnlyCopy,
            kitty_keyboard: true,
            ..Config::default()
        };
        let dims = Dims {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        };
        let term = Arc::new(Mutex::new(Term::new(
            config,
            &dims,
            Listener(shared.clone()),
        )));

        spawn_reader(reader, term.clone(), shared.clone());

        Ok(Session {
            term,
            shared,
            master: Mutex::new(pair.master),
            child: Mutex::new(child),
            search: Mutex::new(None),
        })
    }

    /// The terminal with its whole history in place.
    fn term(&self) -> MutexGuard<'_, Term<Listener>> {
        let mut term = self.term_packed();
        self.shared.thaw(&mut term);
        term
    }

    /// The terminal as it is, history possibly packed: only for what never reads history rows (modes, offsets, the
    /// screen while it is not scrolled back). Everything else uses [`Session::term`].
    fn term_packed(&self) -> MutexGuard<'_, Term<Listener>> {
        self.term.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// How long the program has written nothing.
    pub fn quiet_for(&self) -> Duration {
        self.shared
            .last_output
            .lock()
            .map_or(Duration::ZERO, |t| t.elapsed())
    }

    /// A job that packs the history to save memory, for any thread. It does nothing while the user is looking back
    /// into the history (scrolled, selecting, searching). The history unpacks by itself when needed again.
    pub fn compaction(&self) -> impl FnOnce() + Send + 'static {
        let term = self.term.clone();
        let shared = self.shared.clone();
        let searching = self.search_lock().is_some();
        move || {
            if searching {
                return;
            }
            let mut term = term.lock().unwrap_or_else(|p| p.into_inner());
            let mut frozen = shared.frozen.lock().unwrap_or_else(|p| p.into_inner());
            let folded = shared.prompts.lock().is_ok_and(|p| !p.folds.is_empty());
            if frozen.is_none()
                && !folded
                && term.grid().display_offset() == 0
                && term.selection.is_none()
            {
                *frozen = compact::freeze(&mut term);
            }
        }
    }

    /// Whether the history is packed at the moment.
    pub fn is_compacted(&self) -> bool {
        self.shared.frozen.lock().is_ok_and(|f| f.is_some())
    }

    /// Switch the colour theme of this session; the next [`Session::snapshot`] uses it.
    pub fn set_palette(&self, palette: Palette) {
        *self
            .shared
            .palette
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = palette;
    }

    /// OS process id of the shell, if the platform reports one.
    pub fn pid(&self) -> Option<u32> {
        self.child.lock().ok().and_then(|c| c.process_id())
    }

    /// Write raw bytes to the child's stdin.
    pub fn write(&self, bytes: &[u8]) {
        self.shared.write(bytes);
    }

    /// Encode and send a key press.
    pub fn send_key(&self, key: Key, mods: Mods) {
        let app = self.term_packed().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = encode_key(key, mods, app) {
            self.scroll_to_bottom();
            self.write(&bytes);
        }
    }

    /// Report a key the way the running program asked for. Returns whether it hears about it.
    pub fn send_input(&self, input: &KeyInput, action: KeyAction) -> bool {
        let mode = *self.term_packed().mode();
        let flags = KittyFlags {
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            events: mode.contains(TermMode::REPORT_EVENT_TYPES),
            alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            all_keys: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        };
        let bytes = if flags.active() {
            encode_kitty(input, action, flags)
        } else if action == KeyAction::Release {
            None
        } else {
            let (key, mods) = input.legacy;
            encode_key(key, mods, mode.contains(TermMode::APP_CURSOR))
        };
        let Some(bytes) = bytes else {
            return false;
        };
        if action != KeyAction::Release {
            self.scroll_to_bottom();
        }
        self.write(&bytes);
        true
    }

    /// Whether pasting `text` would run commands at once: it has line breaks and the program does not tell pasted text
    /// from typed text.
    pub fn paste_runs_commands(&self, text: &str) -> bool {
        text.contains(['\n', '\r'])
            && !self
                .term_packed()
                .mode()
                .contains(TermMode::BRACKETED_PASTE)
    }

    /// Change [`SpawnOptions::minimum_contrast`]; the next [`Session::snapshot`] uses it.
    pub fn set_minimum_contrast(&self, ratio: f32) {
        self.shared
            .minimum_contrast
            .store(ratio.to_bits(), Ordering::Release);
    }

    /// The first line on screen while the user looks back into the history.
    fn top_row(&self, term: &Term<Listener>) -> Option<usize> {
        let offset = term.grid().display_offset();
        if offset == 0 {
            return None;
        }
        match self.view(term).and_then(|v| v.first().copied()) {
            Some(ViewRow::Line(at)) => Some(at),
            Some(ViewRow::Fold(f)) => Some(f.start),
            _ => Some(term.history_size() - offset),
        }
    }

    /// What each row shows, when some output is folded.
    fn view(&self, term: &Term<Listener>) -> Option<Vec<ViewRow>> {
        let folds = self.shared.folds(term);
        if folds.is_empty() {
            return None;
        }
        let rows = term.screen_lines();
        let total = term.history_size() + rows;
        let bottom = total - 1 - term.grid().display_offset();
        Some(blocks::view(&folds, total, bottom, rows))
    }

    /// Scroll so that the last row shows line `bottom`.
    fn show_bottom(term: &mut Term<Listener>, bottom: usize) {
        let last = term.history_size() + term.screen_lines() - 1;
        let wanted = last.saturating_sub(bottom) as i32;
        let now = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(wanted - now));
    }

    /// Scroll so that line `top` is the first one, as far as there are lines below it.
    fn show_top(&self, term: &mut Term<Listener>, top: usize) {
        let rows = term.screen_lines();
        let total = term.history_size() + rows;
        let bottom = blocks::bottom_for_top(&self.shared.folds(term), total, top, rows);
        Self::show_bottom(term, bottom);
    }

    /// Output of the last finished command, or of the one at the top of the screen while the user looks back. `None`
    /// without shell integration or when it printed nothing.
    pub fn command_output(&self) -> Option<String> {
        let term = self.term();
        let top = self.top_row(&term);
        let prompts = self.shared.prompts.lock().ok()?;
        let (_, out) = prompts.target(top)?;
        if out.end <= out.start {
            return None;
        }
        let history = term.history_size() as i32;
        let text = term.bounds_to_string(
            Point::new(Line(out.start as i32 - history), Column(0)),
            Point::new(
                Line(out.end as i32 - 1 - history),
                Column(term.columns() - 1),
            ),
        );
        let text = text.trim_end();
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// Fold the output [`Session::command_output`] speaks of into one row, or show it again. False when there is
    /// nothing to fold.
    pub fn toggle_fold(&self) -> bool {
        let mut term = self.term();
        let top = self.top_row(&term);
        let changed = {
            let Ok(mut p) = self.shared.prompts.lock() else {
                return false;
            };
            let Some((_, out)) = p.target(top) else {
                return false;
            };
            let at = p.folds.partition_point(|f| f.end <= out.start);
            if p.folds.get(at).is_some_and(|f| f.start < out.end) {
                p.folds.remove(at);
                true
            } else if out.end > out.start + 1 {
                p.folds.insert(at, out);
                true
            } else {
                false
            }
        };
        if changed {
            if let Some(top) = top {
                self.show_top(&mut term, top);
            }
            drop(term);
            self.shared.notify();
        }
        changed
    }

    /// Show the output folded into this screen row again. False when the row is an ordinary one.
    pub fn unfold_at(&self, row: u16) -> bool {
        let mut term = self.term();
        let Some(ViewRow::Fold(fold)) = self
            .view(&term)
            .and_then(|v| v.get(usize::from(row)).copied())
        else {
            return false;
        };
        let top = self.top_row(&term);
        self.unfold(fold);
        if let Some(top) = top {
            self.show_top(&mut term, top);
        }
        drop(term);
        self.shared.notify();
        true
    }

    fn unfold(&self, fold: Fold) {
        if let Ok(mut p) = self.shared.prompts.lock() {
            p.folds.retain(|f| *f != fold);
        }
    }

    /// Run the command [`Session::command_output`] speaks of again. False when there is none or the shell is busy.
    pub fn rerun(&self) -> bool {
        let command = {
            let term = self.term();
            let top = self.top_row(&term);
            let Ok(p) = self.shared.prompts.lock() else {
                return false;
            };
            if !p.at_prompt || term.mode().contains(TermMode::ALT_SCREEN) {
                return false;
            }
            p.target(top).map(|(b, _)| b.command.clone())
        };
        let Some(command) = command.filter(|c| !c.trim().is_empty()) else {
            return false;
        };
        self.paste(&command);
        self.write(b"\r");
        true
    }

    /// Send text that is not a single key (an unfinished dead key plus a letter, an input method's result).
    pub fn send_text(&self, text: &str) {
        self.scroll_to_bottom();
        self.write(text.as_bytes());
    }

    /// Tell the program that its pane gained or lost the keyboard, when it asked to know (xterm mode 1004).
    pub fn send_focus(&self, focused: bool) {
        if self.term_packed().mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    /// Whether the program rang the bell since the last call.
    pub fn take_bell(&self) -> bool {
        self.shared.bell.swap(false, Ordering::AcqRel)
    }

    /// What the running program asked to hear about the mouse (xterm modes 1000, 1002, 1003).
    pub fn mouse_level(&self) -> crate::mouse::MouseLevel {
        mouse_level_of(*self.term_packed().mode())
    }

    /// Send a pointer event to the program when it asked for it. Returns whether it did.
    pub fn send_mouse(&self, kind: crate::mouse::MouseKind, col: u16, row: u16) -> bool {
        use crate::mouse::{encode_mouse, MouseEncoding};
        let mode = *self.term_packed().mode();
        let encoding = if mode.contains(TermMode::SGR_MOUSE) {
            MouseEncoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::X10
        };
        match encode_mouse(mouse_level_of(mode), encoding, kind, col, row) {
            Some(bytes) => {
                self.write(&bytes);
                true
            }
            None => false,
        }
    }

    /// Paste text, using bracketed paste when the program asked for it. ESC is stripped.
    pub fn paste(&self, text: &str) {
        let clean: String = text.chars().filter(|&c| c != '\x1b').collect();
        let bracketed = self
            .term_packed()
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        self.scroll_to_bottom();
        if bracketed {
            self.write(format!("\x1b[200~{clean}\x1b[201~").as_bytes());
        } else {
            self.write(clean.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        }
    }

    pub fn resize(&self, size: Size) {
        {
            let mut cur = self.shared.size.lock().unwrap_or_else(|p| p.into_inner());
            if *cur == size {
                return;
            }
            *cur = size;
        }
        if let Ok(m) = self.master.lock() {
            let _ = m.resize(pty_size(size));
        }
        let dims = Dims {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        };
        let mut term = self.term();
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        self.shared.set_anchor(None);
        if term.columns() == dims.cols {
            // Lines move between the screen and the history, but keep their place from the top.
            term.resize(dims);
            self.shared.last_history.store(0, Ordering::Release);
            self.shared.settle_history(&mut term);
        } else if term.mode().contains(TermMode::ALT_SCREEN) {
            // The main screen is wrapped anew too, out of sight.
            term.resize(dims);
            self.shared.forget_prompts();
            self.shared.forget_graphics();
            self.shared.last_history.store(0, Ordering::Release);
        } else {
            // Lines are wrapped anew. The distance to the cursor in whole lines stays, so rows are found by that.
            let marked = self.has_prompts();
            let before = marked.then(|| logical_lines(&term));
            term.resize(dims);
            self.shared.trim_history(&mut term);
            self.shared
                .last_history
                .store(term.history_size(), Ordering::Release);
            if let Some((old, old_cursor)) = before {
                let (new, new_cursor) = logical_lines(&term);
                if let Ok(mut p) = self.shared.prompts.lock() {
                    p.remap(|row| {
                        let line = old.partition_point(|&s| s <= row) - 1;
                        new.get((line + new_cursor).checked_sub(old_cursor)?)
                            .copied()
                    });
                }
            }
            self.shared.forget_graphics();
        }
        drop(term);
        self.shared.notify();
    }

    /// Tell the session how big a cell is in pixels (images are sized with it).
    pub fn set_cell_size(&self, width: u16, height: u16) {
        if let Ok(mut c) = self.shared.cell_px.lock() {
            *c = CellPx {
                w: width.max(1),
                h: height.max(1),
            };
        }
    }

    /// The mouse wheel: scrolls the history, or on the alternate screen (`less`, `man`, `vim`), which has none, moves
    /// with arrow keys unless the program turned that off (xterm mode 1007).
    pub fn wheel(&self, lines: i32) {
        let mode = *self.term_packed().mode();
        if !mode.contains(TermMode::ALT_SCREEN) {
            return self.scroll(lines);
        }
        if mode.contains(TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { Key::Up } else { Key::Down };
            let app = mode.contains(TermMode::APP_CURSOR);
            if let Some(bytes) = encode_key(key, Mods::default(), app) {
                self.write(&bytes.repeat(lines.unsigned_abs().min(100) as usize));
            }
        }
    }

    /// Scroll the viewport: positive lines go back in history.
    pub fn scroll(&self, lines: i32) {
        let mut term = self.term();
        let folds = self.shared.folds(&term);
        if folds.is_empty() {
            term.scroll_display(Scroll::Delta(lines));
        } else {
            let rows = term.screen_lines();
            let total = term.history_size() + rows;
            let bottom = total - 1 - term.grid().display_offset();
            let bottom = blocks::scroll(&folds, total, bottom, lines, rows);
            Self::show_bottom(&mut term, bottom);
        }
        drop(term);
        self.shared.notify();
    }

    /// Show the screen `offset` lines back in history (clamped to what there is).
    pub fn scroll_to(&self, offset: usize) {
        let mut term = self.term();
        let wanted = offset.min(term.history_size()) as i32;
        let now = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(wanted - now));
        drop(term);
        self.shared.notify();
    }

    pub fn scroll_to_bottom(&self) {
        let mut t = self.term_packed();
        if t.grid().display_offset() != 0 {
            t.scroll_display(Scroll::Bottom);
            drop(t);
            self.shared.notify();
        }
    }

    fn grid_point(&self, col: u16, row: u16) -> Point {
        let term = self.term();
        let column = Column(usize::from(col));
        if let Some(view) = self.view(&term) {
            let at = match view.get(usize::from(row)) {
                Some(ViewRow::Line(at)) => *at,
                Some(ViewRow::Fold(f)) => f.start,
                _ => term.history_size() + term.screen_lines() - 1,
            };
            return Point::new(Line(at as i32 - term.history_size() as i32), column);
        }
        let off = term.grid().display_offset() as i32;
        Point::new(Line(i32::from(row) - off), column)
    }

    /// Begin a selection at a visible cell. `block` selects a rectangle (Alt+drag).
    pub fn select_start(&self, col: u16, row: u16, block: bool) {
        let point = self.grid_point(col, row);
        let ty = if block {
            SelectionType::Block
        } else {
            SelectionType::Simple
        };
        let mut term = self.term();
        self.shared.set_anchor(Some(SelectionAnchor {
            line: term.history_size() as i64 + i64::from(point.line.0),
            col: point.column.0,
            block,
        }));
        term.selection = Some(Selection::new(ty, point, Side::Left));
        drop(term);
        self.shared.notify();
    }

    /// Extend the selection to a visible cell (no-op without an active selection). Both the cell it began in and this
    /// one are part of it, whichever way the pointer went.
    pub fn select_update(&self, col: u16, row: u16) {
        let point = self.grid_point(col, row);
        let anchor = *self.shared.anchor.lock().unwrap_or_else(|p| p.into_inner());
        let mut term = self.term();
        let history = term.history_size() as i64;
        let top = term.topmost_line().0;
        if let Some(sel) = term.selection.as_mut() {
            match anchor {
                Some(a) => {
                    let line = i32::try_from(a.line - history).unwrap_or(top).max(top);
                    let from = Point::new(Line(line), Column(a.col));
                    let back = if a.block {
                        point.column < from.column
                    } else {
                        point < from
                    };
                    let (first, last) = if back {
                        (Side::Right, Side::Left)
                    } else {
                        (Side::Left, Side::Right)
                    };
                    let mut new = Selection::new(sel.ty, from, first);
                    new.update(point, last);
                    *sel = new;
                }
                // A word or line selection grows by whole words or lines.
                None => sel.update(point, Side::Right),
            }
        }
        drop(term);
        self.shared.notify();
    }

    /// Select the word under a visible cell (double click).
    pub fn select_word(&self, col: u16, row: u16) {
        let point = self.grid_point(col, row);
        self.shared.set_anchor(None);
        self.term().selection = Some(Selection::new(SelectionType::Semantic, point, Side::Left));
        self.shared.notify();
    }

    /// Select the whole line under a visible row (triple click).
    pub fn select_line(&self, row: u16) {
        let point = self.grid_point(0, row);
        self.shared.set_anchor(None);
        self.term().selection = Some(Selection::new(SelectionType::Lines, point, Side::Left));
        self.shared.notify();
    }

    pub fn select_clear(&self) {
        if self.term_packed().selection.take().is_some() {
            self.shared.notify();
        }
    }

    /// Selected text, if any (trailing blanks per line are trimmed by the VT layer).
    pub fn selection_text(&self) -> Option<String> {
        self.term().selection_to_string().filter(|s| !s.is_empty())
    }

    fn search_lock(&self) -> MutexGuard<'_, Option<Box<Search>>> {
        self.search.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Start or update a plain-text search (smart case: lowercase queries ignore case). Jumps to the match
    /// nearest the bottom of the screen and returns `(current, total)` as 1-based position and count.
    ///
    /// With `regex` the query is a regular expression; a pattern that does not compile finds nothing.
    pub fn search(&self, query: &str, regex: bool) -> (usize, usize) {
        self.search_opts(query, regex, false)
    }

    /// Like [`Session::search`]; with `whole_word` a match inside a longer word (`foo` in `foobar`) is skipped.
    pub fn search_opts(&self, query: &str, regex: bool, whole_word: bool) -> (usize, usize) {
        if query.is_empty() {
            self.search_clear();
            return (0, 0);
        }
        let pattern = if regex {
            query.to_owned()
        } else {
            escape(query)
        };
        let Ok(mut regex) = RegexSearch::new(&pattern) else {
            self.search_clear();
            return (0, 0);
        };
        let (matches, generation) = {
            let term = self.term();
            (
                find_all(&term, &mut regex, whole_word),
                self.shared.generation.load(Ordering::Acquire),
            )
        };
        let total = matches.len();
        let current = total.saturating_sub(1);
        *self.search_lock() = Some(Box::new(Search {
            regex,
            whole_word,
            matches,
            current,
            generation,
        }));
        self.reveal_current();
        self.shared.notify();
        (if total == 0 { 0 } else { current + 1 }, total)
    }

    /// Move to the next (`forward`) or previous match, wrapping around.
    pub fn search_step(&self, forward: bool) -> (usize, usize) {
        let status = {
            let mut guard = self.search_lock();
            let Some(s) = guard.as_mut() else {
                return (0, 0);
            };
            let n = s.matches.len();
            if n > 0 {
                s.current = if forward {
                    (s.current + 1) % n
                } else {
                    (s.current + n - 1) % n
                };
            }
            (if n == 0 { 0 } else { s.current + 1 }, n)
        };
        self.reveal_current();
        self.shared.notify();
        status
    }

    /// Stop searching and remove the highlights.
    pub fn search_clear(&self) {
        if self.search_lock().take().is_some() {
            self.shared.notify();
        }
    }

    /// `(current, total)` of the active search, if any.
    pub fn search_status(&self) -> Option<(usize, usize)> {
        self.search_lock().as_ref().map(|s| {
            (
                if s.matches.is_empty() {
                    0
                } else {
                    s.current + 1
                },
                s.matches.len(),
            )
        })
    }

    /// Scroll so the current match sits mid-screen.
    fn reveal_current(&self) {
        let line = {
            let guard = self.search_lock();
            match guard.as_ref().and_then(|s| s.matches.get(s.current)) {
                Some(m) => m.start().line.0,
                None => return,
            }
        };
        let mut term = self.term();
        let rows = term.screen_lines() as i32;
        let history = term.history_size() as i32;
        let folds = self.shared.folds(&term);
        if !folds.is_empty() {
            let at = (line + history).max(0) as usize;
            if let Some(fold) = blocks::fold_at(&folds, at) {
                self.unfold(fold);
            }
            self.show_top(&mut term, at.saturating_sub(rows as usize / 2));
            return;
        }
        let wanted = (rows / 2 - line).clamp(0, history);
        let now = term.grid().display_offset() as i32;
        if wanted != now {
            term.scroll_display(Scroll::Delta(wanted - now));
        }
    }

    /// Exit status the shell reported for the last finished command (needs shell integration).
    pub fn last_exit(&self) -> Option<i32> {
        self.shared.prompts.lock().ok().and_then(|p| p.last_exit)
    }

    /// Commands finished since the last call (needs shell integration).
    pub fn take_commands(&self) -> Vec<CommandRecord> {
        self.shared
            .prompts
            .lock()
            .map(|mut p| std::mem::take(&mut p.done))
            .unwrap_or_default()
    }

    /// The last `max` lines of history and screen as `(line from the top of the history, text)`.
    pub fn recent_lines(&self, max: usize) -> Vec<(usize, String)> {
        let term = self.term();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return Vec::new();
        }
        let history = term.history_size();
        let total = history + term.screen_lines();
        (total.saturating_sub(max)..total)
            .map(|at| (at, line_text(&term, at as i64 - history as i64)))
            .collect()
    }

    /// Scroll so that the line `at` (counted from the top of the history) is near the top of the screen.
    pub fn scroll_to_line(&self, at: usize) {
        let mut term = self.term();
        if let Some(fold) = blocks::fold_at(&self.shared.folds(&term), at) {
            self.unfold(fold);
        }
        self.show_top(&mut term, at.saturating_sub(2));
        drop(term);
        self.shared.notify();
    }

    /// The directory the shell last reported with OSC 7, when it is on this machine (`local_host` is this
    /// machine's host name). A report from an ssh session names a path elsewhere and yields `None`.
    pub fn reported_cwd(&self, local_host: &str) -> Option<String> {
        let c = self.shared.cwd.lock().ok()?.clone()?;
        let local = c.host.is_empty()
            || c.host.eq_ignore_ascii_case("localhost")
            || c.host.eq_ignore_ascii_case(local_host);
        local.then_some(c.path)
    }

    /// Whether the shell has announced any prompt (so jumping can work).
    pub fn has_prompts(&self) -> bool {
        self.shared.prompts.lock().is_ok_and(|p| !p.rows.is_empty())
    }

    /// Scroll to the previous (`back`) or next prompt relative to the top of the screen. Returns false when
    /// there is none that way (forward past the last prompt returns to the bottom and reports true).
    pub fn jump_prompt(&self, back: bool) -> bool {
        let mut term = self.term();
        let top = self.top_row(&term).unwrap_or(term.history_size());
        let target = match self.shared.prompts.lock() {
            Ok(p) if back => p.rows.iter().rev().find(|&&r| r < top).copied(),
            Ok(p) => p.rows.iter().find(|&&r| r > top).copied(),
            Err(_) => return false,
        };
        match target {
            Some(row) => self.show_top(&mut term, row),
            None if !back => term.scroll_display(Scroll::Bottom),
            None => return false,
        }
        drop(term);
        self.shared.notify();
        true
    }

    /// Take the pending OSC 52 clipboard-write request, if a program made one.
    pub fn take_clipboard_request(&self) -> Option<String> {
        self.shared.clipboard.lock().ok().and_then(|mut g| g.take())
    }

    pub fn title(&self) -> Option<String> {
        self.shared.title.lock().ok().and_then(|t| t.clone())
    }

    /// True once the child process has exited.
    pub fn exited(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
    }

    /// Ask to be woken by the next change without copying the screen (for a pane nobody is looking at).
    pub fn rearm(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }

    /// Copy the visible screen. Clears the pending-redraw flag so the next change wakes the UI again.
    pub fn snapshot(&self) -> Snapshot {
        self.shared.pending.store(false, Ordering::Release);
        let palette = self.shared.palette();
        let palette = &palette;
        let mut term = self.term_packed();
        if term.grid().display_offset() != 0 || term.selection.is_some() {
            self.shared.thaw(&mut term);
        }
        let cols = term.columns();
        let rows = term.screen_lines();
        let content = term.renderable_content();
        let offset = content.display_offset;
        let blank = Cell {
            ch: ' ',
            marks: ['\0'; 2],
            underline_color: None,
            fg: palette.fg,
            bg: palette.bg,
            flags: CellFlags::default(),
            selected: false,
            mark: Mark::None,
            link: 0,
        };
        let mut cells = vec![blank; cols * rows];
        let mut links: Vec<String> = Vec::new();
        let minimum = f32::from_bits(self.shared.minimum_contrast.load(Ordering::Acquire));
        let mut lifted: HashMap<(Rgb, Rgb), Rgb> = HashMap::new();
        // Neighbours mostly share their colours: the last answer saves the lookup.
        let mut last = ((palette.bg, palette.bg), palette.bg);
        let mut put = |row: usize, point: Point, c: &VtCell| {
            let mut fg = palette.resolve(c.fg, content.colors);
            let mut bg = palette.resolve(c.bg, content.colors);
            if c.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if c.flags.contains(Flags::DIM) && !c.flags.contains(Flags::BOLD) {
                fg = fg.scaled(2, 3);
            }
            let ch = if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                '\0'
            } else if c.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                c.c
            };
            if minimum > 1.0 && is_text(ch) {
                if last.0 != (fg, bg) {
                    let found = lifted
                        .entry((fg, bg))
                        .or_insert_with(|| readable(fg, bg, minimum));
                    last = ((fg, bg), *found);
                }
                fg = last.1;
            }
            cells[row * cols + point.column.0] = Cell {
                ch,
                marks: c.zerowidth().map_or(['\0'; 2], |z| {
                    [0, 1].map(|i| z.get(i).copied().unwrap_or('\0'))
                }),
                underline_color: c
                    .underline_color()
                    .map(|u| palette.resolve(u, content.colors)),
                fg,
                bg,
                flags: CellFlags {
                    bold: c.flags.contains(Flags::BOLD),
                    italic: c.flags.contains(Flags::ITALIC),
                    underline: Underline::of(c.flags),
                    strike: c.flags.contains(Flags::STRIKEOUT),
                    wide: c.flags.contains(Flags::WIDE_CHAR),
                },
                selected: content.selection.is_some_and(|r| r.contains(point)),
                mark: Mark::None,
                link: c.hyperlink().map_or(0, |h| {
                    let uri = h.uri();
                    let at = links.iter().position(|l| l == uri).unwrap_or_else(|| {
                        links.push(uri.to_owned());
                        links.len() - 1
                    });
                    u16::try_from(at + 1).unwrap_or(0)
                }),
            };
        };
        let view = self.view(&term);
        let history = term.history_size() as i32;
        if let Some(view) = &view {
            for (row, shown) in view.iter().enumerate() {
                if let ViewRow::Line(at) = shown {
                    let line = Line(*at as i32 - history);
                    for col in (0..cols).map(Column) {
                        put(row, Point::new(line, col), &term.grid()[line][col]);
                    }
                }
            }
        } else {
            for item in content.display_iter {
                let row = item.point.line.0 + offset as i32;
                if row >= 0 && (row as usize) < rows && item.point.column.0 < cols {
                    put(row as usize, item.point, item.cell);
                }
            }
        }
        for (row, shown) in view.iter().flatten().enumerate() {
            if let ViewRow::Fold(f) = shown {
                let label = format!("\u{25b8} {} lines folded (click to show)", f.end - f.start);
                let fg = readable(palette.fg.scaled(1, 2), palette.bg, 4.5);
                for (cell, ch) in cells[row * cols..][..cols].iter_mut().zip(label.chars()) {
                    *cell = Cell { ch, fg, ..blank };
                }
            }
        }
        // The screen row that shows a grid line.
        let row_of = |line: i32| -> Option<usize> {
            match &view {
                Some(v) => v
                    .iter()
                    .position(|r| *r == ViewRow::Line((line + history).max(0) as usize)),
                None => usize::try_from(line + offset as i32)
                    .ok()
                    .filter(|r| *r < rows),
            }
        };
        let last_shown = rows as i32 - 1 - offset as i32;
        let first_shown = match view.as_ref().and_then(|v| v.first()) {
            Some(ViewRow::Line(at)) => *at as i32 - history,
            Some(ViewRow::Fold(f)) => f.start as i32 - history,
            _ => -(offset as i32),
        };
        if let Some(search) = self.search_lock().as_mut() {
            // Output may keep arriving while a search is open: look again, but only when there was some.
            let generation = self.shared.generation.load(Ordering::Acquire);
            if search.generation != generation {
                search.generation = generation;
                search.matches = find_all(&term, &mut search.regex, search.whole_word);
                search.current = search.current.min(search.matches.len().saturating_sub(1));
            }
            for (i, m) in search.matches.iter().enumerate() {
                let kind = if i == search.current {
                    Mark::Current
                } else {
                    Mark::Found
                };
                let (a, b) = (m.start(), m.end());
                if b.line.0 < first_shown || a.line.0 > last_shown {
                    continue;
                }
                for line in a.line.0.max(first_shown)..=b.line.0.min(last_shown) {
                    let Some(row) = row_of(line) else {
                        continue;
                    };
                    let from = if line == a.line.0 { a.column.0 } else { 0 };
                    let to = if line == b.line.0 {
                        b.column.0
                    } else {
                        cols - 1
                    };
                    for col in from..=to.min(cols - 1) {
                        cells[row * cols + col].mark = kind;
                    }
                }
            }
        }
        let cur = content.cursor;
        let visible =
            content.mode.contains(TermMode::SHOW_CURSOR) && cur.shape != CursorShape::Hidden;
        let cursor_row = row_of(cur.point.line.0).filter(|_| visible);
        let cursor = cursor_row.map(|row| Cursor {
            col: cur.point.column.0 as u16,
            row: row as u16,
            shape: match cur.shape {
                CursorShape::Underline => CursorShapeKind::Underline,
                CursorShape::Beam => CursorShapeKind::Beam,
                CursorShape::HollowBlock => CursorShapeKind::Hollow,
                _ => CursorShapeKind::Block,
            },
        });
        Snapshot {
            cols: cols as u16,
            rows: rows as u16,
            cells,
            cursor,
            bg: palette.bg,
            cursor_color: palette.cursor,
            display_offset: offset,
            history: term.history_size(),
            links,
            images: self.visible_images(&term, first_shown, row_of),
            mouse: mouse_level_of(content.mode),
        }
    }

    /// Images that touch the screen now. Alternate-screen images vanish once that screen is left.
    fn visible_images(
        &self,
        term: &Term<Listener>,
        first_shown: i32,
        row_of: impl Fn(i32) -> Option<usize>,
    ) -> Vec<ImageView> {
        let Ok(mut all) = self.shared.placements.lock() else {
            return Vec::new();
        };
        if all.is_empty() {
            return Vec::new();
        }
        let in_alt = term.mode().contains(TermMode::ALT_SCREEN);
        if !in_alt {
            all.retain(|p| !p.alt);
        }
        let history = term.history_size() as i64;
        let screen_rows = term.screen_lines() as i64;
        all.iter()
            .filter(|p| p.alt == in_alt)
            .filter_map(|p| {
                let line = i32::try_from(p.line - history).ok()?;
                let row = match row_of(line) {
                    Some(row) => row as i64,
                    // Partly scrolled out at the top.
                    None if line < first_shown => i64::from(line - first_shown),
                    None => return None,
                };
                (row + i64::from(p.rows) > 0 && row < screen_rows).then(|| ImageView {
                    image: p.image.clone(),
                    col: p.col,
                    row: i32::try_from(row).unwrap_or(0),
                    cols: p.cols,
                    rows: p.rows,
                })
            })
            .collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
        }
    }
}

fn pty_size(s: Size) -> PtySize {
    PtySize {
        rows: s.rows,
        cols: s.cols,
        pixel_width: s.cols.saturating_mul(s.cell_width),
        pixel_height: s.rows.saturating_mul(s.cell_height),
    }
}

/// Something found in the output stream that needs the cursor position.
enum StreamEvent {
    Mark(osc133::Mark),
    Gfx(gfx::Raw),
}

/// Writes queued input to the PTY. The thread ends once the session is gone and the queue is empty.
fn spawn_writer(
    mut writer: Box<dyn Write + Send>,
) -> Result<(mpsc::Sender<Vec<u8>>, Arc<AtomicUsize>), SessionError> {
    let (input, queue) = mpsc::channel::<Vec<u8>>();
    let queued = Arc::new(AtomicUsize::new(0));
    let waiting = queued.clone();
    std::thread::Builder::new()
        .name("mahzenterm-pty-writer".into())
        .spawn(move || {
            for bytes in queue {
                let _ = writer.write_all(&bytes);
                let _ = writer.flush();
                waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
            }
        })
        .map_err(|e| SessionError::Pty(e.to_string()))?;
    Ok((input, queued))
}

/// Show what a program sent inside a synchronized update (mode 2026) once the update takes longer than allowed. A
/// program that is stopped in the middle of a frame never ends it, and the parser alone would hold back everything that
/// follows, the shell's next prompt included. One such thread runs at a time, only while an update is open.
fn watch_sync(
    term: Arc<Mutex<Term<Listener>>>,
    parser: Arc<Mutex<Processor>>,
    shared: Arc<Shared>,
    watching: Arc<AtomicBool>,
) {
    let flag = watching.clone();
    let started = std::thread::Builder::new()
        .name("mahzenterm-sync".into())
        .spawn(move || loop {
            let wait = {
                let mut t = term.lock().unwrap_or_else(|p| p.into_inner());
                let mut parser = parser.lock().unwrap_or_else(|p| p.into_inner());
                let wait = parser
                    .sync_timeout()
                    .sync_timeout()
                    .map(|end| end.saturating_duration_since(Instant::now()));
                match wait {
                    Some(wait) if !wait.is_zero() => wait,
                    over => {
                        if over.is_some() {
                            shared.thaw(&mut t);
                            parser.stop_sync(&mut *t);
                            shared.generation.fetch_add(1, Ordering::AcqRel);
                        }
                        // Cleared under the parser lock, so the reader cannot miss that nobody watches any more.
                        watching.store(false, Ordering::Release);
                        drop(parser);
                        drop(t);
                        if over.is_some() {
                            shared.notify();
                        }
                        return;
                    }
                }
            };
            std::thread::sleep(wait);
        });
    if started.is_err() {
        flag.store(false, Ordering::Release);
    }
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    term: Arc<Mutex<Term<Listener>>>,
    shared: Arc<Shared>,
) {
    std::thread::Builder::new()
        .name("mahzenterm-pty-reader".into())
        .spawn(move || {
            let parser_shared: Arc<Mutex<Processor>> = Arc::new(Mutex::new(Processor::new()));
            let watching = Arc::new(AtomicBool::new(false));
            let mut scanner = Scanner::default();
            let mut gfx_scanner = gfx::Scanner::default();
            let mut kitty = Kitty::default();
            let mut buf = vec![0u8; 64 * 1024];
            let mut governor = Governor::new(Instant::now());
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let began = Instant::now();
                        let marks = scanner.scan(&buf[..n]);
                        if let Some(report) = scanner.take_cwd() {
                            if let Ok(mut c) = shared.cwd.lock() {
                                *c = Some(report);
                            }
                        }
                        // Marks and graphics commands are applied in stream order, each just after its terminator.
                        let mut events: Vec<(usize, StreamEvent)> = marks
                            .into_iter()
                            .map(|(end, m)| (end, StreamEvent::Mark(m)))
                            .chain(
                                gfx_scanner
                                    .scan(&buf[..n])
                                    .into_iter()
                                    .map(|(end, g)| (end, StreamEvent::Gfx(g))),
                            )
                            .collect();
                        events.sort_by_key(|(end, _)| *end);
                        {
                            let mut t = term.lock().unwrap_or_else(|p| p.into_inner());
                            let mut parser =
                                parser_shared.lock().unwrap_or_else(|p| p.into_inner());
                            shared.thaw(&mut t);
                            shared.generation.fetch_add(1, Ordering::AcqRel);
                            if let Ok(mut at) = shared.last_output.lock() {
                                *at = Instant::now();
                            }
                            let mut from = 0;
                            for (end, ev) in events {
                                // Feed the parser up to the event so the cursor is where the program meant it.
                                parser.advance(&mut *t, &buf[from..end]);
                                from = end;
                                shared.settle_history(&mut t);
                                match ev {
                                    StreamEvent::Mark(mark) => {
                                        if matches!(mark, osc133::Mark::CommandDone(_)) {
                                            Shared::restore_modes(&mut t, &mut parser);
                                        }
                                        shared.record_mark(&t, mark);
                                    }
                                    StreamEvent::Gfx(raw) => {
                                        let out = match raw {
                                            gfx::Raw::Kitty(text) => kitty.handle(&text),
                                            gfx::Raw::Iterm(text) => gfx::iterm(
                                                &text,
                                                t.columns() as u32,
                                                t.screen_lines() as u32,
                                            ),
                                            gfx::Raw::Sixel(text) => gfx::sixel_outcome(&text),
                                        };
                                        if let Some(reply) = out.reply {
                                            shared.write(&reply);
                                        }
                                        shared.apply_graphics(&mut t, &mut parser, out.action);
                                    }
                                }
                            }
                            parser.advance(&mut *t, &buf[from..n]);
                            shared.settle_history(&mut t);
                            if parser.sync_timeout().sync_timeout().is_some()
                                && !watching.swap(true, Ordering::AcqRel)
                            {
                                watch_sync(
                                    term.clone(),
                                    parser_shared.clone(),
                                    shared.clone(),
                                    watching.clone(),
                                );
                            }
                        }
                        shared.notify();
                        // No lock is held here: the pause stalls only a program that writes without end.
                        let done = Instant::now();
                        if let Some(pause) = governor.worked(done - began, done) {
                            std::thread::sleep(pause);
                        }
                    }
                }
            }
            shared.exited.store(true, Ordering::Release);
            shared.notify();
        })
        .ok();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn run(script: &str, size: Size) -> Session {
        let opts = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
            ..SpawnOptions::default()
        };
        Session::spawn(opts, size, || {}).expect("spawn")
    }

    fn wait_for(s: &Session, pred: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let snap = s.snapshot();
            if pred(&snap) || Instant::now() > end {
                return snap;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn clearing_a_selection_that_does_not_exist_wakes_nobody() {
        // It runs on every key press: a wake here draws an unchanged picture and delays the echo by a frame.
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        let opts = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]),
            ..SpawnOptions::default()
        };
        let s = Session::spawn(opts, Size::new(20, 5), move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
        .expect("spawn");
        let _ = s.snapshot(); // re-arm the wake
        s.select_clear();
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        s.select_start(1, 0, false);
        let _ = s.snapshot();
        let before = wakes.load(Ordering::SeqCst);
        s.select_clear();
        assert_eq!(wakes.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn packed_history_comes_back_exactly_when_it_is_needed() {
        let s = run(
            "i=0; while [ $i -lt 300 ]; do printf '\\033[3%dmline %d\\033[0m 漢字 e\\314\\201 end\\n' $((i % 7 + 1)) $i; i=$((i+1)); done; printf '\\033]8;;http://x.org\\007link\\033]8;;\\007\\n'; sleep 1; printf 'later\\n'; sleep 5",
            Size::new(60, 10),
        );
        wait_for(&s, |s| (0..s.rows).any(|y| s.row_text(y).contains("link")));
        let all = |s: &Session| {
            s.scroll(10_000);
            let top = s.snapshot();
            s.scroll(-150);
            let middle = s.snapshot();
            s.scroll_to_bottom();
            (format!("{:?}", top.cells), format!("{:?}", middle.cells))
        };
        let before = all(&s);
        s.compaction()();
        assert!(s.is_compacted());
        let _ = s.snapshot();
        assert!(
            s.is_compacted(),
            "the screen alone does not need the history"
        );
        assert_eq!(all(&s), before);
        assert!(!s.is_compacted());

        // New output after packing: nothing is lost and nothing panics.
        s.compaction()();
        wait_for(&s, |s| (0..s.rows).any(|y| s.row_text(y).contains("later")));
        assert!(!s.is_compacted());
        assert_eq!(s.search("line 7", false).1, 11);
    }

    #[test]
    fn history_is_not_packed_while_the_user_looks_at_it_and_survives_a_resize() {
        let s = run(
            "i=0; while [ $i -lt 100 ]; do echo row $i; i=$((i+1)); done; sleep 5",
            Size::new(40, 10),
        );
        wait_for(&s, |s| {
            (0..s.rows).any(|y| s.row_text(y).contains("row 99"))
        });
        s.scroll(5);
        s.compaction()();
        assert!(!s.is_compacted());
        s.scroll_to_bottom();
        s.compaction()();
        assert!(s.is_compacted());
        s.resize(Size::new(20, 6));
        s.scroll(10_000);
        let top = s.snapshot();
        assert!((0..top.rows).any(|y| top.row_text(y).contains("row 0")));
    }

    #[test]
    fn plain_urls_are_found_and_trimmed() {
        let line = chars("see (https://example.com/a_(b)). ok");
        let (a, b) = scan_url(&line, 12).expect("url");
        assert_eq!(
            line[a..=b].iter().collect::<String>(),
            "https://example.com/a_(b)"
        );
        let line = chars("go to http://x.org/p?q=1, then");
        let (a, b) = scan_url(&line, 8).expect("url");
        assert_eq!(line[a..=b].iter().collect::<String>(), "http://x.org/p?q=1");
        assert!(scan_url(&line, 0).is_none());
        assert!(scan_url(&chars("javascript:alert(1)"), 3).is_none());
        assert!(scan_url(&chars("file:///etc/passwd"), 3).is_none());
        assert!(scan_url(&chars("https://"), 3).is_none());
    }

    #[test]
    fn only_safe_schemes_open() {
        assert!(is_openable("HTTPS://a.b"));
        assert!(is_openable("mailto:me@x.org"));
        assert!(!is_openable("file:///etc/passwd"));
        assert!(!is_openable("javascript:1"));
    }

    /// A 2x2 RGB image (red, green / blue, white) as a Kitty transmit-and-display command.
    const KITTY_2X2: &str = "\\033_Ga=T,f=24,s=2,v=2,i=5;/wAAAP8AAAD/////\\033\\\\";

    #[test]
    fn kitty_images_are_placed_at_the_cursor_and_scroll_with_the_text() {
        // The test sets the cell size after spawn, so the image is sized by the 9x18 default: one cell.
        let s = run(
            &format!("printf 'ab'; printf '{KITTY_2X2}'; printf 'X'; sleep 3"),
            Size::new(20, 4),
        );
        let snap = wait_for(&s, |p| !p.images.is_empty() && p.row_text(1).contains('X'));
        assert_eq!(snap.images.len(), 1, "one image placed");
        let img = &snap.images[0];
        assert_eq!((img.image.width, img.image.height), (2, 2));
        assert_eq!(&img.image.rgba[..4], &[255, 0, 0, 255], "red first");
        assert_eq!(
            (img.col, img.row),
            (2, 0),
            "where the cursor was, after `ab`"
        );
        assert_eq!((img.cols, img.rows), (1, 1));
        // The cursor moved to the line below the image before `X` was printed.
        assert!(snap.row_text(1).contains('X'), "{}", snap.row_text(1));
    }

    #[test]
    fn sixel_images_are_placed_and_the_text_after_them_survives() {
        // 4x6 green block, then text on the line below it.
        let s = run(
            "printf 'ab'; printf '\\033P0;1q\"1;1;4;6#1;2;0;100;0#1~~~~\\033\\\\'; printf 'Z'; sleep 3",
            Size::new(20, 4),
        );
        let snap = wait_for(&s, |p| !p.images.is_empty() && p.row_text(1).contains('Z'));
        assert_eq!(snap.images.len(), 1);
        let img = &snap.images[0];
        assert_eq!((img.image.width, img.image.height), (4, 6));
        assert_eq!(&img.image.rgba[..4], &[0, 255, 0, 255]);
        assert_eq!((img.col, img.row), (2, 0));
        assert!(snap.row_text(1).contains('Z'), "{}", snap.row_text(1));
    }

    #[test]
    fn showing_the_same_image_id_again_replaces_the_placement() {
        // Three frames with id 5 (an animation) and one image without an id.
        let frame = |v: &str| format!("printf '{}'; ", KITTY_2X2.replace("/wAAAP8AAAD/////", v));
        let s = run(
            &format!(
                "{}{}{}printf '\\033_Ga=T,f=24,s=1,v=1;/wAA\\033\\\\'; sleep 3",
                frame("/wAAAP8AAAD/////"),
                frame("AP8AAP8AAP8AAP8A"),
                frame("AAD/AAD/AAD/AAD/")
            ),
            Size::new(30, 8),
        );
        wait_for(&s, |p| p.images.len() >= 2);
        std::thread::sleep(std::time::Duration::from_millis(100));
        let snap = s.snapshot();
        assert_eq!(
            snap.images.len(),
            2,
            "the three id-5 frames are one placement, plus the image without an id"
        );
        let _ = snap;
    }

    #[test]
    fn kitty_queries_are_answered_on_the_pty() {
        // The terminal is put in raw mode so the reply (no newline) reaches `dd`; `od` makes it visible.
        let s = run(
            "stty raw -echo; printf '\\033_Ga=q,i=31,f=32,s=1,v=1;AAAAAA==\\033\\\\'; dd bs=1 count=12 2>/dev/null | od -An -c; sleep 3",
            Size::new(60, 6),
        );
        let snap = wait_for(&s, |p| (0..6).any(|r| p.row_text(r).contains("O   K")));
        let text: Vec<String> = (0..6).map(|r| snap.row_text(r)).collect();
        assert!(text.iter().any(|l| l.contains("O   K")), "{text:?}");
        assert!(snap.images.is_empty(), "a query places nothing");
    }

    #[test]
    fn shell_marks_give_the_command_its_status_and_the_lines_can_be_read() {
        let s = run(
            "printf '\\033]133;A\\007$ \\033]133;B\\007make test\\r\\n\\033]133;C\\007boom\\r\\n\\033]133;D;2\\007end'; sleep 3",
            Size::new(40, 6),
        );
        wait_for(&s, |p| (0..6).any(|r| p.row_text(r).contains("end")));
        let done = s.take_commands();
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!(
            (done[0].command.as_str(), done[0].exit),
            ("make test", Some(2))
        );
        assert!(s.take_commands().is_empty(), "taken once");
        assert!(s.recent_lines(100).iter().any(|(_, l)| l == "boom"));
    }

    #[test]
    fn osc7_cwd_is_kept_for_local_hosts_only() {
        let s = run(
            "printf '\\033]7;file://thishost/tmp/a%%20b\\007ok'; sleep 3",
            Size::new(40, 5),
        );
        wait_for(&s, |p| p.row_text(0).contains("ok"));
        assert_eq!(s.reported_cwd("thishost").as_deref(), Some("/tmp/a b"));
        assert_eq!(s.reported_cwd("THISHOST").as_deref(), Some("/tmp/a b"));
        assert_eq!(
            s.reported_cwd("other"),
            None,
            "a report from another host is a remote path"
        );
    }

    #[test]
    fn a_program_that_asks_for_the_mouse_gets_reports_and_only_then() {
        use crate::mouse::{MouseKind, MouseLevel};
        // The program writes whatever it receives to a file, after asking for clicks in the SGR encoding.
        let out = std::env::temp_dir().join(format!("mz-mouse-{}", std::process::id()));
        let script = format!(
            "printf '\\033[?1000h\\033[?1006h'; stty raw -echo; dd bs=1 count=9 of={} 2>/dev/null; sleep 1",
            out.display()
        );
        let s = run(&script, Size::new(30, 3));
        let snap = wait_for(&s, |p| p.mouse != MouseLevel::Off);
        assert_eq!(snap.mouse, MouseLevel::Click);
        assert_eq!(s.mouse_level(), MouseLevel::Click);
        assert!(s.send_mouse(MouseKind::Press, 4, 2));
        assert!(
            !s.send_mouse(MouseKind::Move, 4, 2),
            "moves were not asked for"
        );
        let end = Instant::now() + Duration::from_secs(5);
        while std::fs::read(&out).map_or(true, |b| b.len() < 9) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::read(&out).unwrap_or_default(), b"\x1b[<0;5;3M");
        let _ = std::fs::remove_file(&out);
        // A plain shell never asked: nothing is sent.
        let plain = run("sleep 2", Size::new(30, 3));
        assert_eq!(plain.mouse_level(), MouseLevel::Off);
        assert!(!plain.send_mouse(MouseKind::Press, 0, 0));
    }

    #[test]
    fn extra_environment_reaches_the_child() {
        let opts = SpawnOptions {
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf 'v=%s' \"$MZ_PROFILE_TEST\"; sleep 3".into(),
            ]),
            env: vec![("MZ_PROFILE_TEST".into(), "work".into())],
            ..SpawnOptions::default()
        };
        let s = Session::spawn(opts, Size::new(30, 3), || {}).expect("spawn");
        let snap = wait_for(&s, |p| p.row_text(0).contains("v="));
        assert!(
            snap.row_text(0).starts_with("v=work"),
            "{}",
            snap.row_text(0)
        );
    }

    #[test]
    fn link_at_reads_the_screen_and_osc8() {
        let s = run(
            "printf 'a https://rust-lang.org b\\n\\033]8;;https://osc8.example\\033\\\\click\\033]8;;\\033\\\\ end'; sleep 3",
            Size::new(40, 5),
        );
        let snap = wait_for(&s, |p| p.row_text(1).contains("end"));
        let plain = snap.link_at(6, 0).expect("plain url");
        assert_eq!((plain.start, plain.end), (2, 22));
        assert_eq!(plain.url, "https://rust-lang.org");
        let osc = snap.link_at(1, 1).expect("osc 8 link");
        assert_eq!(
            (osc.start, osc.end, osc.url.as_str()),
            (0, 4, "https://osc8.example")
        );
        assert!(snap.link_at(30, 0).is_none());
    }

    #[test]
    fn token_at_returns_the_word_under_a_cell() {
        let s = run(
            "printf 'error at src/main.rs:12:5: bad\n'; sleep 3",
            Size::new(40, 5),
        );
        let snap = wait_for(&s, |p| p.row_text(0).contains("bad"));
        assert_eq!(snap.token_at(12, 0).as_deref(), Some("src/main.rs:12:5:"));
        assert_eq!(snap.token_at(0, 0).as_deref(), Some("error"));
        assert!(snap.token_at(8, 0).is_none(), "a gap between words");
        assert!(snap.token_at(39, 4).is_none());
    }

    #[test]
    fn search_marks_matches_and_steps_through_them() {
        let s = run(
            "printf 'foo bar\\nbaz Foo\\nfoo.x'; sleep 3",
            Size::new(20, 5),
        );
        wait_for(&s, |p| p.row_text(2) == "foo.x");
        // Smart case: lowercase query ignores case; the '.' is literal.
        assert_eq!(s.search("foo", false), (3, 3));
        let snap = s.snapshot();
        assert_eq!(snap.cell(0, 2).mark, Mark::Current);
        assert_eq!(snap.cell(4, 1).mark, Mark::Found);
        assert_eq!(snap.cell(4, 0).mark, Mark::None);
        assert_eq!(s.search_step(true), (1, 3));
        assert_eq!(s.snapshot().cell(0, 0).mark, Mark::Current);
        assert_eq!(s.search_step(false), (3, 3));
        assert_eq!(s.search("Foo", false), (1, 1));
        assert_eq!(s.search("foo.", false), (1, 1));
        assert_eq!(s.search("zzz", false), (0, 0));
        assert_eq!(s.search("fo+\\.x", true), (1, 1), "regex mode");
        assert_eq!(
            s.search("fo(", true),
            (0, 0),
            "a broken pattern finds nothing"
        );
        assert!(s.search_status().is_none());
        s.search_clear();
        assert!(s.search_status().is_none());
        assert_eq!(s.snapshot().cell(0, 0).mark, Mark::None);
        // Whole words: `foo` in `foo.x` still counts (a dot ends a word), `fo` never does.
        assert_eq!(s.search_opts("foo", false, true), (3, 3));
        assert_eq!(s.search_opts("fo", false, true), (0, 0));
        assert_eq!(
            s.search("fo", false),
            (3, 3),
            "without the option fragments match"
        );
        s.search_clear();
    }

    #[test]
    fn osc52_copy_is_held_for_the_ui() {
        // "hello" in base64 is aGVsbG8=
        let s = run(
            "printf '\\033]52;c;aGVsbG8=\\007'; sleep 3",
            Size::new(20, 3),
        );
        let end = Instant::now() + Duration::from_secs(5);
        let mut got = None;
        while got.is_none() && Instant::now() < end {
            got = s.take_clipboard_request();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(got.as_deref(), Some("hello"));
        assert!(s.take_clipboard_request().is_none());
    }

    #[test]
    fn prompt_marks_allow_jumping_and_report_exit_status() {
        let s = run(
            "for i in 1 2 3; do printf '\\033]133;A\\007prompt%s\\n' $i; seq 1 20; printf '\\033]133;D;%s\\007' $i; done; printf end; sleep 3",
            Size::new(20, 6),
        );
        wait_for(&s, |p| {
            p.row_text(5).contains("end") || p.row_text(4).contains("end")
        });
        assert!(s.has_prompts());
        assert_eq!(s.last_exit(), Some(3));
        assert!(s.jump_prompt(true));
        assert_eq!(s.snapshot().row_text(0), "prompt3");
        assert!(s.jump_prompt(true));
        assert_eq!(s.snapshot().row_text(0), "prompt2");
        assert!(s.jump_prompt(false));
        assert_eq!(s.snapshot().row_text(0), "prompt3");
        assert!(
            s.jump_prompt(false),
            "past the last prompt returns to the bottom"
        );
        assert_eq!(s.snapshot().display_offset, 0);
        assert!(s.jump_prompt(true) && s.jump_prompt(true) && s.jump_prompt(true));
        assert!(!s.jump_prompt(true), "nothing above the first prompt");
    }

    #[test]
    fn prints_child_output() {
        let s = run("printf 'hello'", Size::new(40, 5));
        let snap = wait_for(&s, |p| p.row_text(0) == "hello");
        assert_eq!(snap.row_text(0), "hello");
    }

    #[test]
    fn ansi_colors_are_resolved() {
        let s = run("printf '\\033[31mR\\033[0m'", Size::new(40, 5));
        let snap = wait_for(&s, |p| p.cell(0, 0).ch == 'R');
        assert_eq!(snap.cell(0, 0).fg, Palette::default().ansi[1]);
    }

    #[test]
    fn palette_can_be_switched_while_running() {
        let s = run("printf '\\033[31mR'; sleep 3", Size::new(40, 5));
        wait_for(&s, |p| p.cell(0, 0).ch == 'R');
        let mut pal = Palette::default();
        pal.ansi[1] = Rgb(1, 2, 3);
        pal.bg = Rgb(9, 8, 7);
        pal.cursor = Rgb(4, 5, 6);
        s.set_palette(pal);
        let snap = s.snapshot();
        assert_eq!(snap.cell(0, 0).fg, Rgb(1, 2, 3));
        assert_eq!(snap.bg, Rgb(9, 8, 7));
        assert_eq!(snap.cursor_color, Rgb(4, 5, 6));
    }

    fn screen_text(snap: &Snapshot) -> String {
        (0..snap.rows)
            .map(|r| snap.row_text(r))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn input_round_trips_through_the_pty() {
        let s = run("read x; printf \"got:$x\"", Size::new(40, 5));
        s.write(b"abc\r");
        let snap = wait_for(&s, |p| screen_text(p).contains("got:abc"));
        assert!(
            screen_text(&snap).contains("got:abc"),
            "screen: {:?}",
            screen_text(&snap)
        );
    }

    #[test]
    fn resize_changes_snapshot_dimensions() {
        let s = run("sleep 5", Size::new(40, 5));
        s.resize(Size::new(80, 10));
        let snap = s.snapshot();
        assert_eq!((snap.cols, snap.rows), (80, 10));
    }

    #[test]
    fn exit_is_reported() {
        let s = run("true", Size::new(40, 5));
        let end = Instant::now() + Duration::from_secs(5);
        while !s.exited() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.exited());
    }

    #[test]
    fn missing_program_is_an_error_not_a_panic() {
        let opts = SpawnOptions {
            command: Some(vec!["/nonexistent/shell".into()]),
            ..SpawnOptions::default()
        };
        assert!(Session::spawn(opts, Size::new(10, 3), || {}).is_err());
    }

    #[test]
    fn writing_to_a_program_that_does_not_read_never_blocks_the_caller() {
        // The UI thread writes keys, mouse reports and pastes; a busy program must not freeze the window.
        let s = run("stty raw -echo; printf ready; sleep 5", Size::new(40, 5));
        wait_for(&s, |p| screen_text(p).contains("ready"));
        let began = Instant::now();
        s.paste(&"x".repeat(1 << 20));
        s.write(b"y");
        let _ = s.snapshot();
        assert!(
            began.elapsed() < Duration::from_secs(1),
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn paste_strips_escape_characters() {
        let s = run("cat", Size::new(40, 5));
        s.paste("a\x1bb");
        let snap = wait_for(&s, |p| screen_text(p).contains("ab"));
        assert!(screen_text(&snap).contains("ab"));
    }

    #[test]
    fn selection_copies_text_and_marks_cells() {
        let s = run("printf 'hello world'; sleep 3", Size::new(40, 5));
        wait_for(&s, |p| p.row_text(0) == "hello world");
        s.select_start(0, 0, false);
        s.select_update(4, 0);
        assert_eq!(s.selection_text().as_deref(), Some("hello"));
        let snap = s.snapshot();
        assert!(snap.cell(0, 0).selected && snap.cell(4, 0).selected);
        assert!(!snap.cell(5, 0).selected);
        s.select_clear();
        assert_eq!(s.selection_text(), None);
    }

    #[test]
    fn double_click_selects_a_word() {
        let s = run("printf 'foo bar baz'; sleep 3", Size::new(40, 5));
        wait_for(&s, |p| p.row_text(0) == "foo bar baz");
        s.select_word(5, 0);
        assert_eq!(s.selection_text().as_deref(), Some("bar"));
    }

    #[test]
    fn scrollback_is_reachable_and_snapshot_follows() {
        let s = run("seq 1 100; sleep 3", Size::new(20, 5));
        wait_for(&s, |p| screen_text(p).contains("100"));
        let bottom = s.snapshot();
        assert_eq!(bottom.display_offset, 0);
        s.scroll(10);
        let up = s.snapshot();
        assert_eq!(up.display_offset, 10);
        assert_ne!(screen_text(&up), screen_text(&bottom));
        s.scroll_to_bottom();
        assert_eq!(s.snapshot().display_offset, 0);
        assert_eq!(up.history, 96);
        s.scroll_to(usize::MAX);
        assert_eq!(s.snapshot().display_offset, 96);
        s.scroll_to(3);
        assert_eq!(s.snapshot().display_offset, 3);
    }

    #[test]
    fn wide_characters_occupy_two_cells() {
        let s = run("printf '日本x'; sleep 3", Size::new(20, 3));
        let snap = wait_for(&s, |p| p.cell(0, 0).ch == '日');
        assert!(snap.cell(0, 0).flags.wide);
        assert_eq!(snap.cell(1, 0).ch, '\0');
        assert_eq!(snap.cell(2, 0).ch, '本');
        assert_eq!(snap.cell(4, 0).ch, 'x');
    }

    #[test]
    fn dragging_backwards_selects_both_end_cells() {
        let s = run("printf 'abcdef'; sleep 5", Size::new(20, 3));
        wait_for(&s, |s| s.row_text(0) == "abcdef");
        s.select_start(4, 0, false);
        s.select_update(2, 0);
        assert_eq!(s.selection_text().as_deref(), Some("cde"));
        // Back across the start: forwards again, from the same cell.
        s.select_update(5, 0);
        assert_eq!(s.selection_text().as_deref(), Some("ef"));
    }

    #[test]
    fn a_synchronized_update_that_never_ends_does_not_freeze_the_screen() {
        let s = run(
            "printf 'before\\033[?2026h'; sleep 0.1; printf ' after'; sleep 10",
            Size::new(40, 3),
        );
        let snap = wait_for(&s, |s| s.row_text(0).contains("after"));
        assert_eq!(snap.row_text(0), "before after");
    }

    #[test]
    fn commands_and_prompts_are_still_tracked_when_the_history_is_full() {
        let s = run(
            "seq 1 10500; sleep 0.3; \
             printf '\\033]133;A\\007$ \\033]133;B\\007'; sleep 0.1; printf 'make all'; sleep 0.1; printf '\\n'; \
             printf '\\033]133;C\\007out\\n\\033]133;D;3\\007'; sleep 0.1; seq 1 40; echo end; sleep 10",
            Size::new(40, 5),
        );
        wait_for(&s, |s| (0..s.rows).any(|y| s.row_text(y) == "end"));
        let done = s.take_commands();
        assert_eq!(done.len(), 1);
        assert_eq!(
            (done[0].command.as_str(), done[0].exit),
            ("make all", Some(3))
        );
        assert!(s.jump_prompt(true));
        assert_eq!(s.snapshot().row_text(0), "$ make all");
    }

    #[test]
    fn combining_marks_reach_the_snapshot() {
        // A decomposed "ş", as macOS file names often have it.
        let s = run("printf 's\\314\\247x'; sleep 5", Size::new(10, 2));
        let snap = wait_for(&s, |s| s.row_text(0).contains('x'));
        assert_eq!(snap.row_text(0), "s\u{327}x");
    }

    #[test]
    fn the_history_limit_is_kept() {
        let opts = SpawnOptions {
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "seq 1 3000; echo end; sleep 5".into(),
            ]),
            scrollback: Some(200),
            ..SpawnOptions::default()
        };
        let s = Session::spawn(opts, Size::new(20, 5), || {}).expect("spawn");
        let snap = wait_for(&s, |s| (0..s.rows).any(|y| s.row_text(y) == "end"));
        assert_eq!(snap.history, 200);
    }

    #[test]
    fn the_wheel_moves_with_arrow_keys_on_the_alternate_screen() {
        let s = run(
            "stty raw -echo; printf '\\033[?1049hready'; dd bs=1 count=6 2>/dev/null | od -An -c; sleep 5",
            Size::new(40, 5),
        );
        wait_for(&s, |s| s.row_text(0).contains("ready"));
        s.wheel(2);
        let snap = wait_for(&s, |s| {
            s.row_text(0).contains('A') || s.row_text(1).contains('A')
        });
        let text: String = (0..5).map(|y| snap.row_text(y)).collect();
        assert_eq!(text.matches("[   A").count(), 2, "{text}");
    }

    #[test]
    fn focus_is_reported_only_when_asked_for() {
        let s = run(
            "stty raw -echo; printf 'ready'; sleep 0.4; printf '\\033[?1004hon'; dd bs=1 count=3 2>/dev/null | od -An -c; sleep 5",
            Size::new(40, 5),
        );
        wait_for(&s, |s| s.row_text(0).contains("ready"));
        s.send_focus(false);
        wait_for(&s, |s| s.row_text(0).contains("readyon"));
        s.send_focus(true);
        let has = |s: &Snapshot, t: &str| (0..s.rows).any(|y| s.row_text(y).contains(t));
        let snap = wait_for(&s, |s| has(s, "[   I"));
        assert!(has(&snap, "[   I"));
    }

    #[test]
    fn the_bell_is_noticed_once() {
        let s = run("printf 'x\\007y'; sleep 5", Size::new(10, 2));
        wait_for(&s, |s| s.row_text(0) == "xy");
        assert!(s.take_bell());
        assert!(!s.take_bell());
    }

    #[test]
    fn programs_always_get_a_utf8_locale() {
        // Without one zsh counts the bytes of a prompt like "❯" and redraws the line two columns off.
        let s = run(
            "case \"${LC_ALL:-${LC_CTYPE:-$LANG}}\" in '') echo none;; *) echo set;; esac; sleep 5",
            Size::new(20, 2),
        );
        let snap = wait_for(&s, |s| !s.row_text(0).is_empty());
        assert_eq!(snap.row_text(0), "set");
    }

    /// Runs the real thing when zsh is installed. It bites only without a locale: `env -u LANG cargo test`.
    #[test]
    fn completing_a_command_in_zsh_does_not_repeat_it() {
        if !std::path::Path::new("/bin/zsh").exists() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join(".zshrc"),
            "PROMPT='dir❯ '\nautoload -Uz compinit; compinit -u -D\nzstyle ':completion:*' menu select\n",
        )
        .expect("zshrc");
        let opts = SpawnOptions {
            command: Some(vec!["/bin/zsh".into(), "-i".into()]),
            env: vec![("ZDOTDIR".into(), dir.path().display().to_string())],
            ..SpawnOptions::default()
        };
        let s = Session::spawn(opts, Size::new(100, 24), || {}).expect("spawn");
        wait_for(&s, |s| s.row_text(0).contains('❯'));
        s.write(b"ls");
        wait_for(&s, |s| s.row_text(0).ends_with("ls"));
        s.write(b"\t");
        let snap = wait_for(&s, |s| !s.row_text(1).is_empty());
        assert_eq!(snap.row_text(0), "dir❯ ls");
    }

    /// A shell session with three commands, the middle one with 30 lines of output.
    fn with_blocks(size: Size) -> Session {
        let cmd = |name: &str, body: &str| {
            format!(
                "printf '\\033]133;A\\007$ \\033]133;B\\007{name}\\n\\033]133;C;cmdline_url={name}\\007'; {body}; \
                 printf '\\033]133;D;0\\007'; "
            )
        };
        let script = [
            cmd("one", "echo first"),
            cmd("two", "seq 1 30"),
            cmd("three", "echo third"),
            "printf '\\033]133;A\\007$ \\033]133;B\\007'; cat".to_owned(),
        ]
        .concat();
        let s = run(&script, size);
        wait_for(&s, |s| s.cursor.is_some_and(|c| s.row_text(c.row) == "$"));
        s
    }

    fn rows(s: &Session) -> Vec<String> {
        let snap = s.snapshot();
        (0..snap.rows).map(|y| snap.row_text(y)).collect()
    }

    #[test]
    fn output_is_copied_per_command() {
        let s = with_blocks(Size::new(40, 6));
        assert_eq!(s.command_output().as_deref(), Some("third"));
        assert!(
            s.jump_prompt(true),
            "the third command is on screen already"
        );
        assert_eq!(rows(&s)[0], "$ two");
        let out = s.command_output().expect("output");
        assert!(out.starts_with("1\n2\n") && out.ends_with("\n30"), "{out}");
    }

    #[test]
    fn folded_output_takes_one_row_and_comes_back() {
        let s = with_blocks(Size::new(40, 6));
        while rows(&s)[0] != "$ two" {
            assert!(s.jump_prompt(true));
        }
        assert!(s.toggle_fold());
        let folded = rows(&s);
        // Everything after the fold fits now, so the view ends at the last line.
        let at = folded.iter().position(|r| r == "$ two").expect("prompt");
        assert!(folded[at + 1].contains("30 lines folded"), "{folded:?}");
        assert_eq!(folded[at + 2..at + 5], ["$ three", "third", "$"]);
        let snap = s.snapshot();
        assert_eq!(snap.cursor.map(|c| usize::from(c.row)), Some(at + 4));

        // Selecting works on what is seen, searching opens the fold.
        s.select_start(0, at as u16 + 3, false);
        s.select_update(4, at as u16 + 3);
        assert_eq!(s.selection_text().as_deref(), Some("third"));
        s.select_clear();
        assert!(!s.unfold_at(at as u16));
        assert_eq!(s.search("17", false).1, 1);
        assert!(rows(&s).iter().any(|r| r == "17"));
        s.search_clear();
    }

    #[test]
    fn a_click_unfolds_and_scrolling_skips_the_fold() {
        let s = with_blocks(Size::new(40, 6));
        while rows(&s)[0] != "$ two" {
            assert!(s.jump_prompt(true));
        }
        assert!(s.toggle_fold());
        s.scroll(100);
        assert_eq!(rows(&s)[..4], ["$ one", "first", "$ two", &rows(&s)[3]]);
        s.scroll(-100);
        assert_eq!(s.snapshot().display_offset, 0);
        let row = rows(&s).iter().position(|r| r.contains("folded")).unwrap();
        assert!(s.unfold_at(row as u16));
        s.scroll_to_bottom();
        assert_eq!(rows(&s)[..3], ["28", "29", "30"]);
    }

    #[test]
    fn blocks_survive_a_change_of_width() {
        let s = with_blocks(Size::new(40, 6));
        s.resize(Size::new(4, 6));
        assert_eq!(s.command_output().as_deref(), Some("third"));
        s.resize(Size::new(40, 9));
        assert_eq!(s.command_output().as_deref(), Some("third"));
        while rows(&s)[0] != "$ two" {
            assert!(s.jump_prompt(true));
        }
        assert!(s.command_output().is_some_and(|o| o.ends_with("30")));
    }

    #[test]
    fn a_command_runs_again_only_at_a_prompt() {
        let s = with_blocks(Size::new(40, 12));
        assert!(s.rerun());
        wait_for(&s, |s| s.row_text(s.rows - 2) == "three");
        assert_eq!(rows(&s)[9..], ["$ three", "three", ""]);
        let busy = run(
            "printf '\\033]133;A\\007$ \\033]133;B\\007x\\n\\033]133;C\\007out\\n\\033]133;D\\007\\033]133;A\\007$ \\033]133;C;cmdline_url=y\\007busy'; sleep 5",
            Size::new(40, 6),
        );
        wait_for(&busy, |s| {
            (0..s.rows).any(|y| s.row_text(y).contains("busy"))
        });
        assert!(!busy.rerun());
    }

    #[test]
    fn the_enhanced_keyboard_is_offered_and_ends_with_the_command() {
        let s = run(
            "stty raw -echo; printf '\\033[>1u\\033[?1000hready'; dd bs=1 count=7 2>/dev/null | od -An -c; printf '\\033]133;D;1\\007done'; sleep 5",
            Size::new(60, 5),
        );
        let has = |s: &Snapshot, t: &str| (0..s.rows).any(|y| s.row_text(y).contains(t));
        wait_for(&s, |s| has(s, "ready"));
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let enter = KeyInput {
            legacy: (Key::Enter, shift),
            key: Key::Enter,
            mods: shift,
            text: None,
        };
        assert!(!s.send_input(&enter, KeyAction::Release));
        assert!(s.send_input(&enter, KeyAction::Press));
        let snap = wait_for(&s, |s| has(s, "done"));
        assert!(has(&snap, "[   1   3   ;   2   u"));
        assert_eq!(snap.mouse, crate::mouse::MouseLevel::Off);
        assert!(!s
            .term_packed()
            .mode()
            .intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
    }

    #[test]
    fn underlines_keep_their_style_and_colour() {
        let s = run(
            "printf '\\033[4:3m\\033[58:2::255:0:0mab\\033[0m\\033[4mc'; sleep 5",
            Size::new(10, 2),
        );
        let snap = wait_for(&s, |s| s.row_text(0) == "abc");
        let (a, c) = (snap.cell(0, 0), snap.cell(2, 0));
        assert_eq!(a.flags.underline, Underline::Curly);
        assert_eq!(a.underline_color, Some(Rgb(255, 0, 0)));
        assert_eq!(
            (c.flags.underline, c.underline_color),
            (Underline::Single, None)
        );
    }

    #[test]
    fn the_minimum_contrast_applies_to_text_only() {
        let s = run(
            "printf '\\033[38;2;20;20;30mab\\342\\226\\210'; sleep 5",
            Size::new(10, 2),
        );
        s.set_minimum_contrast(4.5);
        let snap = wait_for(&s, |s| s.row_text(0).starts_with("ab"));
        let (text, block) = (snap.cell(0, 0), snap.cell(2, 0));
        assert!(crate::palette::contrast(text.fg, text.bg) >= 4.5);
        assert_eq!(block.fg, Rgb(20, 20, 30));
    }

    #[test]
    fn only_pastes_that_would_run_are_questioned() {
        let plain = run("printf 'ready'; sleep 5", Size::new(20, 2));
        wait_for(&plain, |s| s.row_text(0) == "ready");
        assert!(plain.paste_runs_commands("a\nb"));
        assert!(!plain.paste_runs_commands("a b"));
        let bracketed = run("printf '\\033[?2004hready'; sleep 5", Size::new(20, 2));
        wait_for(&bracketed, |s| s.row_text(0) == "ready");
        assert!(!bracketed.paste_runs_commands("a\nb"));
    }

    /// Start `shell` with integration and an empty configuration, and run a command in it.
    fn integrated(shell: &str) -> Option<Session> {
        if !std::path::Path::new(shell).exists() {
            return None;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().display().to_string();
        std::fs::write(dir.path().join(".zshrc"), "PROMPT='z> '\nMINE=yes\n").expect("zshrc");
        std::fs::write(dir.path().join(".bashrc"), "PS1='b> '\nMINE=yes\n").expect("bashrc");
        let opts = SpawnOptions {
            command: Some(vec![shell.into(), "-i".into()]),
            env: vec![("HOME".into(), path.clone()), ("ZDOTDIR".into(), path)],
            shell_integration: true,
            ..SpawnOptions::default()
        };
        let s = Session::spawn(opts, Size::new(60, 12), || {}).expect("spawn");
        wait_for(&s, |s| {
            (0..s.rows).any(|y| s.row_text(y).ends_with("> ".trim_end()))
        });
        s.write(b"echo \"$MINE\" '\xc5\x9f;%'; false\r");
        wait_for(&s, |_| s.last_exit() == Some(1));
        Some(s)
    }

    #[test]
    fn zsh_marks_its_commands_without_any_setup() {
        let Some(s) = integrated("/bin/zsh") else {
            return;
        };
        assert_eq!(s.command_output().as_deref(), Some("yes ş;%"));
        let done = s.take_commands();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].command, "echo \"$MINE\" 'ş;%'; false");
    }

    #[test]
    fn bash_marks_its_prompts_without_any_setup() {
        let Some(s) = integrated("/bin/bash") else {
            return;
        };
        assert!(s.has_prompts());
        assert!(rows(&s).iter().any(|r| r == "yes ş;%"));
    }
}
