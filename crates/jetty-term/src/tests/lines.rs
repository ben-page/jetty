//! Absolute line numbers and epochs (`LineBase`).

use std::fmt::Write as _;

use super::{feed, small_with_lines};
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

#[test]
fn clear_and_reset_keep_the_epoch() {
    // RULING (D2): rio-vt counts the lines dropped from history, so `scrolled` (lines dropped
    // plus lines held) keeps naming the same lines across clear screen (which pushes the screen
    // into history), clear scrollback and full reset. alacritty kept no count, so these advanced
    // the epoch.
    let mut t = small_with_lines(10);
    for seq in ["\x1b[2J", "\x1b[3J", "\x1bc"] {
        // Every case starts with history present (`3J` is a no-op without it).
        for i in 0..10 {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        let history = history_texts(&t);
        let screen: Vec<_> = (0..4u64)
            .map(|r| before.scrolled + r)
            .map(|abs| {
                (
                    abs,
                    t.text_between_abs(before.epoch, (abs, 0), (abs, 9), false),
                )
            })
            .collect();
        feed(&mut t, seq);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch, "{seq:?}");
        // A history line still held reads its old text; one dropped (cap, 3J, ESC c) is None.
        let oldest = after.scrolled - u64::from(t.history());
        for (abs, text) in &history {
            let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
            let want = if *abs < oldest { None } else { text.clone() };
            assert_eq!(now, want, "{seq:?} line {abs}");
        }
        if seq == "\x1b[2J" {
            // The screen went into history under the same numbers.
            assert!(after.scrolled > before.scrolled, "{seq:?}");
            for (abs, text) in &screen {
                let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
                assert_eq!(now, *text, "{seq:?} line {abs}");
            }
        } else {
            // History dropped, nothing scrolled.
            assert_eq!(t.history(), 0, "{seq:?}");
            assert_eq!(after.scrolled, before.scrolled, "{seq:?}");
            let oldest = history.first().map_or(0, |h| h.0);
            assert_eq!(
                t.text_between_abs(after.epoch, (oldest, 0), (oldest, 9), false),
                None,
                "{seq:?}"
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
    // An old epoch. RULING (D2): clear screen keeps the epoch now; the alternate screen does not.
    feed(&mut t, "\x1b[?1049h");
    assert_ne!(t.line_base().epoch, base.epoch);
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false),
        None
    );
}

#[test]
fn reverse_scroll_at_top_keeps_history_numbers() {
    // RULING (D2): a reverse scroll at the top of the screen shifts only screen rows. rio-vt
    // leaves history alone and counts nothing, so history lines keep their numbers and text.
    // (alacritty rotated the line-tracking sentinel over history too, so the epoch advanced.)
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
    // RULING (D2): two lines scroll into history and the reverse scroll touches only the screen.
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
    // RULING (D2): with history at its cap the same feed drops the two oldest lines; the rest
    // keep their numbers and text (alacritty could not tell this from a plain forward scroll).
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
fn known_limitation_scroll_with_a_bottom_margin_renumbers_rows_below_it() {
    // KNOWN LIMITATION (documented in `lines`): a scroll inside a region
    // with top 0 and a bottom margin counts as a scroll of the whole screen
    // (rio-vt pushes the top line into history, as alacritty did), but rows
    // below the margin stay put, so their absolute lines name other text.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "\x1b[1;3ra\r\nb\r\nc\x1b[4;1Hstatus\x1b[3;1H");
    let before = t.line_base();
    let status = before.scrolled + 3;
    let b = before.scrolled + 1;
    let q = |t: &TermState, abs: u64| t.text_between_abs(before.epoch, (abs, 0), (abs, 9), false);
    assert_eq!(q(&t, status).as_deref(), Some("status"));
    feed(&mut t, "\n");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 1);
    assert_eq!(
        q(&t, b).as_deref(),
        Some("b"),
        "rows inside the region track"
    );
    assert_eq!(
        q(&t, status).as_deref(),
        Some(""),
        "the status row does not"
    );
}

/// Every line of `t` from the oldest held to the bottom of the screen, as `(absolute line, text)`.
fn all_texts(t: &TermState, rows: u16) -> Vec<(u64, Option<String>)> {
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    (oldest..base.scrolled + u64::from(rows))
        .map(|abs| {
            (
                abs,
                t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false),
            )
        })
        .collect()
}

#[test]
fn rows_grow_past_the_scrollback_cap_keeps_numbers() {
    // rio-vt counts blank rows as evicted when a grow needs more rows than history and its cap
    // can give; the tracker discounts them, so every line keeps its number.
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

#[test]
fn one_feed_far_past_history_counts_every_line() {
    let mut t = TermState::new(10, 4, 20);
    let big = (0..5000).fold(String::new(), |mut s, i| {
        writeln!(s, "l{i}\r").expect("writing to a String cannot fail");
        s
    });
    feed(&mut t, &big);
    let base = t.line_base();
    assert_eq!(base.epoch, 0);
    // 5001 lines, 4 on screen.
    assert_eq!(base.scrolled, 4997);
    let oldest = base.scrolled - 20;
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .as_deref(),
        Some("l4977")
    );
}
