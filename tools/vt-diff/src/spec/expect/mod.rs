//! Expectations: what must hold after a case's steps, parsed from `[case.expect]`.

mod parse;

use std::collections::BTreeMap;

use jetty_vt::{AnsiMode, Color, CursorShape, DecMode, KittyFlags, ModifyOtherKeys};

pub(in crate::spec) use parse::{Context, RawExpect, parse};

/// The expected end state; at least one field is set, or the case has a query step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expect {
    /// Each row's text with trailing spaces trimmed; exactly the final rows.
    pub screen: Option<Vec<String>>,
    /// Every history row, oldest first.
    pub scrollback: Option<Vec<String>>,
    /// Cursor row and column, 0-based.
    pub cursor: Option<(usize, usize)>,
    /// Whether the cursor waits to wrap.
    pub pending_wrap: Option<bool>,
    /// Exactly the screen rows that soft-wrap into the next.
    pub wrapped: Option<Vec<usize>>,
    /// Individual cell expectations.
    pub cells: Vec<CellExpect>,
    /// Modes that are set and modes that are reset.
    pub modes: Option<ModesExpect>,
    /// The kitty keyboard flags in force.
    pub kitty_flags: Option<KittyFlags>,
    /// The `modifyOtherKeys` level.
    pub modify_other_keys: Option<ModifyOtherKeys>,
    /// The cursor shape a program set.
    pub cursor_shape: Option<CursorShape>,
    /// Whether the cursor blinks.
    pub cursor_blink: Option<bool>,
    /// Everything the engine sent during the case, in order.
    pub output: Option<Vec<OutputExpect>>,
    /// What the next damage take reports.
    pub damage: Option<DamageExpect>,
    /// Where each named mark ended up.
    pub positions: BTreeMap<String, PositionExpect>,
    /// The viewport after the case.
    pub viewport: Option<ViewportExpect>,
}

impl Expect {
    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Expect::default()
    }
}

/// The expectation for one cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellExpect {
    /// Row, 0-based.
    pub row: usize,
    /// Column, 0-based.
    pub col: usize,
    /// The cell's text, if checked.
    pub text: Option<String>,
    /// The cell's width kind, if checked.
    pub kind: Option<KindExpect>,
    /// The exact set of attribute names (from [`ATTR_NAMES`](super::ATTR_NAMES)), if checked.
    pub attrs: Option<Vec<String>>,
    /// The foreground, if checked.
    pub fg: Option<Color>,
    /// The background, if checked.
    pub bg: Option<Color>,
    /// The underline color, if checked.
    pub underline_color: Option<Color>,
}

/// The width kind of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindExpect {
    /// An ordinary one-column cell.
    Narrow,
    /// The first cell of a wide character.
    Wide,
    /// The second cell of a wide character, or the spacer left at a row end when one wrapped.
    Spacer,
}

/// A mode a case names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeName {
    /// A DEC private mode, written `?N`.
    Dec(DecMode),
    /// An ANSI mode, written `N`.
    Ansi(AnsiMode),
    /// Application keypad (DECKPAM), written `keypad`.
    Keypad,
}

impl ModeName {
    /// The mode a case's text names: `keypad`, `?N` or `N`, with `N` written canonically.
    fn parse(name: &str) -> Option<Self> {
        if name == "keypad" {
            return Some(Self::Keypad);
        }
        let (digits, private) = name
            .strip_prefix('?')
            .map_or((name, false), |digits| (digits, true));
        let number: u16 = digits
            .parse()
            .ok()
            .filter(|n: &u16| n.to_string() == digits)?;
        if private {
            DecMode::from_number(number).map(Self::Dec)
        } else {
            AnsiMode::from_number(number).map(Self::Ansi)
        }
    }

    /// Every mode a case may name: each v1 DEC mode, each ANSI mode, and the keypad.
    pub fn all() -> impl Iterator<Item = Self> {
        DecMode::ALL
            .into_iter()
            .map(Self::Dec)
            .chain(AnsiMode::ALL.into_iter().map(Self::Ansi))
            .chain([Self::Keypad])
    }

    /// The name a case writes: `?N`, `N` or `keypad`.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Dec(mode) => format!("?{}", mode.number()),
            Self::Ansi(mode) => mode.number().to_string(),
            Self::Keypad => "keypad".to_owned(),
        }
    }
}

/// Every mode name a case may use: `?N` for each v1 DEC mode, `N` for each ANSI mode, and `keypad`.
#[must_use]
pub fn mode_names() -> Vec<String> {
    ModeName::all().map(ModeName::name).collect()
}

/// Modes that must be set and modes that must be reset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModesExpect {
    /// Modes that must be on.
    pub set: Vec<ModeName>,
    /// Modes that must be off.
    pub reset: Vec<ModeName>,
}

/// One entry of the engine's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputExpect {
    /// An `Event::Reply` with these bytes.
    Reply(Vec<u8>),
    /// The bytes a host-input step produced.
    Input(Vec<u8>),
    /// Any other event, as its canonical text.
    Event(String),
}

/// What damage reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DamageExpect {
    /// Exactly the damaged rows.
    pub rows: Option<Vec<usize>>,
    /// Whether everything changed.
    pub full: Option<bool>,
    /// Whether the cursor or a mode changed.
    pub cursor_or_modes: Option<bool>,
}

/// Where a mark is expected to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionExpect {
    /// At this row (negative: history) and column.
    At(i64, usize),
    /// Scrolled out of the scrollback.
    Gone,
}

/// The viewport's expected state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewportExpect {
    /// Rows scrolled into history.
    pub offset: usize,
    /// Each viewport row's text with trailing spaces trimmed; exactly the final rows.
    pub rows: Vec<String>,
}

/// The `modify_other_keys` number a level is written as.
#[must_use]
pub fn modify_other_keys_level(level: ModifyOtherKeys) -> u8 {
    match level {
        ModifyOtherKeys::Off => 0,
        ModifyOtherKeys::Level1 => 1,
        ModifyOtherKeys::Level2 => 2,
    }
}

/// The `cursor_shape` name a shape is written as.
#[must_use]
pub fn cursor_shape_name(shape: CursorShape) -> &'static str {
    match shape {
        CursorShape::Block => "block",
        CursorShape::Underline => "underline",
        CursorShape::Bar => "bar",
        CursorShape::Unset => "unset",
    }
}
