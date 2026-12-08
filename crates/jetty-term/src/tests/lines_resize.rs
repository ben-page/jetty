//! Absolute line numbers across rows-only resizes.

use super::{all_texts, feed, small_with_lines};
use crate::TermState;

#[test]
fn rows_only_resize_keeps_the_epoch_and_tracks_lines() {
    let mut t = small_with_lines(10);
    assert_eq!(t.cursor().row, 3, "cursor on the last row");
    let base = t.line_base();
    let abs = base.scrolled + 1;
    let text = t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false);
    assert_eq!(text.as_deref(), Some("line 8"));

    t.resize(10, 2);
    let after = t.line_base();
    assert_eq!(after.epoch, base.epoch);
    assert_eq!(after.scrolled, base.scrolled + 2);
    assert_eq!(
        t.text_between_abs(after.epoch, (abs, 0), (abs, 9), false),
        text
    );

    // Growing again pulls the lines back out of history.
    t.resize(10, 4);
    let grown = t.line_base();
    assert_eq!(grown.epoch, base.epoch);
    assert_eq!(grown.scrolled, base.scrolled);
    assert_eq!(
        t.text_between_abs(grown.epoch, (abs, 0), (abs, 9), false),
        text
    );
}

#[test]
fn rows_grow_past_the_scrollback_cap_keeps_numbers() {
    // A grow that needs more rows than history holds adds blank rows; every line keeps its number.
    for (scrollback, lines, grown) in [(2, 10, 10), (20, 100, 30)] {
        let mut t = TermState::new(10, 4, scrollback);
        for i in 0..lines {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        let history = t.history();
        let texts = all_texts(&t, 4);
        t.resize(10, grown);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch, "scrollback {scrollback}");
        for (abs, text) in &texts {
            let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
            assert_eq!(now, *text, "scrollback {scrollback}, line {abs}");
        }
        // Lines pulled out of history: live row r is still absolute line `scrolled + r`.
        assert_eq!(
            after.scrolled + u64::from(history),
            before.scrolled + u64::from(t.history()),
            "scrollback {scrollback}"
        );
    }
}

#[test]
fn text_between_abs_rejects_lines_below_the_screen() {
    // Shrinking drops the blank rows below the cursor; their absolute lines
    // name nothing until the screen grows again.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "a\r\nb");
    let base = t.line_base();
    t.resize(10, 2);
    assert_eq!(t.line_base(), base, "only blank rows were dropped");
    let below = base.scrolled + 3;
    assert_eq!(
        t.text_between_abs(base.epoch, (below, 0), (below, 9), false),
        None
    );
    // The end is still clamped to the screen.
    let top = base.scrolled;
    assert_eq!(
        t.text_between_abs(base.epoch, (top, 0), (below, 9), false)
            .as_deref(),
        Some("a\nb")
    );
}

#[test]
fn shrink_that_drops_text_below_the_cursor_bumps_the_epoch() {
    // The rows below the cursor are discarded, and growing back brings blank
    // rows: "d" would turn into "" under the same absolute line.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "a\r\nb\r\nc\r\nd\x1b[2;1H");
    let base = t.line_base();
    let d = base.scrolled + 3;
    assert_eq!(
        t.text_between_abs(base.epoch, (d, 0), (d, 9), false)
            .as_deref(),
        Some("d")
    );
    t.resize(10, 2);
    assert_eq!(t.line_base().epoch, base.epoch + 1);
    assert_eq!(t.text_between_abs(base.epoch, (d, 0), (d, 9), false), None);
}
