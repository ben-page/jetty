use std::fmt::Write as _;
use std::time::Instant;

use jetty_vt::{Discard, ScreenKind, Size, Terminal};

use super::{LineBase, LineNumbers};
use crate::policy::engine_config;

fn vt(cols: u16, rows: u16, scrollback: usize) -> Terminal {
    Terminal::new(engine_config(cols, rows, scrollback, false))
}

fn feed(term: &mut Terminal, text: &str) {
    term.feed(text.as_bytes(), Instant::now(), &mut Discard);
}

/// Feeds `text` and refreshes the numbering, as `TermState::feed` will.
fn step(term: &mut Terminal, lines: &mut LineNumbers, text: &str) {
    feed(term, text);
    lines.refresh(term);
}

fn resize(term: &mut Terminal, lines: &mut LineNumbers, cols: u16, rows: u16) {
    let note = lines.before_resize(term);
    term.resize(Size::new(cols, rows));
    lines.after_resize(term, note);
}

/// `count` lines `{prefix}0`, `{prefix}1`, ... each ended by a newline.
fn numbered_text(prefix: &str, count: usize) -> String {
    (0..count).fold(String::new(), |mut out, i| {
        let _ = write!(out, "{prefix}{i}\r\n");
        out
    })
}

fn history_len(term: &Terminal) -> u64 {
    u64::try_from(term.grid().history().len()).unwrap()
}

/// The text of absolute line `abs`, trailing blanks trimmed; `None` outside history and the screen.
fn text_at(term: &Terminal, base: LineBase, abs: u64) -> Option<String> {
    let row = i128::from(abs) - i128::from(base.scrolled);
    let cells = if row < 0 {
        let history = term.grid().history();
        let index = i128::try_from(history.len()).unwrap() + row;
        history.get(usize::try_from(index).ok()?)?.cells()
    } else {
        term.grid().rows().get(usize::try_from(row).ok()?)?.cells()
    };
    let text: String = cells.iter().map(|cell| cell.ch()).collect();
    Some(text.trim_end().to_owned())
}

fn ten_lines() -> (Terminal, LineNumbers) {
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    for i in 0..10 {
        step(&mut term, &mut lines, &format!("line {i}\r\n"));
    }
    (term, lines)
}

#[test]
fn starts_at_epoch_zero_with_nothing_scrolled() {
    let term = vt(10, 4, 20);
    assert_eq!(LineNumbers::new(&term).base(), LineBase::default());
}

#[test]
fn counts_each_line_scrolled_into_history() {
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    for i in 0..100u64 {
        step(&mut term, &mut lines, &format!("line {i}\r\n"));
        // Line i's newline makes i + 2 lines; the first screen holds 4 without scrolling.
        let expected = (i + 2).saturating_sub(4);
        assert_eq!(lines.base().scrolled, expected, "after line {i}");
        assert_eq!(lines.base().epoch, 0);
    }
    let base = lines.base();
    assert_eq!(
        text_at(&term, base, base.scrolled - 20).as_deref(),
        Some("line 77")
    );
}

#[test]
fn reverse_scrolls_with_history_change_nothing() {
    for seq in ["\x1b[H\x1bM", "\x1b[H\x1bM\x1bM", "\x1b[2T", "\x1b[H\x1b[L"] {
        let (mut term, mut lines) = ten_lines();
        let before = lines.base();
        let texts: Vec<_> = (before.scrolled - 7..before.scrolled)
            .map(|abs| text_at(&term, before, abs))
            .collect();
        step(&mut term, &mut lines, seq);
        assert_eq!(lines.base(), before, "{seq:?}");
        let after: Vec<_> = (before.scrolled - 7..before.scrolled)
            .map(|abs| text_at(&term, lines.base(), abs))
            .collect();
        assert_eq!(after, texts, "{seq:?}");
    }
}

#[test]
fn clear_screen_keeps_numbering() {
    let (mut term, mut lines) = ten_lines();
    let before = lines.base();
    step(&mut term, &mut lines, "\x1b[2J");
    // ED 2 pushes the rows through the last one with text: lines 7, 8 and 9, not the blank cursor
    // row (corpus case ed2_leaves_trailing_blank_rows_out).
    assert_eq!(lines.base().epoch, before.epoch);
    assert_eq!(lines.base().scrolled, before.scrolled + 3);
    for (abs, text) in [(7, "line 7"), (8, "line 8"), (9, "line 9")] {
        assert_eq!(text_at(&term, lines.base(), abs).as_deref(), Some(text));
    }
}

#[test]
fn eviction_past_the_anchor_restarts() {
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    let big = numbered_text("l", 5000);
    step(&mut term, &mut lines, &big);
    let base = lines.base();
    assert_eq!((base.epoch, base.scrolled), (1, 20));
    assert_eq!(text_at(&term, base, 0).as_deref(), Some("l4977"));
}

