use super::*;
use crate::ops::sgr::SgrChange::{
    AddAttrs, Background, Blink as SetBlink, Foreground, RemoveAttrs, Reset,
    Underline as SetUnderline, UnderlineColor,
};

fn changes(groups: &[&[u16]]) -> Vec<SgrChange> {
    sgr_changes(groups.iter().copied()).collect()
}

#[test]
fn empty_and_zero_reset() {
    assert_eq!(changes(&[]), [Reset]);
    assert_eq!(changes(&[&[0]]), [Reset]);
    assert_eq!(changes(&[&[], &[]]), [Reset, Reset]);
    assert_eq!(
        changes(&[&[1], &[0], &[3]]),
        [AddAttrs(Attrs::BOLD), Reset, AddAttrs(Attrs::ITALIC)]
    );
}

#[test]
fn attributes_on_and_off() {
    assert_eq!(
        changes(&[&[1], &[2]]),
        [AddAttrs(Attrs::BOLD), AddAttrs(Attrs::FAINT)]
    );
    assert_eq!(
        changes(&[&[1], &[2], &[22]]),
        [
            AddAttrs(Attrs::BOLD),
            AddAttrs(Attrs::FAINT),
            RemoveAttrs(Attrs::BOLD | Attrs::FAINT)
        ]
    );
    for (on, off, attr) in [
        (3, 23, Attrs::ITALIC),
        (7, 27, Attrs::INVERSE),
        (8, 28, Attrs::HIDDEN),
        (9, 29, Attrs::STRIKE),
    ] {
        assert_eq!(changes(&[&[on]]), [AddAttrs(attr)]);
        assert_eq!(
            changes(&[&[on], &[off]]),
            [AddAttrs(attr), RemoveAttrs(attr)]
        );
    }
}

#[test]
fn underline_kinds() {
    assert_eq!(changes(&[&[4]]), [SetUnderline(Underline::Single)]);
    assert_eq!(
        changes(&[&[4], &[24]]),
        [
            SetUnderline(Underline::Single),
            SetUnderline(Underline::None)
        ]
    );
    for (sub, kind) in [
        (0, Underline::None),
        (1, Underline::Single),
        (2, Underline::Double),
        (3, Underline::Curly),
        (4, Underline::Dotted),
        (5, Underline::Dashed),
    ] {
        assert_eq!(changes(&[&[4, sub]]), [SetUnderline(kind)]);
    }
    assert_eq!(changes(&[&[21]]), [SetUnderline(Underline::Double)]);
    assert_eq!(changes(&[&[4, 6]]), []);
}

#[test]
fn blink_kinds() {
    assert_eq!(changes(&[&[5]]), [SetBlink(Blink::Slow)]);
    assert_eq!(changes(&[&[6]]), [SetBlink(Blink::Rapid)]);
    assert_eq!(
        changes(&[&[6], &[25]]),
        [SetBlink(Blink::Rapid), SetBlink(Blink::None)]
    );
}

#[test]
fn palette_colors() {
    assert_eq!(changes(&[&[31]]), [Foreground(Color::Indexed(1))]);
    assert_eq!(changes(&[&[97]]), [Foreground(Color::Indexed(15))]);
    assert_eq!(
        changes(&[&[31], &[39]]),
        [Foreground(Color::Indexed(1)), Foreground(Color::Default)]
    );
    assert_eq!(changes(&[&[42]]), [Background(Color::Indexed(2))]);
    assert_eq!(changes(&[&[107]]), [Background(Color::Indexed(15))]);
    assert_eq!(
        changes(&[&[42], &[49]]),
        [Background(Color::Indexed(2)), Background(Color::Default)]
    );
}

#[test]
fn indexed_colors_both_forms() {
    assert_eq!(
        changes(&[&[38], &[5], &[196]]),
        [Foreground(Color::Indexed(196))]
    );
    assert_eq!(changes(&[&[38, 5, 196]]), [Foreground(Color::Indexed(196))]);
    assert_eq!(changes(&[&[48, 5, 21]]), [Background(Color::Indexed(21))]);
    assert_eq!(changes(&[&[38], &[5], &[300]]), []);
}

