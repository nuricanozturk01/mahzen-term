//! Compact scrollback for terminals that are sitting quietly.
//!
//! The grid keeps every line as a full-width row of 24-byte cells: 10 000 lines of a wide window cost about 50 MB per
//! pane, mostly for blanks. While a pane is quiet its history is packed into text plus colour runs (trailing blanks are
//! not stored) and the grid rows are left empty. Whoever needs the history unpacks it first (`Session::term`), so
//! nothing outside this module ever sees an empty row. Lines with hyperlinks or combining characters stay as they are.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::Color;

/// Consecutive characters with the same look.
#[derive(Debug, Clone, Copy)]
struct Run {
    count: u16,
    fg: Color,
    bg: Color,
    flags: Flags,
}

/// Where one packed line ends in the shared buffers; `None` for a line left in the grid.
type Packed = Option<(u32, u32)>;

/// The packed history, newest line first.
#[derive(Debug, Default)]
pub(crate) struct Frozen {
    chars: String,
    runs: Vec<Run>,
    lines: Vec<Packed>,
    columns: usize,
}

fn line(back: usize) -> Line {
    Line(-i32::try_from(back).unwrap_or(i32::MAX))
}

/// Pack the history of `term` and empty its rows. `None` when there is nothing to gain.
pub(crate) fn freeze<T: EventListener>(term: &mut Term<T>) -> Option<Frozen> {
    // The alternate screen has no history; the one worth packing is out of reach until the program leaves it.
    if term.mode().contains(TermMode::ALT_SCREEN) || term.history_size() == 0 {
        return None;
    }
    let (history, columns) = (term.history_size(), term.columns());
    let grid = term.grid_mut();
    let blank = Cell::default();
    let mut out = Frozen {
        columns,
        lines: Vec::with_capacity(history),
        ..Frozen::default()
    };
    for back in 1..=history {
        let row = &grid[line(back)];
        if (0..columns).any(|c| row[Column(c)].extra.is_some()) {
            out.lines.push(None);
            continue;
        }
        let used = (0..columns)
            .rposition(|c| row[Column(c)] != blank)
            .map_or(0, |c| c + 1);
        let mut run: Option<Run> = None;
        for c in 0..used {
            let cell = &row[Column(c)];
            out.chars.push(cell.c);
            match &mut run {
                Some(r)
                    if r.fg == cell.fg
                        && r.bg == cell.bg
                        && r.flags == cell.flags
                        && r.count < u16::MAX =>
                {
                    r.count += 1;
                }
                _ => {
                    out.runs.extend(run.take());
                    run = Some(Run {
                        count: 1,
                        fg: cell.fg,
                        bg: cell.bg,
                        flags: cell.flags,
                    });
                }
            }
        }
        out.runs.extend(run);
        // A history is at most a million lines of at most 65 535 cells, but do not wrap if that ever changes.
        let (Ok(chars), Ok(runs)) = (
            u32::try_from(out.chars.len()),
            u32::try_from(out.runs.len()),
        ) else {
            out.lines.push(None);
            continue;
        };
        out.lines.push(Some((chars, runs)));
        grid[line(back)] = Row::default();
    }
    // Rows kept for later reuse are full width too.
    grid.truncate();
    out.chars.shrink_to_fit();
    out.runs.shrink_to_fit();
    Some(out)
}

/// Put the packed lines back. The grid must not have changed since [`freeze`].
pub(crate) fn thaw<T: EventListener>(term: &mut Term<T>, frozen: &Frozen) {
    let grid = term.grid_mut();
    let (mut chars_from, mut runs_from) = (0usize, 0usize);
    for (back, packed) in (1..).zip(&frozen.lines) {
        let Some((chars_to, runs_to)) = *packed else {
            continue;
        };
        let (chars_to, runs_to) = (chars_to as usize, runs_to as usize);
        let mut cells = Vec::with_capacity(frozen.columns);
        let mut chars = frozen.chars.get(chars_from..chars_to).unwrap_or("").chars();
        for run in frozen.runs.get(runs_from..runs_to).unwrap_or_default() {
            cells.extend(chars.by_ref().take(usize::from(run.count)).map(|c| Cell {
                c,
                fg: run.fg,
                bg: run.bg,
                flags: run.flags,
                extra: None,
            }));
        }
        cells.resize_with(frozen.columns, Cell::default);
        grid[line(back)] = Row::from_vec(cells, frozen.columns);
        (chars_from, runs_from) = (chars_to, runs_to);
    }
}
