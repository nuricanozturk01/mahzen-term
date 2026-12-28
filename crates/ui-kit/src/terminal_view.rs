//! Canvas-based terminal grid renderer.
//!
//! First-generation renderer: cell backgrounds and box drawing on an Iced canvas, cached per row until it changes,
//! and the text in a widget of its own above it. Canvas text carries no clip rectangle (iced 0.14), so the CPU
//! renderer would draw every row again whenever any part of the window changed.
//! It is deliberately simple; M1 measures it against the performance budget (PLAN.md section 1)
//! before a glyph-atlas renderer replaces it.

use crate::glyphs;
use iced::advanced::text::Renderer as _;
use iced::advanced::{layout, renderer, widget, Layout, Renderer as _, Widget};
use iced::mouse;
use iced::widget::canvas::{self, Cache, Frame, Geometry, Path, Stroke};
use iced::{
    alignment, font, Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme,
};
use mahzenterm_term::session::{CursorShapeKind, LinkSpan, Mark};
use mahzenterm_term::{Rgb, Snapshot, Underline};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Image handles by image id: building a handle uploads (or decodes) the pixels, so it is done once per image.
fn image_handle(image: &mahzenterm_term::gfx::Image) -> iced::widget::image::Handle {
    static CACHE: OnceLock<Mutex<HashMap<u64, iced::widget::image::Handle>>> = OnceLock::new();
    /// Most handles kept; a terminal rarely shows more images than this at once.
    const MAX: usize = 64;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = cache.lock() else {
        return iced::widget::image::Handle::from_rgba(
            image.width,
            image.height,
            image.rgba.clone(),
        );
    };
    if map.len() >= MAX && !map.contains_key(&image.id) {
        map.clear();
    }
    map.entry(image.id)
        .or_insert_with(|| {
            iced::widget::image::Handle::from_rgba(image.width, image.height, image.rgba.clone())
        })
        .clone()
}

/// Cell geometry derived from the font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub font_size: f32,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Metrics {
    /// Monospace advance is ~0.6 em for the common fonts; line height 1.3 em.
    pub fn for_font_size(font_size: f32) -> Self {
        Self {
            font_size,
            cell_width: (font_size * crate::fonts::ADVANCE_EM).round(),
            cell_height: (font_size * 1.3).round(),
        }
    }

    /// Font size to draw text with so the glyph advance equals the (whole pixel) cell width exactly. Drawing at
    /// `font_size` lets every character drift by the rounding error, which overlaps long runs of text.
    pub fn glyph_size(&self) -> f32 {
        self.cell_width / crate::fonts::ADVANCE_EM
    }

    /// Whole cells that fit into `size`.
    pub fn grid_for(&self, size: Size) -> (u16, u16) {
        let cols = ((size.width / self.cell_width).floor().clamp(1.0, 1000.0) as u16).max(1);
        let rows = ((size.height / self.cell_height).floor().clamp(1.0, 1000.0) as u16).max(1);
        (cols, rows)
    }
}

/// Colours of the highlights drawn over cell backgrounds.
#[derive(Debug, Clone, Copy)]
struct Marks {
    selection: Rgb,
    found: Rgb,
    current: Rgb,
}

fn cell_bg(c: &mahzenterm_term::Cell, m: Marks) -> Rgb {
    match c.mark {
        Mark::Current => m.current,
        Mark::Found => m.found,
        Mark::None if c.selected => m.selection,
        Mark::None => c.bg,
    }
}

fn color(c: Rgb) -> Color {
    Color::from_rgb8(c.0, c.1, c.2)
}

/// User interaction reported by the widget, in grid coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewAction {
    /// The wheel turned by this many lines; positive goes back in history.
    Scroll(i32),
    /// The wheel turned over a program that asked for mouse reports, by this many lines (positive is up).
    Wheel {
        lines: i32,
        col: u16,
        row: u16,
    },
    /// Left button pressed; `clicks` is 1, 2 or 3 for single/double/triple click.
    Press {
        col: u16,
        row: u16,
        clicks: u8,
    },
    Drag {
        col: u16,
        row: u16,
    },
    /// The pointer is held above or below the pane while selecting: scroll by this many lines (positive is up) and
    /// select up to this cell.
    DragScroll {
        lines: i32,
        col: u16,
        row: u16,
    },
    Release,
    /// Right click: copy the selection.
    Copy,
    /// The scrollbar was dragged: show the screen this many lines back.
    ScrollTo(usize),
    /// The program on the screen asked for mouse reports: this is the pointer event to send it (Shift held keeps
    /// the terminal's own selection and scrolling).
    Mouse {
        kind: mahzenterm_term::MouseKind,
        col: u16,
        row: u16,
    },
    /// Ctrl/Cmd+click on a link: the target to open.
    OpenLink(String),
    /// Ctrl/Cmd+click on plain text that is not a URL: the word under the pointer (maybe a `file:line`).
    OpenToken {
        token: String,
        col: u16,
        row: u16,
    },
}

/// Interaction state kept by the canvas between events.
#[derive(Debug, Default)]
pub struct Interaction {
    dragging: bool,
    /// Ctrl (Cmd on macOS) is held: links are live.
    command: bool,
    /// Shift is held: the terminal keeps the mouse even when a program asked for it.
    shift: bool,
    /// Link under the pointer while `command` is held.
    hover: Option<LinkSpan>,
    last_click: Option<(std::time::Instant, u16, u16, u8)>,
    /// The scrollbar thumb is being dragged, held this far below its top.
    scrollbar: Option<f32>,
    /// The right button was used to copy: the program must not see it being released.
    copied: bool,
    /// Part of a line the wheel has turned so far: a trackpad reports a few pixels at a time.
    wheel: f32,
    /// The cell last reported while the pointer moved; moving inside it is not news.
    last_cell: Option<(u16, u16)>,
    /// Lines to scroll per step while a selection is dragged past the top (positive) or bottom edge.
    edge: i32,
    /// When the next such step is due.
    next_step: Option<std::time::Instant>,
}

