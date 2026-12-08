//! Cursor motion, save and restore.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Saves the cursor (DECSC). Body: plan 02.
pub(crate) fn save_cursor(_ctx: &mut Ctx<'_>) {}

/// Restores the saved cursor (DECRC). Body: plan 02.
pub(crate) fn restore_cursor(_ctx: &mut Ctx<'_>) {}

/// Moves the cursor up (CUU). Body: plan 02.
pub(crate) fn up(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves the cursor down (CUD). Body: plan 02.
pub(crate) fn down(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves the cursor down by rows (VPR). Body: plan 02.
pub(crate) fn row_relative(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves the cursor right (CUF, HPR). Body: plan 02.
pub(crate) fn forward(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves the cursor left (CUB). Body: plan 02.
pub(crate) fn backward(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves down and to column 0 (CNL). Body: plan 02.
pub(crate) fn next_line(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves up and to column 0 (CPL). Body: plan 02.
pub(crate) fn previous_line(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves to a column (CHA, HPA). Body: plan 02.
pub(crate) fn column(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves to a row (VPA). Body: plan 02.
pub(crate) fn row(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves to a row and column (CUP, HVP). Body: plan 02.
pub(crate) fn position(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Saves the cursor (SCOSC, `CSI s`). Body: plan 02.
pub(crate) fn save_cursor_sco(_ctx: &mut Ctx<'_>) {}

/// Restores the saved cursor (SCORC, `CSI u`). Body: plan 02.
pub(crate) fn restore_cursor_sco(_ctx: &mut Ctx<'_>) {}

/// Homes the cursor when origin mode (DECOM) changes. Body: plan 02.
pub(crate) fn origin_mode_changed(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}
