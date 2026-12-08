//! Expectations: what must hold after a case's steps, parsed from `[case.expect]`.

use std::collections::{BTreeMap, BTreeSet};

use jetty_vt::{AnsiMode, Color, CursorShape, DecMode, KittyFlags, ModifyOtherKeys};
use serde::Deserialize;
use toml::Value;

use super::{ATTR_NAMES, EVENT_KINDS, unescape};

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
    /// The exact set of attribute names (from [`ATTR_NAMES`]), if checked.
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
}

impl ModeName {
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
    DecMode::ALL
        .into_iter()
        .map(ModeName::Dec)
        .chain(AnsiMode::ALL.into_iter().map(ModeName::Ansi))
        .chain([ModeName::Keypad])
        .map(ModeName::name)
        .collect()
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

/// What an expectation is validated against.
pub(super) struct Context<'a> {
    pub(super) cols: usize,
    pub(super) rows: usize,
    pub(super) marks: &'a BTreeSet<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawExpect {
    screen: Option<Vec<String>>,
    scrollback: Option<Vec<String>>,
    cursor: Option<[usize; 2]>,
    pending_wrap: Option<bool>,
    wrapped: Option<Vec<usize>>,
    #[serde(default)]
    cells: Vec<RawCell>,
    modes: Option<RawModes>,
    kitty_flags: Option<u8>,
    modify_other_keys: Option<u8>,
    cursor_shape: Option<String>,
    cursor_blink: Option<bool>,
    output: Option<Vec<RawOutput>>,
    damage: Option<RawDamage>,
    #[serde(default)]
    positions: BTreeMap<String, Value>,
    viewport: Option<RawViewport>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCell {
    row: usize,
    col: usize,
    text: Option<String>,
    kind: Option<String>,
    attrs: Option<Vec<String>>,
    fg: Option<String>,
    bg: Option<String>,
    underline_color: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModes {
    #[serde(default)]
    set: Vec<String>,
    #[serde(default)]
    reset: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOutput {
    reply: Option<String>,
    input: Option<String>,
    event: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDamage {
    rows: Option<Vec<usize>>,
    full: Option<bool>,
    cursor_or_modes: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawViewport {
    offset: usize,
    rows: Vec<String>,
}

/// Parses and validates an expectation against the final size and the marks the steps define.
///
/// # Errors
///
/// A message naming the field and the broken rule.
pub(super) fn parse(raw: RawExpect, cx: &Context) -> Result<Expect, String> {
    let (cols, rows) = (cx.cols, cx.rows);
    let in_rows = |what: &str, values: &[usize]| match values.iter().find(|r| **r >= rows) {
        Some(r) => Err(format!("{what} row {r} is outside the {rows} final rows")),
        None => Ok(()),
    };
    let lines = |what: &str, lines: &[String]| {
        if lines.len() == rows {
            Ok(())
        } else {
            Err(format!(
                "{what} has {} lines, expected {rows} (the size after the last resize)",
                lines.len()
            ))
        }
    };
    if let Some(screen) = &raw.screen {
        lines("screen", screen)?;
    }
    if let Some([row, col]) = raw.cursor
        && (row >= rows || col >= cols)
    {
        return Err("cursor is outside the final size".to_owned());
    }
    if let Some(wrapped) = &raw.wrapped {
        in_rows("wrapped", wrapped)?;
    }
    if let Some(rows) = raw.damage.as_ref().and_then(|d| d.rows.as_ref()) {
        in_rows("damage.rows", rows)?;
    }
    if let Some(viewport) = &raw.viewport {
        lines("viewport.rows", &viewport.rows)?;
    }
    Ok(Expect {
        cursor: raw.cursor.map(|[row, col]| (row, col)),
        cells: raw
            .cells
            .into_iter()
            .map(|cell| cell_expect(cell, cx))
            .collect::<Result<_, _>>()?,
        modes: raw.modes.map(modes_expect).transpose()?,
        kitty_flags: raw.kitty_flags.map(kitty_flags).transpose()?,
        modify_other_keys: raw.modify_other_keys.map(modify_other_keys).transpose()?,
        cursor_shape: raw.cursor_shape.as_deref().map(cursor_shape).transpose()?,
        output: raw
            .output
            .map(|entries| entries.into_iter().map(output_expect).collect())
            .transpose()?,
        damage: raw.damage.map(|d| DamageExpect {
            rows: d.rows,
            full: d.full,
            cursor_or_modes: d.cursor_or_modes,
        }),
        positions: raw
            .positions
            .into_iter()
            .map(|(name, value)| position_expect(&name, &value, cx).map(|p| (name, p)))
            .collect::<Result<_, _>>()?,
        viewport: raw.viewport.map(|v| ViewportExpect {
            offset: v.offset,
            rows: v.rows,
        }),
        screen: raw.screen,
        scrollback: raw.scrollback,
        pending_wrap: raw.pending_wrap,
        wrapped: raw.wrapped,
        cursor_blink: raw.cursor_blink,
    })
}

fn cell_expect(raw: RawCell, cx: &Context) -> Result<CellExpect, String> {
    if raw.row >= cx.rows || raw.col >= cx.cols {
        return Err(format!(
            "cell ({}, {}) is outside the final size",
            raw.row, raw.col
        ));
    }
    if let Some(names) = &raw.attrs
        && let Some(bad) = names
            .iter()
            .find(|n| !ATTR_NAMES.iter().any(|(k, _)| k == n))
    {
        return Err(format!("unknown attribute {bad:?}"));
    }
    let color = |what: &str, text: Option<String>| {
        text.map(|t| parse_color(&t).ok_or_else(|| format!("{what}: bad color {t:?}")))
            .transpose()
    };
    Ok(CellExpect {
        row: raw.row,
        col: raw.col,
        text: raw.text,
        kind: raw.kind.as_deref().map(cell_kind).transpose()?,
        attrs: raw.attrs,
        fg: color("fg", raw.fg)?,
        bg: color("bg", raw.bg)?,
        underline_color: color("underline_color", raw.underline_color)?,
    })
}

fn cell_kind(name: &str) -> Result<KindExpect, String> {
    match name {
        "narrow" => Ok(KindExpect::Narrow),
        "wide" => Ok(KindExpect::Wide),
        "spacer" => Ok(KindExpect::Spacer),
        other => Err(format!("unknown cell kind {other:?}")),
    }
}

/// `default`, a palette index `0` to `255`, or `#rrggbb`.
fn parse_color(text: &str) -> Option<Color> {
    if text == "default" {
        return Some(Color::Default);
    }
    if let Some(hex) = text.strip_prefix('#') {
        let digits = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return digits
            .then(|| Some(Color::Rgb(channel(0)?, channel(2)?, channel(4)?)))
            .flatten();
    }
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    digits
        .then(|| text.parse().ok().map(Color::Indexed))
        .flatten()
}

fn modes_expect(raw: RawModes) -> Result<ModesExpect, String> {
    let parse = |names: Vec<String>| -> Result<Vec<ModeName>, String> {
        names
            .into_iter()
            .map(|n| ModeName::parse(&n).ok_or_else(|| format!("unknown mode {n:?}")))
            .collect()
    };
    if let Some(both) = raw.set.iter().find(|name| raw.reset.contains(name)) {
        return Err(format!("mode {both:?} is in both set and reset"));
    }
    Ok(ModesExpect {
        set: parse(raw.set)?,
        reset: parse(raw.reset)?,
    })
}

fn kitty_flags(bits: u8) -> Result<KittyFlags, String> {
    let flags = KittyFlags::from_bits_truncate(bits);
    (flags.bits() == bits)
        .then_some(flags)
        .ok_or_else(|| format!("kitty_flags {bits} sets bits no flag has"))
}

fn modify_other_keys(level: u8) -> Result<ModifyOtherKeys, String> {
    match level {
        0 => Ok(ModifyOtherKeys::Off),
        1 => Ok(ModifyOtherKeys::Level1),
        2 => Ok(ModifyOtherKeys::Level2),
        other => Err(format!("modify_other_keys {other} is not 0, 1 or 2")),
    }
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

fn cursor_shape(name: &str) -> Result<CursorShape, String> {
    match name {
        "unset" => Ok(CursorShape::Unset),
        "block" => Ok(CursorShape::Block),
        "underline" => Ok(CursorShape::Underline),
        "bar" => Ok(CursorShape::Bar),
        other => Err(format!(
            "cursor_shape {other:?} is not unset, block, underline or bar"
        )),
    }
}

fn output_expect(raw: RawOutput) -> Result<OutputExpect, String> {
    match (raw.reply, raw.input, raw.event) {
        (Some(bytes), None, None) => Ok(OutputExpect::Reply(unescape(&bytes)?)),
        (None, Some(bytes), None) => Ok(OutputExpect::Input(unescape(&bytes)?)),
        (None, None, Some(text)) => {
            let kind = text.split(' ').next().unwrap_or_default();
            if EVENT_KINDS.contains(&kind) {
                Ok(OutputExpect::Event(text))
            } else {
                Err(format!("unknown event {kind:?} in output"))
            }
        }
        _ => Err("an output entry has exactly one of reply, input, event".to_owned()),
    }
}

fn position_expect(name: &str, value: &Value, cx: &Context) -> Result<PositionExpect, String> {
    if !cx.marks.contains(name) {
        return Err(format!(
            "positions names mark {name:?}, which no step defines"
        ));
    }
    if matches!(value, Value::String(s) if s == "gone") {
        return Ok(PositionExpect::Gone);
    }
    let point = value.as_array().and_then(|a| match a.as_slice() {
        [row, col] => Some((row.as_integer()?, usize::try_from(col.as_integer()?).ok()?)),
        _ => None,
    });
    point
        .map(|(row, col)| PositionExpect::At(row, col))
        .ok_or_else(|| format!("position of {name:?} is [row, col] or \"gone\""))
}
