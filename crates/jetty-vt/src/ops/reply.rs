//! Replies to queries: device attributes, status reports and mode reports.

use crate::config::ReplyKind;
use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::{AnsiMode, DecMode, Modes, Screen};

/// The `Pm` value of a DECRPM reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModeReport {
    NotRecognized = 0,
    Set = 1,
    Reset = 2,
    PermanentlyReset = 4,
}

impl ModeReport {
    fn of(on: bool) -> Self {
        if on { Self::Set } else { Self::Reset }
    }
}

/// Answers `ESC Z` like DA1.
pub(crate) fn decid(ctx: &mut Ctx<'_>) {
    send_primary_attributes(ctx);
}

/// Answers DA1 (`CSI c`, `CSI 0 c`) with the configured identity.
pub(crate) fn primary_attributes(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if seq.params.value(0) == 0 {
        send_primary_attributes(ctx);
    }
}

/// Answers DA2 (`CSI > c`, `CSI > 0 c`) with the configured terminal kind and version.
pub(crate) fn secondary_attributes(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if seq.params.value(0) != 0 {
        return;
    }
    let identity = &ctx.state.config.identity;
    let text = format!("\x1b[>{};{};0c", identity.da2_kind, identity.da2_version);
    ctx.reply(ReplyKind::SecondaryAttributes, text.as_bytes());
}

/// Answers DSR 5 (status) and DSR 6 (cursor position); other codes get no reply.
pub(crate) fn device_status(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        5 => ctx.reply(ReplyKind::Status, b"\x1b[0n"),
        6 => {
            let origin = ctx.state.modes.dec(DecMode::Origin);
            let (row, col) = cursor_report(ctx.screen(), origin);
            let text = format!("\x1b[{row};{col}R");
            ctx.reply(ReplyKind::CursorPosition, text.as_bytes());
        }
        _ => {}
    }
}

/// Reports an ANSI mode (DECRQM, `CSI Pm $ p`).
pub(crate) fn request_ansi_mode(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let mode = seq.params.value(0);
    let report = ansi_mode_report(&ctx.state.modes, mode);
    let text = format!("\x1b[{mode};{}$y", report as u8);
    ctx.reply(ReplyKind::ModeReport, text.as_bytes());
}

/// Reports a DEC private mode (DECRQM, `CSI ? Pm $ p`).
pub(crate) fn request_dec_mode(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let mode = seq.params.value(0);
    let report = dec_mode_report(&ctx.state.modes, mode);
    let text = format!("\x1b[?{mode};{}$y", report as u8);
    ctx.reply(ReplyKind::ModeReport, text.as_bytes());
}

/// Reports the text area size in characters (`CSI 18 t`): `CSI 8 ; rows ; cols t`.
pub(crate) fn text_area_size(ctx: &mut Ctx<'_>) {
    let size = ctx.screen().grid.size();
    let text = format!("\x1b[8;{};{}t", size.rows(), size.cols());
    ctx.reply(ReplyKind::TextAreaSize, text.as_bytes());
}

fn send_primary_attributes(ctx: &mut Ctx<'_>) {
    let parameters: Vec<String> = ctx
        .state
        .config
        .identity
        .da1
        .iter()
        .map(u16::to_string)
        .collect();
    let text = format!("\x1b[?{}c", parameters.join(";"));
    ctx.reply(ReplyKind::PrimaryAttributes, text.as_bytes());
}

fn ansi_mode_report(modes: &Modes, mode: u16) -> ModeReport {
    match AnsiMode::from_number(mode) {
        Some(known) => ModeReport::of(modes.ansi(known)),
        None if matches!(mode, 1 | 5 | 7 | 10 | 11 | 13..=19) => ModeReport::PermanentlyReset,
        None => ModeReport::NotRecognized,
    }
}

fn dec_mode_report(modes: &Modes, mode: u16) -> ModeReport {
    match DecMode::from_number(mode) {
        Some(known) => ModeReport::of(modes.dec(known)),
        None if mode == 8 => ModeReport::PermanentlyReset,
        None => ModeReport::NotRecognized,
    }
}

/// The cursor's 1-based `(row, col)` for a cursor position report; with `origin` the row is relative to the top
/// margin. A pending wrap still reports the last column.
fn cursor_report(screen: &Screen, origin: bool) -> (u16, u16) {
    let top = if origin { screen.margins.top } else { 0 };
    (
        (screen.cursor.row + 1).saturating_sub(top),
        screen.cursor.col + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Size;

    #[test]
    fn cursor_report_is_origin_relative() {
        let mut screen = Screen::new(Size::new(10, 5), 0);
        screen.margins.top = 1;
        screen.margins.bottom = 3;
        screen.cursor.row = 2;
        screen.cursor.col = 4;
        assert_eq!(cursor_report(&screen, true), (2, 5));
        assert_eq!(cursor_report(&screen, false), (3, 5));
    }
}
