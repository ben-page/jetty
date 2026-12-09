use super::*;

fn preedit(text: &str, active: Option<std::ops::Range<usize>>) -> ImeEvent {
    ImeEvent::Preedit {
        text: text.into(),
        active_range_chars: active,
    }
}

fn commit(text: &str) -> ImeEvent {
    ImeEvent::Commit(text.into())
}

/// Feeds `events`, returning every output.
fn feed(s: &mut ImeState, events: &[ImeEvent]) -> Vec<ImeOut> {
    events.iter().map(|e| s.on_event(e)).collect()
}

#[test]
fn preedit_then_commit() {
    // fcitx5 on Wayland, space picks "测试" (egui-winit-0.38.0/src/lib.rs:754).
    let mut s = ImeState::default();
    assert_eq!(s.on_event(&preedit("ce", Some(2..2))), ImeOut::Preedit);
    assert_eq!(s.preedit().map(|p| p.text.as_str()), Some("ce"));
    let out = feed(
        &mut s,
        &[
            preedit("", None),
            commit("测试"),
            preedit("", Some(0..0)),
            preedit("", None),
            preedit("", None),
        ],
    );
    assert_eq!(
        out,
        vec![
            ImeOut::Preedit,
            ImeOut::Commit("测试".into()),
            ImeOut::None,
            ImeOut::None,
            ImeOut::None,
        ]
    );
    assert_eq!(s.preedit(), None);
}

#[test]
fn windows_sequence() {
    let mut s = ImeState::default();
    #[allow(deprecated)] // egui-winit still reports it on Windows
    let disabled = ImeEvent::Disabled;
    let out = feed(
        &mut s,
        &[
            preedit("测试", Some(0..2)),
            preedit("", None),
            commit("测试"),
            disabled,
        ],
    );
    assert_eq!(
        out,
        vec![
            ImeOut::Preedit,
            ImeOut::Preedit,
            ImeOut::Commit("测试".into()),
            ImeOut::None,
        ]
    );
    assert_eq!(s.preedit(), None);
}

#[test]
fn empty_preedit_ends_composition() {
    let mut s = ImeState::default();
    assert_eq!(s.on_event(&preedit("n", Some(1..1))), ImeOut::Preedit);
    assert_eq!(s.on_event(&preedit("ni", Some(2..2))), ImeOut::Preedit);
    assert_eq!(
        s.preedit(),
        Some(&Preedit {
            text: "ni".into(),
            active: Some(2..2),
        })
    );
    // The same preedit again changes nothing.
    assert_eq!(s.on_event(&preedit("ni", Some(2..2))), ImeOut::None);
    assert_eq!(s.on_event(&preedit("", Some(0..0))), ImeOut::Preedit);
    assert_eq!(s.preedit(), None);
    assert_eq!(s.on_event(&preedit("", None)), ImeOut::None, "idempotent");
    // `clear` reports whether something was showing.
    assert_eq!(s.on_event(&preedit("x", None)), ImeOut::Preedit);
    assert!(s.clear());
    assert!(!s.clear());
    assert_eq!(s.preedit(), None);
}

#[test]
fn newline_commit_is_ignored() {
    let mut s = ImeState::default();
    assert_eq!(s.on_event(&commit("\n")), ImeOut::None);
    assert_eq!(s.on_event(&commit("\r")), ImeOut::None);
    assert_eq!(s.on_event(&commit("")), ImeOut::None);
    assert_eq!(s.on_event(&preedit("\n", None)), ImeOut::None);
    assert_eq!(s.on_event(&preedit("\r", None)), ImeOut::None);
    assert_eq!(s.preedit(), None);
    // A commit that types nothing still ends a composition that shows.
    assert_eq!(s.on_event(&preedit("a", None)), ImeOut::Preedit);
    assert_eq!(s.on_event(&commit("\n")), ImeOut::Preedit);
    assert_eq!(s.preedit(), None);
    let ds = ImeEvent::DeleteSurrounding {
        before_chars: 1,
        after_chars: 0,
    };
    assert_eq!(s.on_event(&ds), ImeOut::None);
}

#[test]
fn commit_strips_controls() {
    let mut s = ImeState::default();
    assert_eq!(
        s.on_event(&commit("a\u{1b}[31mb\u{85}")),
        ImeOut::Commit("a[31mb".into())
    );
    assert_eq!(s.on_event(&commit("\u{1b}\u{7f}")), ImeOut::None);
}

