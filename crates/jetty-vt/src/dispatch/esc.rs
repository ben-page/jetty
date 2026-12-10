//! The ESC table.

use super::modes;
use crate::ops::{Ctx, charset, cursor, edit, reply, reset, scroll, tabs};
use crate::state::{Charset, Keypad};

/// Routes `ESC <intermediates> <byte>`. `ESC \`, `ESC SP F` and the G2 and G3 designations (`ESC *` and `ESC +`: no
/// control invokes them) do nothing on purpose; the unused `Fe` forms and
/// everything unknown are consumed.
pub(super) fn dispatch(ctx: &mut Ctx<'_>, intermediates: &[u8], byte: u8) {
    match (intermediates, byte) {
        ([], b'7') => cursor::save_cursor(ctx),
        ([], b'8') => cursor::restore_cursor(ctx),
        ([b'#'], b'8') => edit::alignment_test(ctx),
        ([], b'D') => scroll::index(ctx),
        ([], b'E') => scroll::newline(ctx),
        ([], b'M') => scroll::reverse_index(ctx),
        ([], b'H') => tabs::set_tab_stop(ctx),
        ([], b'Z') => reply::decid(ctx),
        ([], b'c') => reset::full_reset(ctx),
        ([], b'=') => modes::set_keypad(ctx, Keypad::Application),
        ([], b'>') => modes::set_keypad(ctx, Keypad::Numeric),
        ([designator @ (b'(' | b')')], set) => {
            if let Some(set) = charset_of(set) {
                charset::designate(ctx, usize::from(designator - b'('), set);
            }
        }
        _ => {}
    }
}

/// The character set an `ESC ( <final>` designates, for the finals v1 knows.
fn charset_of(final_byte: u8) -> Option<Charset> {
    match final_byte {
        b'B' => Some(Charset::Ascii),
        b'0' => Some(Charset::DecSpecialGraphics),
        _ => None,
    }
}
