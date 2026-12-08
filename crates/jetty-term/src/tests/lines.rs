//! Absolute line numbers and epochs (`LineBase`).

use std::fmt::Write as _;

use super::{all_texts, feed, small_with_lines};
use crate::{LineBase, TermState};

/// Every history line of `t` as `(absolute line, text)`, oldest first.
fn history_texts(t: &TermState) -> Vec<(u64, Option<String>)> {
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    (oldest..base.scrolled)
        .map(|abs| {
            (
                abs,
                t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false),
            )
        })
        .collect()
}

#[test]
fn scrolled_counts_lines_into_history() {
    let mut t = TermState::new(10, 4, 20);
    assert_eq!(t.line_base(), LineBase::default());
    for i in 0..10 {
        feed(&mut t, &format!("line {i}\r\n"));
        let base = t.line_base();
        assert_eq!(base.scrolled, u64::from(t.history()), "after line {i}");
        assert_eq!(base.epoch, 0);
    }
    assert_eq!(t.history(), 7);
}

#[test]
fn scrolled_counts_lines_after_history_is_full() {
    let mut t = TermState::new(10, 4, 20);
    for i in 0..100u64 {
        feed(&mut t, &format!("line {i}\r\n"));
        // Line i's "\r\n" makes i + 2 lines; the first screen holds 4 without scrolling.
        assert_eq!(
            t.line_base().scrolled,
            (i + 2).saturating_sub(4),
            "after line {i}"
        );
    }
    assert_eq!(t.history(), 20);
    let base = t.line_base();
    assert_eq!(base.epoch, 0);
    assert_eq!(base.scrolled, 97);
    let oldest = base.scrolled - 20;
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .as_deref(),
        Some("line 77")
    );
    // Absolute and live-relative addressing agree.
    assert_eq!(t.text_between((-20, 0), (-20, 9), false), "line 77");
}

#[test]
fn user_scroll_does_not_change_scrolled() {
    let mut t = small_with_lines(30);
    let base = t.line_base();
    t.scroll(5);
    assert_eq!(t.display_offset(), 5);
    assert_eq!(t.line_base(), base);
    t.scroll_to_bottom();
    assert_eq!(t.line_base(), base);
}

#[test]
fn epoch_changes_on_alt_screen_and_column_resize() {
    let mut t = small_with_lines(10);
    for seq in ["\x1b[?1049h", "\x1b[?1049l"] {
        for i in 0..10 {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        feed(&mut t, seq);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch + 1, "{seq:?}");
        assert_eq!(after.scrolled, u64::from(t.history()), "{seq:?}");
    }
    let before = t.line_base();
    t.resize(12, 4);
    assert_eq!(t.line_base().epoch, before.epoch + 1, "column resize");
    assert_eq!(t.line_base().scrolled, u64::from(t.history()));
}

/// Feeds ten lines so history is present, then `seq`; returns the base before and every held
/// line (history and screen) as it read before.
fn held_before(t: &mut TermState, seq: &str) -> (LineBase, Vec<(u64, Option<String>)>) {
    for i in 0..10 {
        feed(t, &format!("line {i}\r\n"));
    }
    let before = t.line_base();
    let texts = all_texts(t, 4);
    feed(t, seq);
    (before, texts)
}

#[test]
fn clear_screen_keeps_the_epoch() {
    let mut t = small_with_lines(10);
    let (before, texts) = held_before(&mut t, "\x1b[2J");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    // The screen went into history under the same numbers.
    assert!(after.scrolled > before.scrolled);
    let oldest = after.scrolled - u64::from(t.history());
    for (abs, text) in &texts {
        let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
        let want = if *abs < oldest { None } else { text.clone() };
        assert_eq!(now, want, "line {abs}");
    }
}

#[test]
fn clear_scrollback_and_reset_restart_numbering() {
    let mut t = small_with_lines(10);
    for seq in ["\x1b[3J", "\x1bc"] {
        let (before, texts) = held_before(&mut t, seq);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch + 1, "{seq:?}");
        assert_eq!(after.scrolled, u64::from(t.history()), "{seq:?}");
        assert_eq!(t.history(), 0, "{seq:?}");
        for (abs, _) in &texts {
            assert_eq!(
                t.text_between_abs(before.epoch, (*abs, 0), (*abs, 9), false),
                None,
                "{seq:?} line {abs} under the old epoch"
            );
        }
    }
}

