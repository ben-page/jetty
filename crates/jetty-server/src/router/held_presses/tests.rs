use super::*;

fn w(n: u64) -> WindowId {
    WindowId::from(n)
}

fn t(n: u64) -> TerminalId {
    TerminalId::from(n)
}

fn event(kind: MouseKind, button: u8, col: u16, row: u16) -> MouseEvent {
    let mut e = MouseEvent::default();
    e.kind = kind;
    e.button = button;
    e.col = col;
    e.row = row;
    e
}

fn press(button: u8, col: u16, row: u16) -> MouseEvent {
    event(MouseKind::Press, button, col, row)
}

/// Every held press, lost as if no window reached anything.
fn all(h: &mut HeldPresses) -> Vec<HeldPress> {
    std::iter::from_fn(|| h.take_lost(|_, _| false)).collect()
}

fn held(term: TerminalId, window: WindowId, event: MouseEvent) -> HeldPress {
    HeldPress {
        term,
        window,
        button: event.button,
        col: event.col,
        row: event.row,
        mods: event.mods,
    }
}

#[test]
fn a_press_that_wrote_is_held_and_one_that_did_not_is_not() {
    let mut h = HeldPresses::default();
    let mut p = press(2, 4, 1);
    p.mods = 4;
    h.note(w(1), t(1), press(0, 1, 1), false);
    assert!(h.is_empty(), "a press that wrote nothing is held");

    h.note(w(1), t(1), p, true);

    assert_eq!(all(&mut h), [held(t(1), w(1), p)]);
    assert!(h.is_empty());
}

#[test]
fn a_release_ends_its_buttons_press_whether_or_not_it_wrote() {
    for wrote in [true, false] {
        let mut h = HeldPresses::default();
        h.note(w(1), t(1), press(0, 1, 1), true);
        h.note(w(1), t(1), press(1, 1, 1), true);

        h.note(w(1), t(1), event(MouseKind::Release, 0, 3, 2), wrote);

        assert_eq!(
            all(&mut h),
            [held(t(1), w(1), press(1, 1, 1))],
            "wrote {wrote}"
        );
    }
}

#[test]
fn a_move_from_the_presses_window_is_its_last_cell() {
    let mut h = HeldPresses::default();
    h.note(w(1), t(1), press(0, 1, 1), true);
    h.note(w(1), t(2), press(0, 1, 1), true);

    h.note(w(1), t(1), event(MouseKind::Move, 0, 5, 2), false);
    h.note(w(2), t(2), event(MouseKind::Move, 0, 7, 2), false);

    assert_eq!(
        all(&mut h),
        [
            held(t(1), w(1), press(0, 5, 2)),
            held(t(2), w(1), press(0, 1, 1)),
        ],
        "a move from another window moved a press"
    );
}

#[test]
fn a_new_press_of_a_held_button_replaces_its_press() {
    let mut h = HeldPresses::default();
    h.note(w(1), t(1), press(0, 1, 1), true);

    h.note(w(2), t(1), press(0, 6, 2), true);

    assert_eq!(all(&mut h), [held(t(1), w(2), press(0, 6, 2))]);
}

#[test]
fn only_presses_their_window_cannot_reach_are_lost() {
    let mut h = HeldPresses::default();
    h.note(w(1), t(1), press(0, 1, 1), true);
    h.note(w(2), t(2), press(0, 2, 2), true);
    h.note(w(1), t(2), press(1, 3, 0), true);
    let reaches = |win: WindowId, term: TerminalId| win == w(2) || term == t(1);

    let lost: Vec<HeldPress> = std::iter::from_fn(|| h.take_lost(reaches)).collect();

    assert_eq!(lost, [held(t(2), w(1), press(1, 3, 0))]);
    assert_eq!(all(&mut h).len(), 2, "a press its window reaches was taken");
}

#[test]
fn a_release_is_the_press_at_its_last_cell_with_its_mods() {
    let mut p = press(1, 2, 3);
    p.mods = 5;
    let mut want = event(MouseKind::Release, 1, 2, 3);
    want.mods = 5;
    assert_eq!(held(t(1), w(1), p).release(), want);
}
