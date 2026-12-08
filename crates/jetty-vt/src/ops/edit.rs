//! Editing operations: insert and delete characters and lines, REP, DECALN, insert mode.

use crate::state::Screen;

/// Opens `cells` columns at the cursor before a write in insert mode (IRM). Body: plan 02.
pub(crate) fn make_room(_screen: &mut Screen, _cells: u16) {}
