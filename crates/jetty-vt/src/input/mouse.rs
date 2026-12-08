//! Mouse input types.

use super::Modifiers;

/// A mouse event at a cell of the live screen.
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
    WheelLeft,
    /// The wheel turned right.
    WheelRight,
    /// The back button.
    Back,
    /// The forward button.
    Forward,
}