#[test]
fn clearing_scrollback_and_reset_restart() {
    let (mut term, mut lines) = ten_lines();
    step(&mut term, &mut lines, "\x1b[3J");
    assert_eq!((lines.base().epoch, lines.base().scrolled), (1, 0));

    let (mut term, mut lines) = ten_lines();
    step(&mut term, &mut lines, "\x1bc");
    assert_eq!(lines.base().epoch, 1);
    assert_eq!(lines.base().scrolled, history_len(&term));
}

#[test]
fn screen_switches_and_column_changes_restart() {
    let (mut term, mut lines) = ten_lines();
    let primary_history = history_len(&term);
    step(&mut term, &mut lines, "\x1b[?1049h");
    assert_eq!(term.screen_kind(), ScreenKind::Alternate);
    assert_eq!((lines.base().epoch, lines.base().scrolled), (1, 0));
    step(&mut term, &mut lines, "\x1b[?1049l");
    assert_eq!(lines.base().epoch, 2);
    assert_eq!(lines.base().scrolled, primary_history);

    resize(&mut term, &mut lines, 12, 4);
    assert_eq!(lines.base().epoch, 3);
    assert_eq!(lines.base().scrolled, history_len(&term));
}

#[test]
fn scroll_off_without_history_restarts() {
    let mut term = vt(10, 2, 0);
    let mut lines = LineNumbers::new(&term);
    step(&mut term, &mut lines, "a\r\nb");
    assert_eq!(lines.base(), LineBase::default());
    step(&mut term, &mut lines, "\r\nc");
    assert_eq!((lines.base().epoch, lines.base().scrolled), (1, 0));
}

#[test]
fn region_scroll_with_a_bottom_margin_pushes_nothing() {
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    step(
        &mut term,
        &mut lines,
        "\x1b[1;3ra\r\nb\r\nc\x1b[4;1Hstatus\x1b[3;1H",
    );
    let before = lines.base();
    step(&mut term, &mut lines, "\n");
    assert_eq!(lines.base(), before);
    assert_eq!(history_len(&term), 0);
    assert_eq!(
        text_at(&term, before, before.scrolled + 3).as_deref(),
        Some("status")
    );
}

#[test]
fn shrink_that_cuts_text_restarts_and_one_that_cuts_blanks_does_not() {
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    step(&mut term, &mut lines, "a\r\nb\r\nc\r\nd\x1b[H");
    resize(&mut term, &mut lines, 10, 2);
    assert_eq!((lines.base().epoch, lines.base().scrolled), (1, 0));

    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    step(&mut term, &mut lines, "a\r\nb\x1b[H");
    resize(&mut term, &mut lines, 10, 2);
    assert_eq!(lines.base(), LineBase::default());
}

enum Step {
    Feed(String),
    Resize(u16, u16),
}

fn numbered(prefix: &str, count: usize) -> Step {
    Step::Feed(numbered_text(prefix, count))
}

fn feed_step(text: &str) -> Step {
    Step::Feed(text.to_owned())
}

#[test]
fn line_numbers_never_name_other_text() {
    let steps = [
        numbered("a", 12),
        feed_step("\x1b[H\x1bM"),
        feed_step("b1\r\nb2\r\n"),
        feed_step("\x1b[2J"),
        feed_step("\x1b[2;3r\x1b[3;1H\n\n\x1b[r"),
        Step::Resize(10, 2),
        Step::Resize(10, 4),
        numbered("c", 30),
        feed_step("\x1b[3J"),
        feed_step("d1\r\nd2\r\nd3\r\nd4\r\nd5\r\n"),
        feed_step("\x1b[?1049hx\r\ny\r\n"),
        feed_step("\x1b[?1049l"),
        Step::Resize(8, 4),
        feed_step("\x1bc"),
        feed_step("e1\r\ne2\r\ne3\r\ne4\r\ne5\r\n"),
    ];
    let mut term = vt(10, 4, 20);
    let mut lines = LineNumbers::new(&term);
    for (index, step_) in steps.iter().enumerate() {
        let before = lines.base();
        let remembered: Vec<_> = (before.scrolled.saturating_sub(history_len(&term))
            ..before.scrolled)
            .map(|abs| (abs, text_at(&term, before, abs)))
            .collect();
        match step_ {
            Step::Feed(text) => step(&mut term, &mut lines, text),
            Step::Resize(cols, rows) => resize(&mut term, &mut lines, *cols, *rows),
        }
        let after = lines.base();
        if after.epoch != before.epoch {
            continue;
        }
        let oldest = after.scrolled.saturating_sub(history_len(&term));
        for (abs, text) in remembered.into_iter().filter(|(abs, _)| *abs >= oldest) {
            assert_eq!(text_at(&term, after, abs), text, "step {index}, line {abs}");
        }
    }
}
