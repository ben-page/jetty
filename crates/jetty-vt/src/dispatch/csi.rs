//! The CSI table, matched on marker, intermediates and final byte.

use std::num::NonZeroU16;

use super::modes;
use super::sgr::sgr_changes;
use crate::ops::keyboard::KittySetMode;
use crate::ops::{
    self, Ctx, cursor, edit, erase, keyboard, reply, reset, scroll, scrollback, sgr, tabs,
    title::{self, TitleParts},
};
use crate::parser::Sequence;
use crate::state::{CursorShape, CursorStyle, KittyFlags, ModifyOtherKeys};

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
        (None, [], b'@') => edit::insert_chars(ctx, count(seq, 0)),
        (None, [], b'A') => cursor::up(ctx, count(seq, 0)),
        (None, [], b'B') => cursor::down(ctx, count(seq, 0)),
        (None, [], b'e') => cursor::row_relative(ctx, count(seq, 0)),
        (None, [], b'C' | b'a') => cursor::forward(ctx, count(seq, 0)),
        (None, [], b'D') => cursor::backward(ctx, count(seq, 0)),
        (None, [], b'E') => cursor::next_line(ctx, count(seq, 0)),
        (None, [], b'F') => cursor::previous_line(ctx, count(seq, 0)),
        (None, [], b'G' | b'`') => cursor::column(ctx, coordinate(seq, 0)),
        (None, [], b'd') => cursor::row(ctx, coordinate(seq, 0)),
        (None, [], b'H' | b'f') => {
            cursor::position(ctx, coordinate(seq, 0), coordinate(seq, 1));
        }
        (None, [], b'I') => tabs::forward_tab(ctx, count(seq, 0)),
        (None, [], b'Z') => tabs::backward_tab(ctx, count(seq, 0)),
        (None, [], b'J') => erase_display(ctx, seq),
        (None, [], b'K') => erase_line(ctx, seq),
        (None, [], b'L') => edit::insert_lines(ctx, count(seq, 0)),
        (None, [], b'M') => edit::delete_lines(ctx, count(seq, 0)),
        (None, [], b'P') => edit::delete_chars(ctx, count(seq, 0)),
        (None, [], b'S') => scroll::up(ctx, count(seq, 0)),
        // Five parameters make XTHIMOUSE, which is consumed.
        (None, [], b'T') if seq.params.len() <= 1 => scroll::down(ctx, count(seq, 0)),
        (None, [], b'X') => erase::erase_chars(ctx, count(seq, 0)),
        (None, [], b'b') => edit::repeat(ctx, count(seq, 0)),
        (None, [], b'g') => clear_tab_stops(ctx, seq),
        (None, [], b'h') => modes::set_ansi(ctx, seq, true),
        (None, [], b'l') => modes::set_ansi(ctx, seq, false),
        (Some(b'?'), [], b'h') => modes::set_dec(ctx, seq, true),
        (Some(b'?'), [], b'l') => modes::set_dec(ctx, seq, false),
        (None, [], b'm') => sgr::sgr(ctx, sgr_changes(seq.params.iter())),
        (Some(b'>'), [], b'm') => modify_other_keys(ctx, seq),
        // DA1 and DA2 answer only `Ps` 0 or none; any other `Ps` is consumed.
        (None, [], b'c') if seq.params.value(0) == 0 => reply::primary_attributes(ctx),
        (Some(b'>'), [], b'c') if seq.params.value(0) == 0 => reply::secondary_attributes(ctx),
        (None, [], b'n') => device_status(ctx, seq),
        (None, [b'$'], b'p') => reply::request_ansi_mode(ctx, seq.params.value(0)),
        (Some(b'?'), [b'$'], b'p') => reply::request_dec_mode(ctx, seq.params.value(0)),
        (None, [b'!'], b'p') => reset::soft_reset(ctx),
        (None, [b' '], b'q') => cursor_style(ctx, seq),
        (None, [], b'r') => set_margins(ctx, seq),
        // SCOSC and SCORC, the same slot as DECSC and DECRC. Any parameter makes them do nothing, as in xterm
        // (`CSI Pl;Pr s` is DECSLRM there, which the engine does not support).
        (None, [], b's') if seq.params.is_empty() => cursor::save_cursor(ctx),
        (None, [], b'u') if seq.params.is_empty() => cursor::restore_cursor(ctx),
        (Some(b'?'), [], b'u') => keyboard::kitty_query(ctx),
        (Some(b'='), [], b'u') => kitty_set(ctx, seq),
        (Some(b'>'), [], b'u') => keyboard::kitty_push(ctx, kitty_flags(seq)),
        (Some(b'<'), [], b'u') => keyboard::kitty_pop(ctx, count(seq, 0)),
        (None, [], b't') => window_op(ctx, seq),
        _ => {}
    }
}

