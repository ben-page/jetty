//! Mouse input types.

use super::Modifiers;

/// A mouse event at a cell of the live screen.
///
/// The host's half of the contract: `row` and `col` are 0-based cells of the live screen; send [`MouseKind::Move`]
/// only when the pointer enters a different cell; a move's `button` is the lowest button held, or
/// [`MouseButton::None`]; wheel buttons arrive as [`MouseKind::Press`] only. On the alternate screen with no mouse
/// tracking, a wheel press may come back as a cursor key (DECSET 1007).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    /// What happened.
    pub kind: MouseKind,
    /// The button involved.
    pub button: MouseButton,
    /// The row, 0 at the top of the screen.
    pub row: u16,
    /// The column, 0 at the left.
    pub col: u16,
    /// The modifiers held.
    pub mods: Modifiers,
}

/// What a mouse did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    /// A button went down.
    Press,
    /// A button came up.
    Release,
    /// The pointer moved.
    Move,
}

/// A mouse button, or a wheel direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    /// The left button.
    Left,
    /// The middle button.
    Middle,
    /// The right button.
    Right,
    /// No button: a move with nothing held.
    None,
    /// The wheel turned up.
    WheelUp,
    /// The wheel turned down.
    WheelDown,
    /// The wheel turned left.
    ///
    /// No product code names this yet, and no open issue wants it: it completes the mouse protocol's button set.
    WheelLeft,
    /// The wheel turned right.
    ///
    /// No product code names this yet, and no open issue wants it: it completes the mouse protocol's button set.
    WheelRight,
    /// The back button.
    ///
    /// No product code names this yet, and no open issue wants it: it completes the mouse protocol's button set.
    Back,
    /// The forward button.
    ///
    /// No product code names this yet, and no open issue wants it: it completes the mouse protocol's button set.
    Forward,
}
