//! Mode hooks and cursor style.

use crate::ops::Ctx;
use crate::state::{CursorStyle, DecMode};

/// Sets the cursor shape and blink to `style` (DECSCUSR, `CSI Ps SP q`). The blink is also stored as mode `?12`,
/// the one blink state that DECSCUSR and `?12` share.
pub(crate) fn set_cursor_style(ctx: &mut Ctx<'_>, style: CursorStyle) {
    ctx.state.cursor_style = style;
    ctx.state.modes.set_dec(DecMode::CursorBlink, style.blink);
}

/// Handles the 80/132 column mode (DECCOLM, `?3`) as xterm does with its `c132` resource off, the default: it acts
/// only when 132 columns are allowed, and the mode flag changes only then. 132 columns are never allowed, so the hook
/// declines to store the flag and DECRQM keeps answering "reset"; no text, cursor or margin changes.
pub(crate) fn column_mode_changed(_ctx: &mut Ctx<'_>, _on: bool) {}

/// Sets the cursor-blink mode (`?12`) and makes the cursor blink or not, keeping its shape. The flag and the cursor
/// style's blink are the one blink state that DECSCUSR also sets.
pub(crate) fn set_blink_mode(ctx: &mut Ctx<'_>, on: bool) {
    ctx.state.modes.set_dec(DecMode::CursorBlink, on);
    ctx.state.cursor_style.blink = on;
}
