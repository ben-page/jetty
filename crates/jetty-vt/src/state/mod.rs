//! The terminal's state.

mod charset;
mod modes;
mod screen;
mod tabs;

pub use modes::{
    AnsiMode, CursorShape, DecMode, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseEncoding,
    MouseTracking,
};

#[expect(unused_imports, reason = "first used by the state aggregate in Task 6")]
pub(crate) use modes::{CursorStyle, KITTY_STACK_DEPTH, KittyStack};
pub(crate) use screen::Screen;