/// Time between two scroll steps of a selection held past an edge.
const EDGE_STEP: std::time::Duration = std::time::Duration::from_millis(40);

/// Lines per step for a pointer at `y` in a pane `height` tall: none inside, more the further out.
fn edge_speed(y: f32, height: f32, line: f32) -> i32 {
    let out = if y < 0.0 {
        -y
    } else if y > height {
        height - y
    } else {
        return 0;
    };
    let lines = (out.abs() / line).ceil().clamp(1.0, 8.0) as i32;
    if out > 0.0 {
        lines
    } else {
        -lines
    }
}

impl Interaction {
    /// Add a wheel movement of `lines`; returns the whole lines to move by now and keeps the rest.
    fn turn_wheel(&mut self, lines: f32) -> i32 {
        if self.wheel * lines < 0.0 {
            self.wheel = 0.0; // the other way: do not first undo the rest
        }
        self.wheel += lines;
        let whole = self.wheel.trunc();
        self.wheel -= whole;
        whole as i32
    }

    /// Whether the pointer is in another cell than at the last call.
    fn entered(&mut self, cell: (u16, u16)) -> bool {
        self.last_cell.replace(cell) != Some(cell)
    }
}

/// Width of the drawn scrollbar and of the strip at the right edge that grabs it.
const SCROLLBAR_WIDTH: f32 = 5.0;
const SCROLLBAR_GRAB: f32 = 10.0;
const SCROLLBAR_MIN_THUMB: f32 = 24.0;

/// Top and height of the scrollbar thumb in a track `height` tall; `None` without scrollback.
fn scrollbar_thumb(history: usize, rows: u16, offset: usize, height: f32) -> Option<(f32, f32)> {
    if history == 0 {
        return None;
    }
    let rows = f32::from(rows);
    let thumb = (height * rows / (rows + history as f32))
        .max(SCROLLBAR_MIN_THUMB)
        .min(height);
    let back = offset.min(history) as f32 / history as f32;
    Some(((height - thumb) * (1.0 - back), thumb))
}

/// The history offset that puts the top of the thumb at `top`.
fn scrollbar_offset(history: usize, top: f32, thumb: f32, height: f32) -> usize {
    let travel = height - thumb;
    if travel <= 0.0 {
        return 0;
    }
    ((1.0 - (top / travel).clamp(0.0, 1.0)) * history as f32).round() as usize
}

const MULTI_CLICK_MS: u128 = 400;
const SELECTION_BG: Rgb = Rgb(0x58, 0x5b, 0x70);

/// Everything outside the cells that changes how a row looks.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    size: Size,
    cols: u16,
    metrics: Metrics,
    bg: Rgb,
    cursor_color: Rgb,
    selection: Rgb,
    found: Rgb,
    current: Rgb,
}

#[derive(Debug, Default)]
struct Row {
    cache: Cache,
    cells: Vec<mahzenterm_term::Cell>,
    cursor: Option<(u16, CursorShapeKind)>,
    texts: Vec<RowText>,
}

/// One piece of text of a row, starting at a column.
#[derive(Debug, Clone, PartialEq)]
struct RowText {
    col: u16,
    content: String,
    fg: Rgb,
    bold: bool,
    italic: bool,
}

/// The text of one row: its runs, then the character under a block cursor, which stays readable by being drawn
/// again in the background colour.
fn row_texts(snap: &Snapshot, row: u16, cursor: Option<(u16, CursorShapeKind)>) -> Vec<RowText> {
    let mut texts: Vec<RowText> = split_row(snap, row)
        .0
        .into_iter()
        .map(|run| RowText {
            col: run.col,
            content: run.text,
            fg: run.fg,
            bold: run.bold,
            italic: run.italic,
        })
        .collect();
    if let Some((col, CursorShapeKind::Block)) = cursor {
        let under = snap.cell(col, row);
        if under.ch != ' '
            && under.ch != '\0'
            && glyphs::builtin_glyph(under.ch, 1.0, 1.0).is_none()
        {
            texts.push(RowText {
                col,
                content: with_marks(under),
                fg: snap.bg,
                bold: under.flags.bold,
                italic: false,
            });
        }
    }
    texts
}

/// The character of a cell with its combining marks.
fn with_marks(cell: &mahzenterm_term::Cell) -> String {
    std::iter::once(cell.ch)
        .chain(cell.marks.into_iter().filter(|&m| m != '\0'))
        .collect()
}

#[derive(Debug, Default)]
struct Grid {
    style: Option<Style>,
    rows: Vec<Row>,
    /// All rows in one piece, for [`TerminalView::whole_frames`].
    all: Cache,
    images: Cache,
    placed: Vec<(u64, u16, i32, u16, u16)>,
}

impl Grid {
    /// Drop the geometry of whatever looks different from what was drawn last; returns the rows that did.
    fn sync(&mut self, snap: &Snapshot, style: Style, focused: bool) -> Vec<u16> {
        if self.style != Some(style) {
            self.style = Some(style);
            self.images.clear();
            self.all.clear();
            self.rows.clear();
        }
        self.rows.resize_with(usize::from(snap.rows), Row::default);
        let cols = usize::from(snap.cols);
        let mut changed = Vec::new();
        for (y, (row, cells)) in
            (0u16..).zip(self.rows.iter_mut().zip(snap.cells.chunks(cols.max(1))))
        {
            let cursor = snap.cursor.filter(|c| c.row == y).map(|c| {
                let shape = if focused {
                    c.shape
                } else {
                    CursorShapeKind::Hollow
                };
                (c.col, shape)
            });
            if row.cells != cells || row.cursor != cursor {
                row.cells.clear();
                row.cells.extend_from_slice(cells);
                row.cursor = cursor;
                row.texts = row_texts(snap, y, cursor);
                row.cache.clear();
                changed.push(y);
            }
        }
        if !changed.is_empty() {
            self.all.clear();
        }
        let placed = snap
            .images
            .iter()
            .map(|i| (i.image.id, i.col, i.row, i.cols, i.rows));
        if !placed.clone().eq(self.placed.iter().copied()) {
            self.placed = placed.collect();
            self.images.clear();
        }
        changed
    }
}

