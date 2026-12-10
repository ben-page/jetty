//! The CSI table, matched on marker, intermediates and final byte.

use super::modes;
use crate::ops::title::TitleParts;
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
        (None, [], b'n') => device_status(ctx, seq),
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
        (None, [], b't') => window_op(ctx, seq),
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

/// DSR: `CSI 5 n` reports the status, `CSI 6 n` the cursor position; other codes get no reply.
fn device_status(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        5 => reply::status(ctx),
        6 => reply::cursor_position(ctx),
        _ => {}
    }
}

/// The window operations: `CSI 18 t` reports the text area size, `CSI 22 ; Ps t` pushes the titles and
/// `CSI 23 ; Ps t` pops them. An unknown `Ps` or a stack slot makes the push or pop do nothing; every other
/// operation is consumed.
fn window_op(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        18 => reply::text_area_size(ctx),
        22 => {
            if title_stack_operand(seq).is_some() {
                title::push_titles(ctx);
            }
        }
        23 => {
            if let Some(parts) = title_stack_operand(seq) {
                title::pop_titles(ctx, parts);
            }
        }
        _ => {}
    }
}

/// The names a title push or pop acts on (its second parameter); `None` for an unknown selector or a stack slot
/// (xterm's third parameter), which is not supported.
fn title_stack_operand(seq: &Sequence<'_>) -> Option<TitleParts> {
    if seq.params.value(2) > 0 {
        return None;
    }
    match seq.params.value(1) {
        0 => Some(TitleParts::Both),
        1 => Some(TitleParts::IconName),
        2 => Some(TitleParts::Title),
        _ => None,
    }
}
