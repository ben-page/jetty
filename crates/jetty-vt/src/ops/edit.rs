//! Editing operations: insert and delete characters and lines, REP, DECALN, insert mode.

use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::{Screen, State};

/// Called before every control, ESC, CSI other than REP, OSC and DCS: they end what `REP` would repeat.
/// Body: plan 02.
pub(crate) fn note_control(_state: &mut State) {}

/// Opens `cells` columns at the cursor before a write in insert mode (IRM). Body: plan 02.
pub(crate) fn make_room(_screen: &mut Screen, _cells: u16) {}

/// Inserts blank characters (ICH). Body: plan 02.
pub(crate) fn insert_chars(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Inserts blank lines (IL). Body: plan 02.
pub(crate) fn insert_lines(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Deletes lines (DL). Body: plan 02.
pub(crate) fn delete_lines(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Deletes characters (DCH). Body: plan 02.
pub(crate) fn delete_chars(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Repeats the last printed character (REP). Body: plan 02.
pub(crate) fn repeat(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Fills the screen with `E` (DECALN). Body: plan 02.
pub(crate) fn alignment_test(_ctx: &mut Ctx<'_>) {}
