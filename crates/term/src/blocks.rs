//! Commands with their output as blocks, and which lines a view shows while some output is folded away.
//!
//! Rows are counted from the top of the history ("absolute"). Everything here is arithmetic on them: folding hides lines
//! from the view only, the terminal's grid never changes.

/// A command: its prompt, and where its output lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    pub prompt: usize,
    /// First row of the output, once the command runs.
    pub output: Option<usize>,
    /// Row after the last one of the output, once the command is done.
    pub end: Option<usize>,
    pub command: String,
}

/// Rows `start..end` are shown as a single one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fold {
    pub start: usize,
    pub end: usize,
}

/// What one row of the view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewRow {
    Line(usize),
    Fold(Fold),
    /// Below the last line.
    Blank,
}

impl ViewRow {
    fn last(self) -> Option<usize> {
        match self {
            ViewRow::Line(at) => Some(at),
            ViewRow::Fold(f) => Some(f.end - 1),
            ViewRow::Blank => None,
        }
    }
}

/// The fold that hides `row`. `folds` are in order and do not overlap.
pub(crate) fn fold_at(folds: &[Fold], row: usize) -> Option<Fold> {
    let next = folds.partition_point(|f| f.end <= row);
    folds.get(next).copied().filter(|f| f.start <= row)
}

fn item(folds: &[Fold], row: usize) -> ViewRow {
    fold_at(folds, row).map_or(ViewRow::Line(row), ViewRow::Fold)
}

/// `rows` view rows downwards from `top`.
fn down(folds: &[Fold], total: usize, top: usize, rows: usize) -> Vec<ViewRow> {
    let mut out = Vec::with_capacity(rows);
    let mut at = top;
    while out.len() < rows && at < total {
        let shown = item(folds, at);
        at = shown.last().map_or(total, |last| last + 1);
        out.push(shown);
    }
    out.resize(rows, ViewRow::Blank);
    out
}

/// The view whose last row shows `bottom`, of `total` lines. Too few lines above: the view starts at the first line.
pub(crate) fn view(folds: &[Fold], total: usize, bottom: usize, rows: usize) -> Vec<ViewRow> {
    let mut out = Vec::with_capacity(rows);
    let mut below = bottom + 1;
    while out.len() < rows && below > 0 {
        let shown = item(folds, below - 1);
        below = match shown {
            ViewRow::Fold(f) => f.start,
            _ => below - 1,
        };
        out.push(shown);
    }
    if out.len() < rows {
        return down(folds, total, 0, rows);
    }
    out.reverse();
    out
}

/// The bottom line of the view that has `top` in its first row, or the last line when there is less than a view.
pub(crate) fn bottom_for_top(folds: &[Fold], total: usize, top: usize, rows: usize) -> usize {
    down(folds, total, top, rows)
        .last()
        .and_then(|r| r.last())
        .unwrap_or(total.saturating_sub(1))
}

/// Move the bottom line by `lines` view rows (positive is up), within what can be shown.
pub(crate) fn scroll(
    folds: &[Fold],
    total: usize,
    bottom: usize,
    lines: i32,
    rows: usize,
) -> usize {
    let first = bottom_for_top(folds, total, 0, rows);
    let mut at = bottom;
    for _ in 0..lines.unsigned_abs() {
        let here = fold_at(folds, at);
        if lines > 0 {
            at = here.map_or(at, |f| f.start).saturating_sub(1);
            if at <= first {
                return first;
            }
        } else {
            at = here.map_or(at + 1, |f| f.end);
            at = fold_at(folds, at).map_or(at, |f| f.end - 1);
            if at + 1 >= total {
                return total.saturating_sub(1);
            }
        }
    }
    at.max(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDS: &[Fold] = &[Fold { start: 3, end: 8 }];

    fn lines(v: &[ViewRow]) -> Vec<i64> {
        v.iter()
            .map(|r| match r {
                ViewRow::Line(l) => *l as i64,
                ViewRow::Fold(_) => -1,
                ViewRow::Blank => -2,
            })
            .collect()
    }

    #[test]
    fn a_fold_takes_one_row() {
        assert_eq!(lines(&view(FOLDS, 12, 11, 6)), [2, -1, 8, 9, 10, 11]);
        assert_eq!(lines(&view(&[], 12, 11, 3)), [9, 10, 11]);
        assert_eq!(lines(&view(FOLDS, 12, 5, 3)), [1, 2, -1]);
    }

    #[test]
    fn a_short_view_starts_at_the_top_and_ends_blank() {
        assert_eq!(lines(&view(FOLDS, 10, 9, 8)), [0, 1, 2, -1, 8, 9, -2, -2]);
    }

    #[test]
    fn scrolling_passes_a_fold_in_one_step_and_stops_at_the_ends() {
        let up = |b, n| scroll(FOLDS, 20, b, n, 4);
        assert_eq!(up(9, 1), 8);
        assert_eq!(up(8, 1), 7, "the fold is the last row");
        assert_eq!(up(7, 1), 7, "0, 1, 2 and the fold: nothing above");
        assert_eq!(up(7, -1), 8);
        assert_eq!(up(7, -100), 19);
        assert_eq!(up(19, 100), 7);
    }

    #[test]
    fn a_line_is_brought_to_the_top() {
        assert_eq!(bottom_for_top(FOLDS, 20, 2, 4), 9);
        assert_eq!(bottom_for_top(FOLDS, 20, 18, 4), 19);
    }
}
