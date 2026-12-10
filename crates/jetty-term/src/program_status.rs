//! OSC 7501 program status: `OSC 7501 ; k=v:k=v ST`, and the capability query `OSC 7501 ; ?`.
//!
//! Keys are `[a-z]+`, values `[A-Za-z0-9_.,+/=-]*`; `title` and `msg` are base64 UTF-8. A
//! report that breaks a limit, fails to decode, or holds a control character is discarded
//! whole; unknown keys (`kind` and `progress` among them) are ignored and malformed pairs skipped.

use jetty_core::{ReportState, StatusReport};

use crate::decode::base64_decode;

/// The reply to the capability query: the minimal valid answer, meaning the default states and
/// kinds.
pub(crate) const CAPABILITY_REPLY: &[u8] = b"\x1b]7501;?\x1b\\";

/// The longest whole sequence, `OSC` through the terminator: the protocol's cap.
const MAX_SEQUENCE: usize = 4096;
/// `ESC ] 7501 ;` and `ESC \` around the payload. The engine reports the payload without its
/// terminator, so every report is measured as if it ended in `ESC \`: the payload limit is 4087
/// bytes, and a report ended by BEL is held to a cap one byte lower than the protocol's, a lower
/// limit the protocol lets a terminal choose.
const FRAMING: usize = b"\x1b]7501;".len() + b"\x1b\\".len();
/// The longest decoded title, in bytes.
const MAX_STATUS_TITLE_BYTES: usize = 192;
/// The longest decoded message, in bytes.
const MAX_MSG: usize = 2048;
/// The longest app name.
const MAX_APP: usize = 32;
/// The longest id, levels, and id segment.
const MAX_STATUS_ID_BYTES: usize = 128;
const MAX_ID_LEVELS: usize = 8;
const MAX_ID_SEGMENT: usize = 32;

/// Parses the payload after `7501;` (never the `?` query). `None` when the report is invalid or
/// names no known state.
pub(crate) fn parse_program_status(payload: &[u8]) -> Option<StatusReport> {
    if payload.len() + FRAMING > MAX_SEQUENCE {
        return None;
    }
    let mut state = None;
    let mut id = None;
    let mut app = None;
    let mut title = None;
    let mut msg = None;
    for pair in payload.split(|&b| b == b':') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        let (key, value) = (&pair[..eq], &pair[eq + 1..]);
        if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
            continue;
        }
        if !value.iter().copied().all(is_value_byte) {
            return None;
        }
        match key {
            b"state" => state = parse_state(value),
            b"id" => id = Some(parse_id(value)?),
            b"app" => app = Some(parse_app(value)?),
            b"title" => title = Some(decode_text(value, MAX_STATUS_TITLE_BYTES)?),
            b"msg" => msg = Some(decode_text(value, MAX_MSG)?),
            _ => {}
        }
    }
    let state = state?;
    Some(StatusReport {
        state,
        id,
        app,
        title,
        msg,
    })
}

/// `[A-Za-z0-9_.,+/=-]`.
fn is_value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b)
}

fn parse_state(v: &[u8]) -> Option<ReportState> {
    Some(match v {
        b"idle" => ReportState::Idle,
        b"working" => ReportState::Working,
        b"done" => ReportState::Done,
        b"blocked" => ReportState::Blocked,
        b"error" => ReportState::Error,
        b"clear" => ReportState::Clear,
        _ => return None,
    })
}

/// `seg/seg`, segments `[A-Za-z0-9_.+-]{1,32}`, at most 8 levels and 128 bytes.
fn parse_id(v: &[u8]) -> Option<String> {
    if v.len() > MAX_STATUS_ID_BYTES {
        return None;
    }
    let mut levels = 0;
    for seg in v.split(|&b| b == b'/') {
        levels += 1;
        let ok_byte = |b: &u8| b.is_ascii_alphanumeric() || b"_.+-".contains(b);
        if levels > MAX_ID_LEVELS
            || seg.is_empty()
            || seg.len() > MAX_ID_SEGMENT
            || !seg.iter().all(ok_byte)
        {
            return None;
        }
    }
    String::from_utf8(v.to_vec()).ok()
}

/// At most 32 bytes of the value charset (already checked).
fn parse_app(v: &[u8]) -> Option<String> {
    (v.len() <= MAX_APP)
        .then(|| String::from_utf8(v.to_vec()).ok())
        .flatten()
}

/// Base64 UTF-8 of at most `max` decoded bytes and no control characters.
fn decode_text(v: &[u8], max: usize) -> Option<String> {
    // Reject oversize input before decoding: `max` bytes encode to `4 * ceil(max / 3)`.
    if v.len() > max.div_ceil(3) * 4 {
        return None;
    }
    let bytes = base64_decode(v)?;
    if bytes.len() > max {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}
