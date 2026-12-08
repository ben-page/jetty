//! The Overview's model: one list of rows over every workspace, its filter,
//! selection, row actions and what each action does.
//!
//! Pure data in, data out. The overlay (`overlay`, drawn by the window) turns
//! rows into widgets and `Outcome`s into messages and dialogs; nothing here
//! touches egui or the socket. `OverviewView` is the server's snapshot;
//! [`rows`] flattens it for one window, [`row_actions`] says what a row
//! offers and [`outcome`] what choosing an action does.

mod actions;
mod model;
#[cfg(test)]
mod tests;

pub use actions::{Outcome, RowAction, outcome, quit_all_text, row_actions};
pub use model::{Collapsed, Place, Row, StateFilter, rows, select_next};
