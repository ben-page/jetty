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
pub(crate) use modes::CursorStyle;
pub(crate) use screen::{Cursor, Margins, SavedCursor, Screen};
pub(crate) use screens::Screens;
pub(crate) use sync::SyncState;
pub(crate) use title::{MAX_TITLE_BYTES, SavedTitles, TitleState};
pub(crate) use viewport::Viewport;

use std::sync::Arc;

use crate::config::Config;
use crate::grid::{Links, Styles};

/// The modes xterm keeps through a full reset because their defaults come from resources, not from the terminal.
const KEPT_BY_RIS: [DecMode; 2] = [DecMode::AlternateScroll, DecMode::UrgencyOnBell];

/// The longest OSC 7 payload kept as the working folder; a longer one leaves the folder unknown.
pub(crate) const MAX_CWD_BYTES: usize = 4096;

/// Everything a terminal remembers between bytes. Each field is owned by one module; the operations in `ops` take
/// the whole aggregate and touch the parts they need.
#[derive(Debug)]
pub(crate) struct State {
    pub(crate) config: Config,
    pub(crate) screens: Screens,
    /// Terminal-wide: both screens share one set of modes.
    pub(crate) modes: Modes,
    pub(crate) styles: Styles,
    /// The OSC 8 links the styles refer to.
    pub(crate) links: Links,
    pub(crate) cursor_style: CursorStyle,
    /// The last character printed, for `REP`.
    pub(crate) last_printed: Option<char>,
    pub(crate) title: TitleState,
    pub(crate) sync: SyncState,
    pub(crate) viewport: Viewport,
    /// The raw payload of the last OSC 7, shared with the rows the shell marks stamp; `None` when none came, it was
    /// empty or it was over [`MAX_CWD_BYTES`].
    pub(crate) cwd: Option<Arc<[u8]>>,
}

impl State {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            screens: Screens::new(&config),
            modes: Modes::default(),
            styles: Styles::new(),
            links: Links::new(),
            cursor_style: CursorStyle::default(),
            last_printed: None,
            title: TitleState::default(),
            sync: SyncState::default(),
            viewport: Viewport::default(),
            cwd: None,
            config,
        }
    }

    /// Resets to the power-on state in place (RIS). Kept: the configuration, and with it the size; the titles and
    /// their stack; the resource-backed modes ([`KEPT_BY_RIS`]); line numbering, which keeps rising. Everything else
    /// is as [`State::new`] makes it: both screens blank with the primary active and no scrollback, the other modes,
    /// the styles and their OSC 8 links, the cursor style, `REP`'s character and the viewport at their defaults, and
    /// a synchronized update ended as `?2026l` ends it (the cap, an owed frame and the release count stay, so RIS
    /// cannot extend a hold).
    /// The destructuring names every field, so a field added to `State` must be placed here.
    pub(crate) fn reset(&mut self) {
        let Self {
            config: _,
            screens,
            modes,
            styles,
            links,
            cursor_style,
            last_printed,
            title: _,
            sync,
            viewport,
            cwd,
        } = self;
        screens.reset();
        let kept = KEPT_BY_RIS.map(|mode| (mode, modes.dec(mode)));
        *modes = Modes::default();
        for (mode, on) in kept {
            modes.set_dec(mode, on);
        }
        *styles = Styles::new();
        *links = Links::new();
        *cursor_style = CursorStyle::default();
        *last_printed = None;
        sync.end();
        *viewport = Viewport::default();
        *cwd = None;
    }
}