/// Rendered geometry of one pane, kept per row: only rows that changed are shaped and painted again, which also
/// keeps the damaged screen area (and so the CPU renderer's work) down to those rows.
#[derive(Debug, Default)]
pub struct GridCache(RefCell<Grid>);

impl GridCache {
    pub fn new() -> Self {
        Self::default()
    }
}

/// The terminal widget. Create one per frame in `view`.
pub struct TerminalView<'a, Message> {
    snapshot: &'a Snapshot,
    cache: &'a GridCache,
    metrics: Metrics,
    focused: bool,
    whole_frames: bool,
    selection: Rgb,
    found: Rgb,
    current: Rgb,
    link: Rgb,
    on_action: Box<dyn Fn(ViewAction) -> Message + 'a>,
}

impl<'a, Message: 'a> TerminalView<'a, Message> {
    pub fn new(
        snapshot: &'a Snapshot,
        cache: &'a GridCache,
        metrics: Metrics,
        on_action: impl Fn(ViewAction) -> Message + 'a,
    ) -> Self {
        Self {
            snapshot,
            cache,
            metrics,
            focused: true,
            whole_frames: false,
            selection: SELECTION_BG,
            found: Rgb(0x5c, 0x4a, 0x1a),
            current: Rgb(0xf6, 0xc7, 0x6b),
            link: Rgb(0x2e, 0xe6, 0xd6),
            on_action: Box::new(on_action),
        }
    }

    /// Background colour of selected cells (from the theme).
    #[must_use]
    pub fn selection(mut self, selection: Rgb) -> Self {
        self.selection = selection;
        self
    }

    /// Search highlight colours (`found` for every match, `current` for the one the user is on) and the colour
    /// of the underline shown under a hovered link.
    #[must_use]
    pub fn highlights(mut self, found: Rgb, current: Rgb, link: Rgb) -> Self {
        self.found = found;
        self.current = current;
        self.link = link;
        self
    }

    /// Whether this pane has keyboard focus. Unfocused panes draw a hollow cursor.
    /// The caller must clear the geometry cache when this changes.
    #[must_use]
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Whether the system repaints the whole window for every frame. Then nothing is gained by keeping rows apart, and
    /// it costs a lot: the CPU renderer fills a mask of the size of the window twice for every separate piece.
    #[must_use]
    pub fn whole_frames(mut self, whole: bool) -> Self {
        self.whole_frames = whole;
        self
    }

    pub fn into_element(self) -> Element<'a, Message> {
        // The canvas draws first and brings the cache up to date; the text widget then reads it.
        let text = TextLayer {
            cache: self.cache,
            metrics: self.metrics,
            snapshot: self.snapshot,
        };
        let grid = canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill);
        iced::widget::stack![grid, Element::new(text)]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

/// The text of a pane. Each piece is clipped to its own row, so the renderer skips the rows it does not repaint.
struct TextLayer<'a> {
    cache: &'a GridCache,
    metrics: Metrics,
    snapshot: &'a Snapshot,
}

impl<Message> Widget<Message, Theme, Renderer> for TextLayer<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &widget::Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let m = self.metrics;
        for (y, row) in (0u16..).zip(&self.cache.0.borrow().rows) {
            let top = bounds.y + f32::from(y) * m.cell_height;
            let area = Rectangle::new(
                Point::new(bounds.x, top),
                Size::new(bounds.width, m.cell_height),
            );
            let Some(clip) = area.intersection(&visible) else {
                continue;
            };
            for text in &row.texts {
                renderer.fill_text(
                    iced::advanced::Text {
                        content: text.content.clone(),
                        // Wider than any run, so nothing wraps; the clip rectangle below does the cutting.
                        bounds: Size::new(bounds.width * 2.0, m.cell_height),
                        size: Pixels(m.glyph_size()),
                        line_height: iced::widget::text::LineHeight::Absolute(Pixels(
                            m.cell_height,
                        )),
                        font: Font {
                            weight: if text.bold {
                                font::Weight::Bold
                            } else {
                                font::Weight::Normal
                            },
                            style: if text.italic {
                                font::Style::Italic
                            } else {
                                font::Style::Normal
                            },
                            ..crate::fonts::MONO
                        },
                        align_x: iced::advanced::text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        // Plain ASCII needs no complex shaping: the basic path is much cheaper per frame, which
                        // keeps typing responsive on big windows. Everything else (fallback fonts, emoji) shapes
                        // fully.
                        shaping: if text.content.is_ascii() {
                            iced::widget::text::Shaping::Basic
                        } else {
                            iced::widget::text::Shaping::Advanced
                        },
                        wrapping: iced::widget::text::Wrapping::None,
                    },
                    Point::new(bounds.x + f32::from(text.col) * m.cell_width, top),
                    color(text.fg),
                    clip,
                );
            }
        }
        // The scrollbar lies over the text, so it is drawn by this layer and not by the canvas below.
        let snap = self.snapshot;
        if let Some((top, height)) =
            scrollbar_thumb(snap.history, snap.rows, snap.display_offset, bounds.height)
        {
            let thumb = Rectangle::new(
                Point::new(bounds.x + bounds.width - SCROLLBAR_WIDTH, bounds.y + top),
                Size::new(SCROLLBAR_WIDTH, height),
            );
            renderer.with_layer(visible, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: thumb,
                        border: iced::border::rounded(SCROLLBAR_WIDTH / 2.0),
                        ..renderer::Quad::default()
                    },
                    Color {
                        a: 0.45,
                        ..color(snap.cursor_color)
                    },
                );
            });
        }
    }
}

