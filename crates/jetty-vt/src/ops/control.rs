//! The C0 controls that move the cursor or ring the bell.

use super::{Ctx, print};
use crate::event::Event;
use crate::state::AnsiMode;

/// BEL: rings the bell.
pub(crate) fn bell(ctx: &mut Ctx<'_>) {
    ctx.emit(Event::Bell);
}

/// BS: one column left, ending a pending wrap.
pub(crate) fn backspace(ctx: &mut Ctx<'_>) {
    ctx.screen().backspace();
}

/// LF, VT and FF: one row down; with LNM set also to column 0.
pub(crate) fn linefeed(ctx: &mut Ctx<'_>) {
    let newline = ctx.state.modes.ansi(AnsiMode::Newline);
    let screen = ctx.screen();
    screen.linefeed();
    if newline {
        screen.carriage_return();
    }
}

/// CR: to column 0, ending a pending wrap.
pub(crate) fn carriage_return(ctx: &mut Ctx<'_>) {
    ctx.screen().carriage_return();
}

/// SUB: the parser has already cancelled the sequence in progress; the error character (U+2426) takes its place.
pub(crate) fn substitute(ctx: &mut Ctx<'_>) {
    print::print(ctx.state, '\u{2426}');
}
