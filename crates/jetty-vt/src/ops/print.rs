//! The print path: characters into cells, with wide characters, autowrap and zero-width marks.

use super::edit::make_room;
use crate::grid::{Cell, CellKind};
use crate::state::{AnsiMode, DecMode, Modes, Screen, State};
use crate::width::{Width, width};

/// The modes that shape how a character is written.
#[derive(Clone, Copy, Debug)]
struct PrintOpts {
    /// DECAWM: past the last column the text continues on the next row.
    autowrap: bool,
    /// IRM: characters push the rest of the row right instead of overwriting.
    insert: bool,
}

impl PrintOpts {
    fn of(modes: &Modes) -> Self {
        Self {
            autowrap: modes.dec(DecMode::AutoWrap),
            insert: modes.ansi(AnsiMode::Insert),
        }
    }
}

/// Prints `c` on the active screen: through the charset in GL, then by width. Characters that never print are
/// dropped.
pub(crate) fn print(state: &mut State, c: char) {
    let opts = PrintOpts::of(&state.modes);
    let screen = state.screens.active_mut();
    let c = if screen.charsets.is_ascii() {
        c
    } else {
        screen.charsets.translate(c)
    };
    if let Some(width) = width(c) {
        write_char(screen, c, width, opts);
        state.last_printed = Some(c);
    }
}

/// Prints a run of bytes in 0x20..=0x7E. It is written in bulk when GL is ASCII and insert mode is off.
pub(crate) fn print_ascii(state: &mut State, run: &[u8]) {
    let opts = PrintOpts::of(&state.modes);
    let screen = state.screens.active_mut();
    if screen.charsets.is_ascii() && !opts.insert {
        write_ascii(screen, run, opts);
        state.last_printed = run.last().copied().map(char::from);
    } else {
        for &byte in run {
            print(state, char::from(byte));
        }
    }
}

/// Writes `c` at the cursor, `width` columns wide, and advances. A zero-width `c` attaches to the previous cell
/// instead.
fn write_char(screen: &mut Screen, c: char, width: Width, opts: PrintOpts) {
    let span = match width {
        Width::Zero => return attach_zero_width(screen, c),
        Width::Narrow => 1,
        Width::Wide => 2,
    };
    let cols = screen.grid.size().cols();
    if span > cols {
        return;
    }
    settle_pending_wrap(screen, opts);
    if span == 2 && screen.cursor.col + 1 == cols {
        if opts.autowrap {
            leave_leading_spacer(screen);
            screen.wrap_line();
        } else {
            screen.cursor.col = cols - 2;
        }
    }
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    if opts.insert {
        make_room(screen, span);
    }
    screen.grid.clear_wide_pair(row, col);
    screen.grid.clear_wide_pair(row, col + span - 1);
    let pen = screen.cursor.pen;
    let cells = screen.grid.row_mut(row);
    if span == 2 {
        cells.fill(
            usize::from(col)..usize::from(col) + 1,
            Cell::new(c, pen).with_kind(CellKind::Wide),
        );
        cells.fill(
            usize::from(col) + 1..usize::from(col) + 2,
            Cell::new(' ', pen).with_kind(CellKind::Spacer),
        );
    } else {
        cells.fill(usize::from(col)..usize::from(col) + 1, Cell::new(c, pen));
    }
    advance(screen, span, opts);
}

/// Writes a run of printable ASCII, with the result of calling [`write_char`] for each byte. The caller
/// guarantees GL is ASCII and insert mode is off.
fn write_ascii(screen: &mut Screen, run: &[u8], opts: PrintOpts) {
    let cols = screen.grid.size().cols();
    let mut rest = run;
    while !rest.is_empty() {
        settle_pending_wrap(screen, opts);
        let (row, col) = (screen.cursor.row, screen.cursor.col);
        let room = cols - col;
        let take = u16::try_from(rest.len()).map_or(room, |len| len.min(room));
        let (chunk, tail) = rest.split_at(usize::from(take));
        // Without autowrap only the last byte survives past the right edge.
        rest = if opts.autowrap || tail.is_empty() {
            tail
        } else {
            &tail[tail.len() - 1..]
        };

        screen.grid.clear_wide_pair(row, col);
        screen.grid.clear_wide_pair(row, col + take - 1);
        let pen = screen.cursor.pen;
        let first = usize::from(col);
        let cells = screen.grid.row_mut(row);
        cells.clear_zero_width(first..first + chunk.len());
        for (cell, &byte) in cells.cells_mut()[first..].iter_mut().zip(chunk) {
            *cell = Cell::new(char::from(byte), pen);
        }
        advance(screen, take, opts);
    }
}

/// Attaches the zero-width `c` to the cell before the cursor: the cursor's own cell while a wrap is pending, the
/// head of a wide character when that cell is its spacer, and at column 0 the last character of a row that
/// wraps into this one. Anywhere else it is dropped.
fn attach_zero_width(screen: &mut Screen, c: char) {
    let Some((row, col)) = mark_target(screen) else {
        return;
    };
    screen.grid.row_mut(row).push_zero_width(col, c);
}

fn mark_target(screen: &Screen) -> Option<(u16, usize)> {
    let cursor = screen.cursor;
    let (row, col) = if cursor.pending_wrap {
        (cursor.row, usize::from(cursor.col))
    } else if cursor.col > 0 {
        (cursor.row, usize::from(cursor.col) - 1)
    } else {
        let above = screen
            .grid
            .rows()
            .get(usize::from(cursor.row.checked_sub(1)?))?;
        let col = above.cells().iter().rposition(|cell| !cell.is_spacer())?;
        return above.wraps().then_some((cursor.row - 1, col));
    };
    let cells = screen.grid.rows()[usize::from(row)].cells();
    match cells[col].kind() {
        CellKind::Spacer => col.checked_sub(1).map(|head| (row, head)),
        _ => Some((row, col)),
    }
}

/// Starts the next row first when the last print left a wrap pending and autowrap still wants it.
fn settle_pending_wrap(screen: &mut Screen, opts: PrintOpts) {
    if screen.cursor.pending_wrap {
        if opts.autowrap {
            screen.wrap_line();
        } else {
            screen.cursor.pending_wrap = false;
        }
    }
}

/// Marks the last column as the empty end of a row whose wide character moved to the next.
fn leave_leading_spacer(screen: &mut Screen) {
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    screen.grid.clear_wide_pair(row, col);
    let spacer = Cell::new(' ', screen.cursor.erase).with_kind(CellKind::LeadingSpacer);
    let col = usize::from(col);
    screen.grid.row_mut(row).fill(col..col + 1, spacer);
}

/// Moves the cursor past `span` written columns; past the last column it stays there, wrap pending if autowrap.
fn advance(screen: &mut Screen, span: u16, opts: PrintOpts) {
    let last = screen.grid.size().cols() - 1;
    let next = screen.cursor.col + span;
    if next > last {
        screen.cursor.col = last;
        screen.cursor.pending_wrap = opts.autowrap;
    } else {
        screen.cursor.col = next;
    }
}

#[cfg(test)]
mod tests;
