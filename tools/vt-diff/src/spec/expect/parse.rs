//! Parsing and validating `[case.expect]` into the expectation model.

use std::collections::{BTreeMap, BTreeSet};

use jetty_vt::{Color, CursorShape, KittyFlags, ModifyOtherKeys};
use serde::Deserialize;
use toml::Value;

use super::{
    CellExpect, DamageExpect, Expect, KindExpect, ModeName, ModesExpect, OutputExpect,
    PositionExpect, ViewportExpect,
};
use crate::spec::value::point;
use crate::spec::{ATTR_NAMES, EVENT_KINDS, unescape};

/// What an expectation is validated against.
pub(in crate::spec) struct Context<'a> {
    pub(in crate::spec) cols: usize,
    pub(in crate::spec) rows: usize,
    pub(in crate::spec) marks: &'a BTreeSet<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::spec) struct RawExpect {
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
pub(in crate::spec) fn parse(raw: RawExpect, cx: &Context) -> Result<Expect, String> {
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
    point(value)
        .map(|(row, col)| PositionExpect::At(row, col))
        .ok_or_else(|| format!("position of {name:?} is [row, col] or \"gone\""))
}