#[test]
fn truecolor_forms() {
    let rgb = [Foreground(Color::Rgb(1, 2, 3))];
    assert_eq!(changes(&[&[38], &[2], &[1], &[2], &[3]]), rgb);
    assert_eq!(changes(&[&[38, 2, 0, 1, 2, 3]]), rgb);
    assert_eq!(changes(&[&[38, 2, 9, 1, 2, 3]]), rgb);
    assert_eq!(changes(&[&[38, 2, 1, 2, 3]]), rgb);
    assert_eq!(changes(&[&[38], &[2, 1, 2, 3]]), rgb);
    assert_eq!(changes(&[&[38], &[5, 9]]), [Foreground(Color::Indexed(9))]);
    assert_eq!(changes(&[&[38], &[2], &[1], &[2], &[256]]), []);
}

#[test]
fn parameters_after_a_color_apply() {
    assert_eq!(
        changes(&[&[38], &[2], &[1], &[2], &[3], &[1]]),
        [Foreground(Color::Rgb(1, 2, 3)), AddAttrs(Attrs::BOLD)]
    );
}

#[test]
fn invalid_colors_consume_their_groups() {
    assert_eq!(
        changes(&[&[38], &[5], &[300], &[1]]),
        [AddAttrs(Attrs::BOLD)]
    );
    assert_eq!(
        changes(&[&[48], &[2], &[1], &[2], &[256], &[3]]),
        [AddAttrs(Attrs::ITALIC)]
    );
}

#[test]
fn unsupported_color_spaces() {
    assert_eq!(changes(&[&[38, 1]]), []);
    assert_eq!(changes(&[&[38, 3, 0, 1, 2, 3]]), []);
    assert_eq!(changes(&[&[48, 4, 0, 1, 2, 3, 4]]), []);
    assert_eq!(changes(&[&[38, 0]]), []);
    assert_eq!(
        changes(&[&[38], &[1], &[4]]),
        [SetUnderline(Underline::Single)]
    );
}

#[test]
fn underline_color() {
    assert_eq!(
        changes(&[&[58], &[5], &[196]]),
        [UnderlineColor(Color::Indexed(196))]
    );
    assert_eq!(
        changes(&[&[58, 2, 0, 1, 2, 3]]),
        [UnderlineColor(Color::Rgb(1, 2, 3))]
    );
    assert_eq!(
        changes(&[&[58, 5, 21]]),
        [UnderlineColor(Color::Indexed(21))]
    );
    assert_eq!(
        changes(&[&[58], &[2], &[4], &[5], &[6]]),
        [UnderlineColor(Color::Rgb(4, 5, 6))]
    );
    assert_eq!(
        changes(&[&[58, 5, 21], &[59]]),
        [
            UnderlineColor(Color::Indexed(21)),
            UnderlineColor(Color::Default)
        ]
    );
}

#[test]
fn subparameters_on_other_codes_ignore_that_parameter() {
    assert_eq!(changes(&[&[1, 2], &[3]]), [AddAttrs(Attrs::ITALIC)]);
    assert_eq!(changes(&[&[3, 1], &[4]]), [SetUnderline(Underline::Single)]);
}

#[test]
fn unknown_codes_are_ignored() {
    let groups: [&[u16]; 8] = [&[1], &[10], &[26], &[50], &[53], &[73], &[221], &[4]];
    assert_eq!(
        changes(&groups),
        [AddAttrs(Attrs::BOLD), SetUnderline(Underline::Single)]
    );
}

#[test]
fn truncated_colors_are_ignored() {
    assert_eq!(changes(&[&[38]]), []);
    assert_eq!(changes(&[&[38], &[5]]), []);
    assert_eq!(changes(&[&[38, 2, 1, 2]]), []);
    assert_eq!(changes(&[&[38], &[2], &[1], &[2]]), []);
}