/// A horizontal run of text cells sharing one style.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub col: u16,
    /// Cells covered (a wide character covers two).
    pub cells: u16,
    pub text: String,
    pub fg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub underline_color: Option<Rgb>,
    pub strike: bool,
}

/// The one pixel high marks that make up an underline `width` long: distance from its start, height above the bottom of
/// the cell, and length.
fn underline_marks(style: Underline, width: f32, cell: f32) -> Vec<(f32, f32, f32)> {
    let every = |step: f32, length: f32| {
        let count = (width / step).ceil().max(0.0) as u16;
        (0..count)
            .map(|i| {
                let at = f32::from(i) * step;
                (at, 2.0, length.min(width - at))
            })
            .collect()
    };
    match style {
        Underline::None => Vec::new(),
        Underline::Single => vec![(0.0, 2.0, width)],
        Underline::Double => vec![(0.0, 1.0, width), (0.0, 3.0, width)],
        Underline::Dotted => every(3.0, 1.0),
        Underline::Dashed => every(cell / 2.0, (cell / 4.0).max(1.0)),
        Underline::Curly => (0..width.max(0.0) as u16)
            .map(|px| {
                let phase = f32::from(px) / cell * std::f32::consts::TAU;
                (f32::from(px), 2.0 + phase.sin().round(), 1.0)
            })
            .collect(),
    }
}

/// Split one row into font-drawn text runs and cells drawn by the built-in glyph renderer.
/// Blank cells end runs only at the row's trailing edge; wide characters form their own run.
pub fn split_row(snap: &Snapshot, row: u16) -> (Vec<Run>, Vec<(u16, char, Rgb)>) {
    let mut runs: Vec<Run> = Vec::new();
    let mut builtin = Vec::new();
    let mut cur: Option<Run> = None;
    let flush = |cur: &mut Option<Run>, runs: &mut Vec<Run>| {
        if let Some(mut run) = cur.take() {
            // Trailing blanks carry no ink (underline/strike on blanks is rare and cheap to lose).
            let trimmed = run.text.trim_end_matches(' ').chars().count() as u16;
            if trimmed > 0 {
                run.text.truncate(run.text.trim_end_matches(' ').len());
                run.cells = trimmed;
                runs.push(run);
            }
        }
    };
    for col in 0..snap.cols {
        let c = snap.cell(col, row);
        if c.ch == '\0' {
            continue; // spacer half of a wide character
        }
        // Text on the current search match is drawn in the background colour to stay readable on the highlight.
        let fg = if c.mark == Mark::Current {
            snap.bg
        } else {
            c.fg
        };
        if c.ch != ' ' && glyphs::builtin_glyph(c.ch, 1.0, 1.0).is_some() {
            flush(&mut cur, &mut runs);
            builtin.push((col, c.ch, fg));
            continue;
        }
        let f = c.flags;
        if c.marks[0] != '\0' {
            // A run of its own: its text has more characters than cells.
            flush(&mut cur, &mut runs);
            runs.push(Run {
                col,
                cells: if f.wide { 2 } else { 1 },
                text: with_marks(c),
                fg,
                bold: f.bold,
                italic: f.italic,
                underline: f.underline,
                underline_color: c.underline_color,
                strike: f.strike,
            });
            continue;
        }
        let same = cur.as_ref().is_some_and(|r| {
            !f.wide
                && r.fg == fg
                && r.bold == f.bold
                && r.italic == f.italic
                && r.underline == f.underline
                && r.underline_color == c.underline_color
                && r.strike == f.strike
        });
        if f.wide || !same {
            flush(&mut cur, &mut runs);
            if c.ch == ' ' && !f.wide {
                continue; // do not start runs on blanks
            }
            cur = Some(Run {
                col,
                cells: 1,
                text: String::new(),
                fg,
                bold: f.bold,
                italic: f.italic,
                underline: f.underline,
                underline_color: c.underline_color,
                strike: f.strike,
            });
        }
        if let Some(r) = cur.as_mut() {
            r.text.push(c.ch);
            r.cells = r.text.chars().count() as u16;
        }
        if f.wide {
            if let Some(mut r) = cur.take() {
                r.cells = 2;
                runs.push(r);
            }
        }
    }
    flush(&mut cur, &mut runs);
    (runs, builtin)
}

impl<Message> TerminalView<'_, Message> {
    /// Recompute the hovered link; asks for a redraw only when it changed.
    fn refresh_hover(
        &self,
        state: &mut Interaction,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let now = if state.command && cursor.is_over(bounds) {
            self.cell_at(bounds, cursor)
                .and_then(|(c, r)| self.snapshot.link_at(c, r))
        } else {
            None
        };
        if now == state.hover {
            return None;
        }
        state.hover = now;
        Some(canvas::Action::request_redraw())
    }

    /// The next scroll step of a selection held past an edge, when it is due.
    fn edge_step(
        &self,
        state: &mut Interaction,
        now: std::time::Instant,
    ) -> Option<canvas::Action<Message>> {
        let due = state.next_step.filter(|_| state.dragging)?;
        if now < due {
            return Some(canvas::Action::request_redraw_at(due));
        }
        let snap = self.snapshot;
        let up = state.edge > 0;
        if state.edge == 0 || (!up && snap.display_offset == 0) || snap.history == 0 {
            state.next_step = None; // nothing more that way; moving the pointer starts again
            return None;
        }
        state.next_step = Some(now + EDGE_STEP);
        let col = state.last_cell.map_or(0, |(col, _)| col);
        let row = if up { 0 } else { snap.rows.saturating_sub(1) };
        // The message brings a new view, and drawing that asks for the step after this one.
        Some(canvas::Action::publish((self.on_action)(
            ViewAction::DragScroll {
                lines: state.edge,
                col,
                row,
            },
        )))
    }

    /// Pressing and dragging the scrollbar.
    fn scrollbar_event(
        &self,
        state: &mut Interaction,
        ev: &mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<ViewAction> {
        if let mouse::Event::ButtonReleased(mouse::Button::Left) = ev {
            state.scrollbar = None;
            return None;
        }
        let snap = self.snapshot;
        let (top, thumb) =
            scrollbar_thumb(snap.history, snap.rows, snap.display_offset, bounds.height)?;
        let at = cursor.position()?;
        let y = at.y - bounds.y;
        let held = match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left)
                if cursor.is_over(bounds) && at.x >= bounds.x + bounds.width - SCROLLBAR_GRAB =>
            {
                // A press beside the thumb brings its middle to the pointer.
                let held = if (top..=top + thumb).contains(&y) {
                    y - top
                } else {
                    thumb / 2.0
                };
                state.scrollbar = Some(held);
                held
            }
            mouse::Event::CursorMoved { .. } => state.scrollbar?,
            _ => return None,
        };
        Some(ViewAction::ScrollTo(scrollbar_offset(
            snap.history,
            y - held,
            thumb,
            bounds.height,
        )))
    }

    /// Grid cell under the cursor, clamped to the grid.
    fn cell_at(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<(u16, u16)> {
        let p = cursor.position()?;
        let x = (p.x - bounds.x).max(0.0);
        let y = (p.y - bounds.y).max(0.0);
        let col = ((x / self.metrics.cell_width) as u16).min(self.snapshot.cols.saturating_sub(1));
        let row = ((y / self.metrics.cell_height) as u16).min(self.snapshot.rows.saturating_sub(1));
        Some((col, row))
    }
}

