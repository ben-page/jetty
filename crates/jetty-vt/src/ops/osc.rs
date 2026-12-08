//! OSC sequences that report something to the host: working directory, notifications, progress, shell marks.

use crate::event::{Event, Notification, NotifySource, ProgressReport, ProgressState, ShellMark};
use crate::ops::Ctx;
use crate::state::CursorShape;

/// The working directory changed (`OSC 7`). The payload is reported raw, empty included.
pub(crate) fn cwd(ctx: &mut Ctx<'_>, payload: &[u8]) {
    ctx.emit(Event::Cwd(payload.to_vec()));
}

/// A notification or a progress report (`OSC 9`). `ConEmu` commands other than progress are never notifications.
pub(crate) fn osc9(ctx: &mut Ctx<'_>, payload: &[u8]) {
    match conemu_command(payload) {
        Some((4, args)) => {
            if let Some(report) = progress(args) {
                ctx.emit(Event::Progress(report));
            }
        }
        Some(_) => {}
        None => ctx.emit(Event::Notification(Notification {
            source: NotifySource::Osc9,
            title: Vec::new(),
            body: payload.to_vec(),
        })),
    }
}

/// Sets the cursor shape (`OSC 50`), keeping the blink. Anything but Konsole's `CursorShape=` is a font request
/// and is ignored.
pub(crate) fn osc50(ctx: &mut Ctx<'_>, payload: &[u8]) {
    if let Some(shape) = konsole_cursor_shape(payload) {
        ctx.state.cursor_style.shape = shape;
    }
}

/// One chunk of a kitty notification (`OSC 99`): the metadata before the first `;` and the payload after it.
pub(crate) fn kitty_notification(ctx: &mut Ctx<'_>, payload: &[u8]) {
    let (metadata, payload) = split_once(payload, b';');
    ctx.emit(Event::KittyNotification {
        metadata: metadata.to_vec(),
        payload: payload.to_vec(),
    });
}

/// A notification (`OSC 777;notify;title;body`). Other verbs are ignored.
pub(crate) fn osc777(ctx: &mut Ctx<'_>, payload: &[u8]) {
    let mut parts = payload.splitn(3, |&byte| byte == b';');
    if parts.next() != Some(b"notify") {
        return;
    }
    let mut next = || parts.next().unwrap_or_default().to_vec();
    let title = next();
    let body = next();
    ctx.emit(Event::Notification(Notification {
        source: NotifySource::Osc777,
        title,
        body,
    }));
}

/// A program status report or query (`OSC 7501`); the payload `?` is the query.
pub(crate) fn program_status(ctx: &mut Ctx<'_>, payload: &[u8]) {
    ctx.emit(if payload == b"?" {
        Event::ProgramStatusQuery
    } else {
        Event::ProgramStatus(payload.to_vec())
    });
}

/// A shell integration mark reaches the host as an event (`OSC 133`, `OSC 633`); every kind is reported.
pub(crate) fn shell_mark(ctx: &mut Ctx<'_>, mark: ShellMark) {
    ctx.emit(Event::ShellMark(mark));
}

/// Splits `bytes` at the first `separator`; without one, everything is before it.
fn split_once(bytes: &[u8], separator: u8) -> (&[u8], &[u8]) {
    match bytes.iter().position(|&byte| byte == separator) {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (bytes, &[]),
    }
}

/// Reads a run of ASCII digits, saturating at `u16::MAX`. `None` when `digits` is empty or has another byte.
fn decimal(digits: &[u8]) -> Option<u16> {
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = digits.iter().fold(0u32, |value, &digit| {
        value
            .saturating_mul(10)
            .saturating_add(u32::from(digit - b'0'))
    });
    Some(u16::try_from(value).unwrap_or(u16::MAX))
}

/// A `ConEmu` command: ASCII digits, then `;` or the end. Returns the number and the bytes after the `;`.
fn conemu_command(payload: &[u8]) -> Option<(u16, &[u8])> {
    let (number, args) = split_once(payload, b';');
    Some((decimal(number)?, args))
}

/// `st[;pr]` after `4;`: the state, and for the states that show one, the percentage clamped to 100.
fn progress(args: &[u8]) -> Option<ProgressReport> {
    let (state, percent) = split_once(args, b';');
    let state = match decimal(state)? {
        0 => ProgressState::Remove,
        1 => ProgressState::Set,
        2 => ProgressState::Error,
        3 => ProgressState::Indeterminate,
        4 => ProgressState::Paused,
        _ => return None,
    };
    let percent = match state {
        ProgressState::Set | ProgressState::Error | ProgressState::Paused => {
            decimal(percent).map(|percent| u8::try_from(percent.min(100)).unwrap_or(100))
        }
        ProgressState::Remove | ProgressState::Indeterminate => None,
    };
    Some(ProgressReport { state, percent })
}

/// Konsole's `CursorShape=0|1|2`: block, bar, underline.
fn konsole_cursor_shape(payload: &[u8]) -> Option<CursorShape> {
    match payload.strip_prefix(b"CursorShape=")? {
        b"0" => Some(CursorShape::Block),
        b"1" => Some(CursorShape::Bar),
        b"2" => Some(CursorShape::Underline),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conemu_command_needs_digits_then_semicolon_or_end() {
        assert_eq!(conemu_command(b"4;1;5"), Some((4, &b"1;5"[..])));
        assert_eq!(conemu_command(b"12"), Some((12, &b""[..])));
        assert_eq!(conemu_command(b"1 file"), None);
        assert_eq!(conemu_command(b""), None);
        assert_eq!(conemu_command(b";x"), None);
        assert_eq!(conemu_command(b"99999999;x"), Some((65535, &b"x"[..])));
    }

    #[test]
    fn progress_parses_state_and_percent() {
        let report = |state, percent| Some(ProgressReport { state, percent });
        assert_eq!(progress(b"1;42"), report(ProgressState::Set, Some(42)));
        assert_eq!(progress(b"1;"), report(ProgressState::Set, None));
        assert_eq!(progress(b"5"), None);
        assert_eq!(progress(b""), None);
        assert_eq!(progress(b"x"), None);
    }
}
