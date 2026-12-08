//! Side effects of modes and cursor style.

use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::{CursorShape, CursorStyle, DecMode};

/// Sets the cursor shape and blink (DECSCUSR, `CSI Ps SP q`).
///
/// `0` or no parameter selects the host's cursor; a value above 6 changes nothing. The blink is also stored as mode
/// `?12`, the one blink state that DECSCUSR and `?12` share.
pub(crate) fn set_cursor_style(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let (shape, blink) = match seq.params.value(0) {
        0 => (CursorShape::Unset, false),
        1 => (CursorShape::Block, true),
        2 => (CursorShape::Block, false),
        3 => (CursorShape::Underline, true),
        4 => (CursorShape::Underline, false),
        5 => (CursorShape::Bar, true),
        6 => (CursorShape::Bar, false),
        _ => return,
    };
    ctx.state.cursor_style = CursorStyle { shape, blink };
    ctx.state.modes.set_dec(DecMode::CursorBlink, blink);
}

/// Handles the 80/132 column mode (DECCOLM, `?3`) as xterm does with its `c132` resource off, the default: it acts
/// only when 132 columns are allowed, and the mode flag changes only then. The flag the caller stored is cleared, so
/// DECRQM keeps answering "reset"; no text, cursor or margin changes.
pub(crate) fn column_mode_changed(ctx: &mut Ctx<'_>, _on: bool, _was: bool) {
    ctx.state.modes.set_dec(DecMode::Columns132, false);
}

/// Makes the cursor blink or not (`?12`), keeping its shape.
pub(crate) fn blink_mode_changed(ctx: &mut Ctx<'_>, on: bool, _was: bool) {
    ctx.state.cursor_style.blink = on;
}