#[test]
fn text_between_abs_rejects_old_epoch_and_rotated_lines() {
    let mut t = small_with_lines(100);
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    assert!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .is_some()
    );
    // A line that rotated out of history.
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest - 1, 0), (oldest, 9), false),
        None
    );
    // Reversed endpoints are normalised before the check.
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 9), (oldest - 1, 0), false),
        None
    );
    // An old epoch: the alternate screen starts a new one.
    feed(&mut t, "\x1b[?1049h");
    assert_ne!(t.line_base().epoch, base.epoch);
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false),
        None
    );
}

#[test]
fn reverse_scroll_at_top_keeps_history_numbers() {
    // A reverse scroll at the top of the screen shifts only screen rows, so history lines keep
    // their numbers and text.
    for (seq, history) in [
        ("\x1b[H\x1bM", 10),      // RI at row 0
        ("\x1b[H\x1bM\x1bM", 10), // two RIs
        ("\x1b[2T", 10),          // SD (CSI T)
        ("\x1b[H\x1b[L", 10),     // IL at row 0
        ("\x1b[H\x1bM", 100),     // RI with history at its cap
    ] {
        let mut t = small_with_lines(history);
        assert!(t.history() > 0);
        let before = t.line_base();
        let texts = history_texts(&t);
        feed(&mut t, seq);
        assert_eq!(t.line_base(), before, "{seq:?} after {history} lines");
        assert_eq!(history_texts(&t), texts, "{seq:?} after {history} lines");
    }
}

#[test]
fn forward_then_reverse_scroll_counts_exactly() {
    // Two lines scroll into history and the reverse scroll touches only the screen.
    let mut t = small_with_lines(10);
    let before = t.line_base();
    let texts = history_texts(&t);
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 2);
    assert_eq!(history_texts(&t)[..texts.len()], texts[..]);
}

#[test]
fn mixed_scroll_at_full_history_counts_exactly() {
    // With history at its cap the same feed drops the two oldest lines; the rest keep their
    // numbers and text.
    let mut t = small_with_lines(100);
    let before = t.line_base();
    let texts = history_texts(&t);
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 2);
    for (abs, text) in &texts {
        let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
        if *abs < before.scrolled - u64::from(t.history()) + 2 {
            assert_eq!(now, None, "line {abs} dropped");
        } else {
            assert_eq!(now, *text, "line {abs}");
        }
    }
}

#[test]
fn scroll_with_a_bottom_margin_keeps_the_rows_below_it() {
    // A scroll inside a region whose bottom margin is above the last row pushes nothing into
    // history, so no line number moves.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "\x1b[1;3ra\r\nb\r\nc\x1b[4;1Hstatus\x1b[3;1H");
    let before = t.line_base();
    let status = before.scrolled + 3;
    let q = |t: &TermState, abs: u64| t.text_between_abs(before.epoch, (abs, 0), (abs, 9), false);
    assert_eq!(q(&t, status).as_deref(), Some("status"));
    feed(&mut t, "\n");
    assert_eq!(t.line_base(), before);
    assert_eq!(t.history(), 0);
    assert_eq!(q(&t, status).as_deref(), Some("status"));
}

#[test]
fn one_feed_far_past_history_restarts_numbering() {
    // The numbering follows one held row; one feed that pushes the whole history out loses it.
    let mut t = TermState::new(10, 4, 20);
    let big = (0..5000).fold(String::new(), |mut s, i| {
        writeln!(s, "l{i}\r").expect("writing to a String cannot fail");
        s
    });
    feed(&mut t, &big);
    let base = t.line_base();
    assert_eq!(base.epoch, 1);
    assert_eq!(base.scrolled, 20);
    let oldest = base.scrolled - 20;
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .as_deref(),
        Some("l4977")
    );
}