impl<Message> canvas::Program<Message> for TerminalView<'_, Message> {
    type State = Interaction;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if let iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(m)) = event {
            state.command = m.command();
            state.shift = m.shift();
            return self.refresh_hover(state, bounds, cursor);
        }
        if let iced::Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            return self.edge_step(state, *now);
        }
        let iced::Event::Mouse(ev) = event else {
            return None;
        };
        let publish =
            |a: ViewAction| Some(canvas::Action::publish((self.on_action)(a)).and_capture());
        if let Some(action) = self.scrollbar_event(state, ev, bounds, cursor) {
            return publish(action);
        }
        // Right click copies. A program that asked for the mouse keeps it unless something is selected here.
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Right)
                if cursor.is_over(bounds)
                    && (self.snapshot.mouse == mahzenterm_term::MouseLevel::Off
                        || state.shift
                        || self.snapshot.cells.iter().any(|c| c.selected)) =>
            {
                state.copied = true;
                return publish(ViewAction::Copy);
            }
            mouse::Event::ButtonReleased(mouse::Button::Right) if state.copied => {
                state.copied = false;
                return None;
            }
            _ => {}
        }
        // A program that asked for the mouse gets it (unless Shift is held, the usual way to select anyway).
        if self.snapshot.mouse != mahzenterm_term::MouseLevel::Off && !state.shift {
            use mahzenterm_term::MouseKind;
            let report = |kind| {
                let (col, row) = self.cell_at(bounds, cursor)?;
                publish(ViewAction::Mouse { kind, col, row })
            };
            match ev {
                mouse::Event::WheelScrolled { delta } if cursor.is_over(bounds) => {
                    let lines = state.turn_wheel(match *delta {
                        mouse::ScrollDelta::Lines { y, .. } => y,
                        mouse::ScrollDelta::Pixels { y, .. } => y / self.metrics.cell_height,
                    });
                    if lines == 0 {
                        return None;
                    }
                    let (col, row) = self.cell_at(bounds, cursor)?;
                    return publish(ViewAction::Wheel { lines, col, row });
                }
                mouse::Event::ButtonPressed(mouse::Button::Left) if cursor.is_over(bounds) => {
                    state.dragging = true;
                    state.last_cell = self.cell_at(bounds, cursor);
                    return report(MouseKind::Press);
                }
                mouse::Event::ButtonPressed(mouse::Button::Right) if cursor.is_over(bounds) => {
                    return report(MouseKind::PressRight);
                }
                mouse::Event::ButtonReleased(mouse::Button::Right) => {
                    return report(MouseKind::ReleaseRight);
                }
                mouse::Event::ButtonPressed(mouse::Button::Middle) if cursor.is_over(bounds) => {
                    return report(MouseKind::PressMiddle);
                }
                mouse::Event::ButtonReleased(mouse::Button::Middle) => {
                    return report(MouseKind::ReleaseMiddle);
                }
                mouse::Event::CursorMoved { .. } if state.dragging => {
                    if !state.entered(self.cell_at(bounds, cursor)?) {
                        return None;
                    }
                    return report(MouseKind::Drag);
                }
                mouse::Event::CursorMoved { .. }
                    if self.snapshot.mouse == mahzenterm_term::MouseLevel::Motion
                        && cursor.is_over(bounds) =>
                {
                    if !state.entered(self.cell_at(bounds, cursor)?) {
                        return None;
                    }
                    return report(MouseKind::Move);
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                    state.dragging = false;
                    return report(MouseKind::Release);
                }
                _ => {}
            }
        }
        match ev {
            mouse::Event::WheelScrolled { delta } if cursor.is_over(bounds) => {
                let lines = state.turn_wheel(match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * 3.0,
                    mouse::ScrollDelta::Pixels { y, .. } => y / self.metrics.cell_height,
                });
                (lines != 0)
                    .then(|| publish(ViewAction::Scroll(lines)))
                    .flatten()
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) if cursor.is_over(bounds) => {
                let (col, row) = self.cell_at(bounds, cursor)?;
                if state.command {
                    if let Some(link) = self.snapshot.link_at(col, row) {
                        return publish(ViewAction::OpenLink(link.url));
                    }
                    if let Some(token) = self.snapshot.token_at(col, row) {
                        return publish(ViewAction::OpenToken { token, col, row });
                    }
                }
                let now = std::time::Instant::now();
                let clicks = match state.last_click {
                    Some((t, c, r, n))
                        if c == col
                            && r == row
                            && now.duration_since(t).as_millis() < MULTI_CLICK_MS =>
                    {
                        n % 3 + 1
                    }
                    _ => 1,
                };
                state.last_click = Some((now, col, row, clicks));
                state.last_cell = Some((col, row));
                state.dragging = true;
                publish(ViewAction::Press { col, row, clicks })
            }
            mouse::Event::CursorMoved { .. } if state.dragging => {
                let y = cursor.position()?.y - bounds.y;
                state.edge = edge_speed(y, bounds.height, self.metrics.cell_height);
                if state.edge == 0 {
                    state.next_step = None;
                } else if state.next_step.is_none() {
                    // The steps go on while the pointer rests there: each redraw asks for the next one.
                    let now = std::time::Instant::now();
                    state.next_step = Some(now);
                    state.last_cell = self.cell_at(bounds, cursor);
                    return Some(canvas::Action::request_redraw_at(now));
                }
                let (col, row) = self.cell_at(bounds, cursor)?;
                if !state.entered((col, row)) {
                    return None;
                }
                publish(ViewAction::Drag { col, row })
            }
            mouse::Event::CursorMoved { .. } => self.refresh_hover(state, bounds, cursor),
            mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                state.dragging = false;
                state.edge = 0;
                state.next_step = None;
                publish(ViewAction::Release)
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut layers = self.grid_layers(renderer, bounds.size());
        let Some(link) = state.hover.as_ref().filter(|_| state.command) else {
            return layers;
        };
        // The hovered link is underlined on a separate layer, so the cached terminal geometry stays valid.
        let m = self.metrics;
        let mut overlay = Frame::new(renderer, bounds.size());
        overlay.fill_rectangle(
            Point::new(
                f32::from(link.start) * m.cell_width,
                f32::from(link.row) * m.cell_height + m.cell_height - 2.0,
            ),
            Size::new(f32::from(link.end - link.start + 1) * m.cell_width, 2.0),
            color(self.link),
        );
        layers.push(overlay.into_geometry());
        layers
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.command && state.hover.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<Message> TerminalView<'_, Message> {
    /// One layer per row (or one for all of them, see [`TerminalView::whole_frames`]), then images (whoever holds the
    /// view provides the background); unchanged ones come straight from the cache.
    fn grid_layers(&self, renderer: &Renderer, size: Size) -> Vec<Geometry> {
        let snap = self.snapshot;
        let m = self.metrics;
        let mut grid = self.cache.0.borrow_mut();
        let style = Style {
            size,
            cols: snap.cols,
            metrics: m,
            bg: snap.bg,
            cursor_color: snap.cursor_color,
            selection: self.selection,
            found: self.found,
            current: self.current,
        };
        grid.sync(snap, style, self.focused);
        let mut layers = Vec::with_capacity(grid.rows.len() + 3);
        if self.whole_frames {
            layers.push(grid.all.draw(renderer, size, |frame| {
                for y in 0..snap.rows {
                    self.paint_row(frame, y);
                }
            }));
        }
        let apart = if self.whole_frames {
            0
        } else {
            grid.rows.len()
        };
        for (y, row) in (0u16..).zip(&grid.rows[..apart]) {
            let area = Rectangle::new(
                Point::new(0.0, f32::from(y) * m.cell_height),
                Size::new(size.width, m.cell_height),
            );
            layers.push(row.cache.draw_with_bounds(renderer, area, |frame| {
                self.paint_row(frame, y);
            }));
        }
        if !snap.images.is_empty() {
            layers.push(grid.images.draw(renderer, size, |frame| {
                self.paint_images(frame);
            }));
        }
        layers
    }

    fn paint_row(&self, frame: &mut Frame, row: u16) {
        let snap = self.snapshot;
        let m = self.metrics;
        let marks = Marks {
            selection: self.selection,
            found: self.found,
            current: self.current,
        };

        {
            let y = f32::from(row) * m.cell_height;

            // Background runs.
            let mut col = 0u16;
            while col < snap.cols {
                let bg = cell_bg(snap.cell(col, row), marks);
                let start = col;
                while col < snap.cols && cell_bg(snap.cell(col, row), marks) == bg {
                    col += 1;
                }
                if bg != snap.bg {
                    frame.fill_rectangle(
                        Point::new(f32::from(start) * m.cell_width, y),
                        Size::new(f32::from(col - start) * m.cell_width, m.cell_height),
                        color(bg),
                    );
                }
            }

            let (runs, builtin) = split_row(snap, row);
            for run in &runs {
                let x = f32::from(run.col) * m.cell_width;
                let w = f32::from(run.cells) * m.cell_width;
                if run.strike {
                    let middle = y + (m.cell_height / 2.0).floor();
                    frame.fill_rectangle(Point::new(x, middle), Size::new(w, 1.0), color(run.fg));
                }
                let ink = color(run.underline_color.unwrap_or(run.fg));
                for (dx, up, length) in underline_marks(run.underline, w, m.cell_width) {
                    frame.fill_rectangle(
                        Point::new(x + dx, y + m.cell_height - up),
                        Size::new(length, 1.0),
                        ink,
                    );
                }
            }
            for (col, ch, fg) in builtin {
                let ox = f32::from(col) * m.cell_width;
                if let Some(rects) = glyphs::builtin_glyph(ch, m.cell_width, m.cell_height) {
                    for q in rects {
                        let c = color(fg);
                        frame.fill_rectangle(
                            Point::new(ox + q.x, y + q.y),
                            Size::new(q.w, q.h),
                            Color { a: q.alpha, ..c },
                        );
                    }
                }
            }
        }

        if let Some(cur) = snap.cursor.filter(|c| c.row == row) {
            self.paint_cursor(frame, cur);
        }
    }

    fn paint_images(&self, frame: &mut Frame) {
        let snap = self.snapshot;
        let m = self.metrics;
        // Images (Kitty graphics, iTerm2) cover the cells they were placed on.
        for img in &snap.images {
            let bounds = Rectangle::new(
                Point::new(
                    f32::from(img.col) * m.cell_width,
                    img.row as f32 * m.cell_height,
                ),
                Size::new(
                    f32::from(img.cols) * m.cell_width,
                    f32::from(img.rows) * m.cell_height,
                ),
            );
            frame.draw_image(bounds, canvas::Image::new(image_handle(&img.image)));
        }
    }

    fn paint_cursor(&self, frame: &mut Frame, cur: mahzenterm_term::session::Cursor) {
        let snap = self.snapshot;
        let m = self.metrics;
        {
            let x = f32::from(cur.col) * m.cell_width;
            let y = f32::from(cur.row) * m.cell_height;
            let accent = color(snap.cursor_color);
            let shape = if self.focused {
                cur.shape
            } else {
                CursorShapeKind::Hollow
            };
            match shape {
                CursorShapeKind::Block => {
                    frame.fill_rectangle(
                        Point::new(x, y),
                        Size::new(m.cell_width, m.cell_height),
                        accent,
                    );
                }
                CursorShapeKind::Underline => {
                    frame.fill_rectangle(
                        Point::new(x, y + m.cell_height - 2.0),
                        Size::new(m.cell_width, 2.0),
                        accent,
                    );
                }
                CursorShapeKind::Beam => {
                    frame.fill_rectangle(Point::new(x, y), Size::new(2.0, m.cell_height), accent);
                }
                CursorShapeKind::Hollow => {
                    frame.stroke(
                        &Path::rectangle(
                            Point::new(x + 0.5, y + 0.5),
                            Size::new(m.cell_width - 1.0, m.cell_height - 1.0),
                        ),
                        Stroke::default().with_color(accent).with_width(1.0),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scrollbar_thumb_follows_the_offset_and_maps_back() {
        assert_eq!(scrollbar_thumb(0, 10, 0, 100.0), None);
        assert_eq!(scrollbar_thumb(10, 10, 0, 100.0), Some((50.0, 50.0)));
        assert_eq!(scrollbar_thumb(10, 10, 10, 100.0), Some((0.0, 50.0)));
        let (_, thumb) = scrollbar_thumb(100_000, 10, 0, 100.0).expect("history");
        assert_eq!(thumb, SCROLLBAR_MIN_THUMB);
        assert_eq!(scrollbar_offset(10, 50.0, 50.0, 100.0), 0);
        assert_eq!(scrollbar_offset(10, -5.0, 50.0, 100.0), 10);
        assert_eq!(scrollbar_offset(10, 25.0, 50.0, 100.0), 5);
    }

    #[test]
    fn grid_is_whole_cells_and_never_zero() {
        let m = Metrics {
            font_size: 10.0,
            cell_width: 6.0,
            cell_height: 13.0,
        };
        assert_eq!(m.grid_for(Size::new(600.0, 130.0)), (100, 10));
        assert_eq!(m.grid_for(Size::new(605.0, 139.0)), (100, 10));
        assert_eq!(m.grid_for(Size::new(1.0, 1.0)), (1, 1));
    }

    use mahzenterm_term::session::CellFlags;
    use mahzenterm_term::Cell;

    const FG: Rgb = Rgb(200, 200, 200);
    const RED: Rgb = Rgb(255, 0, 0);

    fn cell(ch: char, fg: Rgb, flags: CellFlags) -> Cell {
        Cell {
            ch,
            marks: ['\0'; 2],
            underline_color: None,
            fg,
            bg: Rgb(0, 0, 0),
            flags,
            selected: false,
            mark: Mark::None,
            link: 0,
        }
    }

    fn snap(cells: Vec<Cell>) -> Snapshot {
        Snapshot {
            cols: cells.len() as u16,
            rows: 1,
            cells,
            cursor: None,
            bg: Rgb(0, 0, 0),
            cursor_color: Rgb(255, 255, 255),
            display_offset: 0,
            history: 0,
            links: Vec::new(),
            images: Vec::new(),
            mouse: Default::default(),
        }
    }

    fn plain(s: &str) -> Vec<Cell> {
        s.chars()
            .map(|c| cell(c, FG, CellFlags::default()))
            .collect()
    }

    #[test]
    fn run_text_keeps_inner_blanks_and_trims_trailing_ones() {
        let (runs, _) = split_row(&snap(plain("ab cd   ")), 0);
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].col, runs[0].cells, runs[0].text.as_str()),
            (0, 5, "ab cd")
        );
    }

    #[test]
    fn leading_blanks_are_skipped_and_run_starts_at_first_ink() {
        let (runs, _) = split_row(&snap(plain("  hi")), 0);
        assert_eq!((runs[0].col, runs[0].text.as_str()), (2, "hi"));
    }

    #[test]
    fn color_change_splits_runs() {
        let mut c = plain("abcd");
        c[2].fg = RED;
        c[3].fg = RED;
        let (runs, _) = split_row(&snap(c), 0);
        assert_eq!(
            runs.iter()
                .map(|r| (r.col, r.text.as_str()))
                .collect::<Vec<_>>(),
            [(0, "ab"), (2, "cd")]
        );
    }

    #[test]
    fn underline_and_strike_changes_split_runs_so_lines_stay_short() {
        let u = CellFlags {
            underline: Underline::Curly,
            ..CellFlags::default()
        };
        let mut c = plain("ab  cd");
        c[2] = cell(' ', FG, u);
        c[3] = cell(' ', FG, u);
        c[4] = cell('c', FG, u);
        c[5] = cell('d', FG, u);
        let (runs, _) = split_row(&snap(c), 0);
        let under: Vec<_> = runs
            .iter()
            .filter(|r| r.underline == Underline::Curly)
            .collect();
        assert_eq!(under.len(), 1);
        assert_eq!(
            (under[0].col, under[0].cells, under[0].text.as_str()),
            (4, 2, "cd")
        );
        assert!(runs[0].underline == Underline::None && runs[0].text == "ab");
    }

    #[test]
    fn wide_character_is_its_own_two_cell_run() {
        let wide = CellFlags {
            wide: true,
            ..CellFlags::default()
        };
        let c = vec![
            cell('a', FG, CellFlags::default()),
            cell('日', FG, wide),
            cell('\0', FG, CellFlags::default()),
            cell('b', FG, CellFlags::default()),
        ];
        let (runs, _) = split_row(&snap(c), 0);
        assert_eq!(runs.len(), 3);
        assert_eq!(
            (runs[1].col, runs[1].cells, runs[1].text.as_str()),
            (1, 2, "日")
        );
        assert_eq!((runs[2].col, runs[2].text.as_str()), (3, "b"));
    }

    #[test]
    fn a_character_with_combining_marks_keeps_the_text_after_it_in_place() {
        let mut c = plain("asb");
        c[1].marks[0] = '\u{327}';
        let (runs, _) = split_row(&snap(c), 0);
        assert_eq!(
            runs.iter()
                .map(|r| (r.col, r.cells, r.text.as_str()))
                .collect::<Vec<_>>(),
            [(0, 1, "a"), (1, 1, "s\u{327}"), (2, 1, "b")]
        );
    }

    #[test]
    fn small_wheel_movements_add_up_to_lines() {
        let mut state = Interaction::default();
        let moved: Vec<i32> = (0..5).map(|_| state.turn_wheel(0.25)).collect();
        assert_eq!(moved, [0, 0, 0, 1, 0]);
        assert_eq!(state.turn_wheel(-1.0), -1, "the other way starts afresh");
        assert_eq!(state.turn_wheel(3.0), 3);
    }

    #[test]
    fn underlines_stay_inside_their_run() {
        for style in [
            Underline::Single,
            Underline::Double,
            Underline::Curly,
            Underline::Dotted,
            Underline::Dashed,
        ] {
            let marks = underline_marks(style, 27.0, 9.0);
            assert!(!marks.is_empty());
            for (at, up, length) in marks {
                assert!(at + length <= 27.0 && length > 0.0, "{style:?}");
                assert!((1.0..=3.0).contains(&up), "{style:?}");
            }
        }
        assert!(underline_marks(Underline::None, 27.0, 9.0).is_empty());
    }

    #[test]
    fn a_selection_held_past_an_edge_scrolls_faster_further_out() {
        assert_eq!(edge_speed(50.0, 100.0, 10.0), 0);
        assert_eq!(edge_speed(-1.0, 100.0, 10.0), 1);
        assert_eq!(edge_speed(-35.0, 100.0, 10.0), 4);
        assert_eq!(edge_speed(101.0, 100.0, 10.0), -1);
        assert_eq!(edge_speed(900.0, 100.0, 10.0), -8);
    }

    #[test]
    fn moving_inside_a_cell_is_not_reported() {
        let mut state = Interaction::default();
        assert!(state.entered((1, 1)));
        assert!(!state.entered((1, 1)));
        assert!(state.entered((2, 1)));
    }

    #[test]
    fn box_drawing_cells_leave_the_text_run_and_are_listed_separately() {
        let (runs, builtin) = split_row(&snap(plain("a\u{2500}\u{2502}b")), 0);
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            builtin
                .iter()
                .map(|(c, ch, _)| (*c, *ch))
                .collect::<Vec<_>>(),
            [(1, '\u{2500}'), (2, '\u{2502}')]
        );
    }

    #[test]
    fn only_rows_that_look_different_are_painted_again() {
        use mahzenterm_term::session::Cursor;
        let mut snap = Snapshot {
            cols: 2,
            rows: 3,
            cells: vec![cell('a', FG, CellFlags::default()); 6],
            cursor: None,
            bg: Rgb(0, 0, 0),
            cursor_color: FG,
            display_offset: 0,
            history: 0,
            links: Vec::new(),
            images: Vec::new(),
            mouse: Default::default(),
        };
        let style = Style {
            size: Size::new(20.0, 39.0),
            cols: 2,
            metrics: Metrics::for_font_size(10.0),
            bg: Rgb(0, 0, 0),
            cursor_color: FG,
            selection: FG,
            found: FG,
            current: FG,
        };
        let mut grid = Grid::default();
        assert_eq!(grid.sync(&snap, style, true), [0, 1, 2]);
        assert!(grid.sync(&snap, style, true).is_empty());
        snap.cells[3] = cell('b', RED, CellFlags::default());
        assert_eq!(grid.sync(&snap, style, true), [1]);
        snap.cursor = Some(Cursor {
            col: 0,
            row: 2,
            shape: CursorShapeKind::Block,
        });
        assert_eq!(grid.sync(&snap, style, true), [2]);
        assert_eq!(
            grid.sync(&snap, style, false),
            [2],
            "focus changes the cursor"
        );
        let themed = Style { bg: RED, ..style };
        assert_eq!(grid.sync(&snap, themed, false), [0, 1, 2]);
    }

    #[test]
    fn the_character_under_a_block_cursor_is_drawn_again_in_the_background_colour() {
        let mut screen = snap(plain("ab "));
        screen.bg = Rgb(1, 2, 3);
        let bare = row_texts(&screen, 0, None);
        let blocked = row_texts(&screen, 0, Some((1, CursorShapeKind::Block)));
        assert_eq!(bare.len() + 1, blocked.len());
        let under = blocked.last().unwrap();
        assert_eq!(
            (under.col, under.content.as_str(), under.fg),
            (1, "b", Rgb(1, 2, 3))
        );
        assert_eq!(
            row_texts(&screen, 0, Some((1, CursorShapeKind::Beam))),
            bare
        );
        assert_eq!(
            row_texts(&screen, 0, Some((2, CursorShapeKind::Block))),
            bare
        );
    }
}
