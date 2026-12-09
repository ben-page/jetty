//! The OSC table.

use crate::event::{MarkProtocol, ShellMark};
use crate::ops::{Ctx, marks, osc, title};

/// The OSC numbers whose string is kept, cut, when it passed the size cap: the titles.
const TITLE_NUMBERS: std::ops::RangeInclusive<u32> = 0..=2;

/// OSC 8 (hyperlink). A cut OSC 8 still reaches its operation, which ends the current link: dropping it would leave
/// the old link on the text that follows.
const HYPERLINK: u32 = 8;

/// Routes an OSC string. `data` is the whole string, number included.
pub(super) fn dispatch(ctx: &mut Ctx<'_>, data: &[u8], truncated: bool) {
    let Some((number, payload)) = split(data, truncated) else {
        return;
    };
    match number {
        0 => title::set_icon_and_title(ctx, payload),
        1 => title::set_icon_name(ctx, payload),
        2 => title::set_title(ctx, payload),
        7 => osc::cwd(ctx, payload),
        HYPERLINK if truncated => osc::truncated_hyperlink(ctx),
        HYPERLINK => osc::hyperlink(ctx, payload),
        9 => osc::osc9(ctx, payload),
        50 => osc::osc50(ctx, payload),
        99 => osc::kitty_notification(ctx, payload),
        133 => shell_mark(ctx, MarkProtocol::Osc133, payload),
        633 => shell_mark(ctx, MarkProtocol::Osc633, payload),
        777 => osc::osc777(ctx, payload),
        7501 => osc::program_status(ctx, payload),
        _ => {}
    }
}

/// Splits an OSC string into its number and the payload after the first `;` (empty without one). `None` when the
/// number is missing or not all digits, and when the string was cut at the size cap and is neither a title nor OSC 8:
/// a truncated payload of any other OSC would mislead its consumer (jetty-vt.md § Parser, Bounds).
fn split(data: &[u8], truncated: bool) -> Option<(u32, &[u8])> {
    let (digits, payload) = match data.iter().position(|&byte| byte == b';') {
        Some(at) => (&data[..at], &data[at + 1..]),
        None => (data, &data[data.len()..]),
    };
    if digits.is_empty() {
        return None;
    }
    let number = digits.iter().try_fold(0u32, |number, &byte| {
        let digit = char::from(byte).to_digit(10)?;
        number.checked_mul(10)?.checked_add(digit)
    })?;
    (!truncated || TITLE_NUMBERS.contains(&number) || number == HYPERLINK)
        .then_some((number, payload))
}

/// Frames `OSC 133` and `OSC 633` and hands the mark to the recorder and to the event.
fn shell_mark(ctx: &mut Ctx<'_>, protocol: MarkProtocol, payload: &[u8]) {
    if let Some(mark) = frame_mark(protocol, payload) {
        marks::record(ctx, &mark);
        osc::shell_mark(ctx, mark);
    }
}

/// The most `;`-separated fields a shell mark may carry; a mark with more is dropped.
const MAX_MARK_FIELDS: usize = 16;

/// The kind byte and the `;`-separated fields after it. An empty payload, a kind byte followed by anything but `;`,
/// or more than [`MAX_MARK_FIELDS`] fields is no mark. One pass copies the fields and stops at the first one over
/// the cap, so a hostile payload costs no more than a legal one.
fn frame_mark(protocol: MarkProtocol, payload: &[u8]) -> Option<ShellMark> {
    let (&kind, rest) = payload.split_first()?;
    let mut fields = Vec::new();
    if !rest.is_empty() {
        for field in rest.strip_prefix(b";")?.split(|&byte| byte == b';') {
            if fields.len() == MAX_MARK_FIELDS {
                return None;
            }
            fields.push(field.to_vec());
        }
    }
    Some(ShellMark {
        protocol,
        kind,
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_long_osc_reaches_only_titles_and_osc8() {
        for kept in [&b"2;title"[..], b"0;title", b"1;icon", b"8;;http://cut"] {
            assert!(split(kept, true).is_some(), "{kept:?}");
        }
        for dropped in [&b"7;file:///"[..], b"133;A", b"5555;x", b"99;x"] {
            assert!(split(dropped, true).is_none(), "{dropped:?}");
            assert!(split(dropped, false).is_some(), "{dropped:?} untruncated");
        }
    }

    #[test]
    fn numbers_and_payloads_split_at_the_first_semicolon() {
        assert_eq!(split(b"2;a;b", false), Some((2, &b"a;b"[..])));
        assert_eq!(split(b"7", false), Some((7, &b""[..])));
        for unknown in [&b""[..], b";x", b"a;x", b"2a;x", b"99999999999;x"] {
            assert_eq!(split(unknown, false), None, "{unknown:?}");
        }
    }

    #[test]
    fn a_mark_with_too_many_fields_is_no_mark() {
        let payload = |fields: usize| [&b"A;"[..], &vec![b';'; fields - 1]].concat();
        let sixteen = frame_mark(MarkProtocol::Osc133, &payload(16)).expect("16 fields is a mark");
        assert_eq!(sixteen.fields, vec![Vec::<u8>::new(); 16]);
        assert_eq!(frame_mark(MarkProtocol::Osc133, &payload(17)), None);
        assert_eq!(frame_mark(MarkProtocol::Osc633, &payload(1000)), None);
    }

    #[test]
    fn shell_marks_are_framed() {
        let mark = frame_mark(MarkProtocol::Osc133, b"D;0;aid=1").expect("a mark");
        assert_eq!(
            (mark.kind, mark.fields),
            (b'D', vec![b"0".to_vec(), b"aid=1".to_vec()])
        );
        let bare = frame_mark(MarkProtocol::Osc633, b"A").expect("a mark");
        assert_eq!(
            (bare.protocol, bare.kind, bare.fields),
            (MarkProtocol::Osc633, b'A', vec![])
        );
        assert_eq!(frame_mark(MarkProtocol::Osc133, b""), None);
        assert_eq!(frame_mark(MarkProtocol::Osc133, b"Axyz"), None);
        assert_eq!(
            frame_mark(MarkProtocol::Osc133, b"A;xyz").map(|m| m.fields),
            Some(vec![b"xyz".to_vec()])
        );
    }
}