/// `(col, text, wide, active)` of each cell.
fn cells(out: &[PreeditCell]) -> Vec<(u16, &str, bool, bool)> {
    out.iter()
        .map(|c| (c.col, c.text.as_str(), c.wide, c.active))
        .collect()
}

fn p(text: &str, active: Option<std::ops::Range<usize>>) -> Preedit {
    Preedit {
        text: text.into(),
        active,
    }
}

#[test]
fn layout_wide_chars_take_two_cells() {
    let mut out = Vec::new();
    let caret = layout(&p("测试", None), 3, 80, &mut out);
    assert_eq!(
        cells(&out),
        vec![(3, "测", true, false), (5, "试", true, false)]
    );
    assert_eq!(caret, 7);
    // Narrow chars take one; a combining mark joins the char before it.
    let caret = layout(&p("ae\u{301}x", None), 0, 80, &mut out);
    assert_eq!(
        cells(&out),
        vec![
            (0, "a", false, false),
            (1, "e\u{301}", false, false),
            (2, "x", false, false)
        ]
    );
    assert_eq!(caret, 3);
}

#[test]
fn layout_shifts_left_at_the_edge() {
    let mut out = Vec::new();
    let caret = layout(&p("测试测试", None), 76, 80, &mut out);
    let cols: Vec<u16> = out.iter().map(|c| c.col).collect();
    assert_eq!(cols, vec![72, 74, 76, 78]);
    assert_eq!(caret, 80, "after the last cell; the view clamps it");
    // A cursor past the row (a pending wrap) is the same.
    layout(&p("ab", None), 80, 80, &mut out);
    assert_eq!(
        cells(&out),
        vec![(78, "a", false, false), (79, "b", false, false)]
    );
}

#[test]
fn layout_shows_the_tail_when_too_long() {
    let mut out = Vec::new();
    let caret = layout(&p("abcdefgh", None), 2, 5, &mut out);
    assert_eq!(
        cells(&out),
        vec![
            (0, "d", false, false),
            (1, "e", false, false),
            (2, "f", false, false),
            (3, "g", false, false),
            (4, "h", false, false)
        ]
    );
    assert_eq!(caret, 5);
    // A caret inside the hidden head sits at the first column.
    let caret = layout(&p("abcdefgh", Some(1..1)), 2, 5, &mut out);
    assert_eq!(caret, 0);
    // Nothing fits on an empty row.
    assert_eq!(layout(&p("abc", None), 0, 0, &mut out), 0);
    assert_eq!(out, Vec::new());
}

#[test]
fn layout_never_splits_a_wide_char() {
    let mut out = Vec::new();
    // Odd rows, a narrow char first, every cursor column: wide chars always fit whole.
    for text in ["测试测", "a测试", "测a试b测", "测"] {
        for cols in 1..=7u16 {
            for cursor in 0..=cols {
                let caret = layout(&p(text, None), cursor, cols, &mut out);
                let mut next = 0;
                for c in &out {
                    let end = c.col + if c.wide { 2 } else { 1 };
                    assert!(
                        c.col >= next && end <= cols,
                        "{text:?} {cursor}/{cols}: {out:?}"
                    );
                    next = end;
                }
                assert!(caret <= cols, "{text:?} {cursor}/{cols}: caret {caret}");
                // Only the head is dropped: the cells are a suffix of the text.
                let shown: String = out.iter().map(|c| c.text.as_str()).collect();
                assert!(
                    text.ends_with(&shown),
                    "{text:?} {cursor}/{cols}: {shown:?}"
                );
            }
        }
    }
    // "测" on a one-column row cannot show at all.
    layout(&p("测", None), 0, 1, &mut out);
    assert_eq!(out, Vec::new());
}

#[test]
fn active_range_is_inverse() {
    let mut out = Vec::new();
    let caret = layout(&p("ni测试", Some(2..3)), 0, 80, &mut out);
    assert_eq!(
        cells(&out),
        vec![
            (0, "n", false, false),
            (1, "i", false, false),
            (2, "测", true, true),
            (4, "试", true, false)
        ]
    );
    assert_eq!(caret, 4, "the caret is at the end of the active range");
    // An empty range marks nothing, but places the caret.
    let caret = layout(&p("abc", Some(1..1)), 10, 80, &mut out);
    assert!(out.iter().all(|c| !c.active));
    assert_eq!(caret, 11);
    // The buffers are reused.
    let before: Vec<*const u8> = out.iter().map(|c| c.text.as_ptr()).collect();
    layout(&p("xyz", None), 10, 80, &mut out);
    let after: Vec<*const u8> = out.iter().map(|c| c.text.as_ptr()).collect();
    assert_eq!(before, after);
}