/// Parameter `i` read as a count: 0 or missing means 1.
fn count(seq: &Sequence<'_>, i: usize) -> NonZeroU16 {
    NonZeroU16::new(seq.params.value(i)).unwrap_or(NonZeroU16::MIN)
}

/// Parameter `i` read as a 1-based row or column, where 0 or missing means 1, returned 0-based.
fn coordinate(seq: &Sequence<'_>, i: usize) -> u16 {
    count(seq, i).get() - 1
}

/// DECSTBM, `CSI Pt ; Pb r`: the 1-based margins, returned 0-based. A missing or 0 top is the first row; a missing
/// or 0 bottom is `None`, the last row.
fn set_margins(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let top = coordinate(seq, 0);
    let bottom = if seq.params.len() >= 2 {
        seq.params.value(1).checked_sub(1)
    } else {
        None
    };
    scroll::set_margins(ctx, top, bottom);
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

/// EL: `CSI 0 K` erases from the cursor to the end of the line, `CSI 1 K` from its start to the cursor and
/// `CSI 2 K` all of it; every other parameter is consumed.
fn erase_line(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        0 => erase::erase_line_right(ctx),
        1 => erase::erase_line_left(ctx),
        2 => erase::erase_line(ctx),
        _ => {}
    }
}

/// TBC: `CSI 0 g` clears the tab stop at the cursor, `CSI 3 g` every stop; every other parameter is consumed.
fn clear_tab_stops(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    match seq.params.value(0) {
        0 => tabs::clear_tab_stop(ctx),
        3 => tabs::clear_all_tab_stops(ctx),
        _ => {}
    }
}

/// DECSCUSR, `CSI Ps SP q`: 0 selects the host's cursor; 1 and 2 a blinking and a steady block, 3 and 4 the same
/// underline, 5 and 6 the same bar. A value above 6 is consumed.
fn cursor_style(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let (shape, blink) = match seq.params.value(0) {
        0 => (CursorShape::Unset, false),
        1 => (CursorShape::Block, true),
        2 => (CursorShape::Block, false),
        3 => (CursorShape::Underline, true),
        4 => (CursorShape::Underline, false),
        5 => (CursorShape::Bar, true),
        6 => (CursorShape::Bar, false),
        _ => return,
    };
    ops::modes::set_cursor_style(ctx, CursorStyle { shape, blink });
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

/// XTMODKEYS, `CSI > Pp ; Pv m`: no parameter, or resource 4 without a value, turns `modifyOtherKeys` off;
/// resource 4 with value 0, 1 or 2 sets that level. Other resources and values (level 3 included) are consumed.
fn modify_other_keys(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let params = &seq.params;
    let level = if params.is_empty() {
        ModifyOtherKeys::Off
    } else if params.value(0) != 4 {
        return;
    } else if params.len() < 2 {
        ModifyOtherKeys::Off
    } else {
        match params.value(1) {
            0 => ModifyOtherKeys::Off,
            1 => ModifyOtherKeys::Level1,
            2 => ModifyOtherKeys::Level2,
            _ => return,
        }
    };
    keyboard::set_modify_other_keys(ctx, level);
}

/// Parameter 0 as kitty keyboard flags: 0 or missing is none, a value past 255 reads as 255, and unknown bits are
/// dropped.
fn kitty_flags(seq: &Sequence<'_>) -> KittyFlags {
    KittyFlags::from_bits_truncate(u8::try_from(seq.params.value(0)).unwrap_or(u8::MAX))
}

/// `CSI = flags ; mode u`: sets the kitty flags as `mode` says (1, the default for 0 or missing, replaces). An
/// unknown mode is consumed.
fn kitty_set(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if let Some(mode) = kitty_set_mode(seq.params.value_or(1, 1)) {
        keyboard::kitty_set(ctx, kitty_flags(seq), mode);
    }
}

/// The kitty set mode numbered `mode`.
fn kitty_set_mode(mode: u16) -> Option<KittySetMode> {
    match mode {
        1 => Some(KittySetMode::Replace),
        2 => Some(KittySetMode::Union),
        3 => Some(KittySetMode::Remove),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kitty_set_modes_come_from_the_parameter() {
        assert_eq!(kitty_set_mode(1), Some(KittySetMode::Replace));
        assert_eq!(kitty_set_mode(2), Some(KittySetMode::Union));
        assert_eq!(kitty_set_mode(3), Some(KittySetMode::Remove));
        assert_eq!(kitty_set_mode(4), None);
    }
}
