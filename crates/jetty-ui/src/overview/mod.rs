//! The Overview: one list of rows over every workspace, its grouping,
//! filter and search, selection, row actions and what each action does (the
//! model), and the overlay a window draws (a centred panel over the dimmed
//! window, or the whole pane area of a window with no workspace: the
//! toolbar, rows, Clear all, a live preview you can type into, the row
//! menu).
//!
//! The model is pure data in, data out: `OverviewView` is the server's
//! snapshot; [`rows`] flattens it for one window, [`row_actions`] says what
//! a row offers and [`outcome`] what choosing an action does. The overlay's
//! state (`overlay`, `keys`) is logic tested without a window; `frame`,
//! `list` (with `card`, the workspace grouping's cards) and `preview` draw
//! it, and the window carries out its effects and shows its dialogs
//! (`dialogs`).

mod actions;
mod card;
pub(crate) mod dialogs;
pub(crate) mod frame;
mod keys;
mod list;
mod model;
pub(crate) mod overlay;
#[cfg(test)]
mod overlay_tests;
pub(crate) mod preview;
#[cfg(test)]
mod tests;

pub use actions::{Outcome, RowAction, outcome, quit_all_text, row_actions};
#[cfg(test)]
pub(crate) use card::CARD_GAP;
pub(crate) use model::terminal_title;
pub use model::{
    Collapsed, GroupBy, Keep, ListOptions, Place, Row, STATUS_ORDER, StateFilter, rows, select_next,
};
pub use overlay::Focus;
pub use preview::visible_rows;
