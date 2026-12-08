//! Positions in a terminal's text, and the spans and searches that name them.
//!
//! A [`Pos`] mirrors the engine's position: it counts cells within a logical line, so it survives a resize and
//! names the same text until the engine evicts it.

use serde::{Deserialize, Serialize};

/// Which screen a position is on.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[non_exhaustive]
pub enum ScreenView {
    /// The primary screen, with its scrollback.
    #[default]
    Primary,
    /// The alternate screen.
    Alternate,
}

/// A cell's place in the terminal's text: a screen, a logical line, and a cell offset within it.
///
/// Positions order by screen, then line, then offset: the order the text reads in.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[non_exhaustive]
pub struct Pos {
    /// The screen.
    pub screen: ScreenView,
    /// The logical line, counted from the terminal's start.
    pub line: u64,
    /// The cell offset within the logical line.
    pub offset: u32,
}

impl Pos {
    /// The position at `offset` cells into `line` of `screen`.
    #[must_use]
    pub fn new(screen: ScreenView, line: u64, offset: u32) -> Self {
        Self {
            screen,
            line,
            offset,
        }
    }
}

/// A run of text between two positions.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PosRange {
    /// The first cell.
    pub start: Pos,
    /// The last cell, included.
    pub end: Pos,
}

impl PosRange {
    /// The range from `start` to `end`, both included.
    #[must_use]
    pub fn new(start: Pos, end: Pos) -> Self {
        Self { start, end }
    }
}

/// What a span request selects around a position.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpanKind {
    /// The word at the position.
    #[default]
    Word,
    /// The whole logical line.
    Line,
}
