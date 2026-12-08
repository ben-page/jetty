//! The terminal's state: screens, cursor, modes and the state each later feature keeps.

mod charset;
mod modes;
mod screen;
mod screens;
mod sync;
mod tabs;
mod title;
mod viewport;

pub use modes::{
    AnsiMode, CursorShape, DecMode, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseEncoding,
    MouseTracking,
};

pub(crate) use charset::{Charset, Charsets};
pub(crate) use modes::{CursorStyle, KITTY_STACK_DEPTH, KittyStack};
pub(crate) use screen::{Cursor, Margins, SavedCursor, Screen};
pub(crate) use screens::Screens;
pub(crate) use sync::SyncState;
pub(crate) use title::{MAX_TITLE_BYTES, SavedTitles, TitleState};
pub(crate) use viewport::Viewport;

use crate::config::Config;
use crate::grid::Styles;

/// Everything a terminal remembers between bytes. Each field is owned by one module; the operations in `ops` take
/// the whole aggregate and touch the parts they need.
#[derive(Debug)]
pub(crate) struct State {
    pub(crate) config: Config,
    pub(crate) screens: Screens,
    /// Terminal-wide: both screens share one set of modes.
    pub(crate) modes: Modes,
    pub(crate) styles: Styles,
    pub(crate) cursor_style: CursorStyle,
    /// The last character printed, for `REP`.
    pub(crate) last_printed: Option<char>,
    pub(crate) title: TitleState,
    pub(crate) sync: SyncState,
    pub(crate) viewport: Viewport,
}

impl State {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            screens: Screens::new(&config),
            modes: Modes::default(),
            styles: Styles::new(),
            cursor_style: CursorStyle::default(),
            last_printed: None,
            title: TitleState::default(),
            sync: SyncState::default(),
            viewport: Viewport::default(),
            config,
        }
    }
}
