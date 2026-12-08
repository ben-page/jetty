//! The CSI table, matched on marker, intermediates and final byte.

use super::modes;
use crate::ops::{
    self, Ctx, cursor, edit, erase, keyboard, reply, reset, scroll, scrollback, sgr, tabs, title,
};
use crate::parser::Sequence;

/// Whether `seq` is `REP`, the one CSI that does not end what it repeats.
pub(super) fn is_repeat(seq: &Sequence<'_>) -> bool {
    matches!(
        (seq.marker, seq.intermediates, seq.final_byte),
        (None, [], b'b')
    )
}

/// Routes a CSI sequence.
pub(super) fn dispatch(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match (seq.marker, seq.intermediates, seq.final_byte) {
        (None, [], b'@') => edit::insert_chars(ctx, seq),
        (None, [], b'A') => cursor::up(ctx, seq),
        (None, [], b'B') => cursor::down(ctx, seq),
        (None, [], b'e') => cursor::row_relative(ctx, seq),
        (None, [], b'C' | b'a') => cursor::forward(ctx, seq),
        (None, [], b'D') => cursor::backward(ctx, seq),
        (None, [], b'E') => cursor::next_line(ctx, seq),
        (None, [], b'F') => cursor::previous_line(ctx, seq),
        (None, [], b'G' | b'`') => cursor::column(ctx, seq),
        (None, [], b'd') => cursor::row(ctx, seq),
        (None, [], b'H' | b'f') => cursor::position(ctx, seq),
        (None, [], b'I') => tabs::forward_tab(ctx, seq),
        (None, [], b'Z') => tabs::backward_tab(ctx, seq),
        (None, [], b'J') => erase_display(ctx, seq),
        (None, [], b'K') => erase::erase_line(ctx, seq),
        (None, [], b'L') => edit::insert_lines(ctx, seq),
        (None, [], b'M') => edit::delete_lines(ctx, seq),
        (None, [], b'P') => edit::delete_chars(ctx, seq),
        (None, [], b'S') => scroll::up(ctx, seq),
        // Five parameters make XTHIMOUSE, which is consumed.
        (None, [], b'T') if seq.params.len() <= 1 => scroll::down(ctx, seq),
        (None, [], b'X') => erase::erase_chars(ctx, seq),
        (None, [], b'b') => edit::repeat(ctx, seq),
        (None, [], b'g') => tabs::clear_tab_stops(ctx, seq),
        (None, [], b'h') => modes::set_ansi(ctx, seq, true),
        (None, [], b'l') => modes::set_ansi(ctx, seq, false),
        (Some(b'?'), [], b'h') => modes::set_dec(ctx, seq, true),
        (Some(b'?'), [], b'l') => modes::set_dec(ctx, seq, false),
        (None, [], b'm') => sgr::sgr(ctx, seq),
        (Some(b'>'), [], b'm') => keyboard::set_modify_other_keys(ctx, seq),
        (None, [], b'c') => reply::primary_attributes(ctx, seq),
        (Some(b'>'), [], b'c') => reply::secondary_attributes(ctx, seq),
        (None, [], b'n') => reply::device_status(ctx, seq),
        (None, [b'$'], b'p') => reply::request_ansi_mode(ctx, seq),
        (Some(b'?'), [b'$'], b'p') => reply::request_dec_mode(ctx, seq),
        (None, [b'!'], b'p') => reset::soft_reset(ctx),
        (None, [b' '], b'q') => ops::modes::set_cursor_style(ctx, seq),
        (None, [], b'r') => scroll::set_margins(ctx, seq),
        (None, [], b's') => cursor::save_cursor_sco(ctx, seq),
        (None, [], b'u') => cursor::restore_cursor_sco(ctx, seq),
        (Some(b'?'), [], b'u') => keyboard::kitty_query(ctx),
        (Some(b'='), [], b'u') => keyboard::kitty_set(ctx, seq),
        (Some(b'>'), [], b'u') => keyboard::kitty_push(ctx, seq),
        (Some(b'<'), [], b'u') => keyboard::kitty_pop(ctx, seq),
        (None, [], b't') => title::window_op(ctx, seq),
        _ => {}
    }
}

/// `CSI 0 J` to `CSI 3 J`; every other parameter (the selective forms are v3) is consumed.
fn erase_display(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        0 => erase::erase_below(ctx),
        1 => erase::erase_above(ctx),
        2 => scrollback::erase_display(ctx),
        3 => scrollback::erase_scrollback(ctx),
        _ => {}
    }
}
