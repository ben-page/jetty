//! Input-method composition through the real `ClientApp` (see `test_support`):
//! commits, the keyboard moving, keys during a preedit, and the per-frame
//! glue (`ime_output`, the cursor reset, a resize).

use egui::{Event, ImeEvent, Key, Modifiers};
use jetty_protocol::{ClientMsg, KeyKind, Pos, SplitDir, TermUpdate, TerminalId};

use super::ClientApp;
use super::ime::cursor_rect;
use super::test_support::{CELL_PX, split, term, term_view, with_scratch};
use crate::select_mode::MarkMode;
use crate::selection::Selection;
use crate::term_view::TermView;

fn key(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn text(t: &str) -> Event {
    Event::Text(t.to_owned())
}

fn preedit(t: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: t.to_owned(),
        active_range_chars: None,
    })
}

fn commit(t: &str) -> Event {
    Event::Ime(ImeEvent::Commit(t.to_owned()))
}

/// An 80 × 24 screen with 100 lines of history, scrolled back `offset`
/// lines, the program's cursor at (3, 1).
fn screen(offset: u32) -> TermView {
    let mut v = term_view(80, 24, 100, offset);
    v.program_cursor.col = 3;
    v.program_cursor.row = 1;
    v.grid.cursor = v.program_cursor;
    v
}

/// Terminals 1 and 2 side by side, the keyboard on terminal 1. One frame
/// has run, so the terminal area holds egui's focus as in a drawn window.
fn app() -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), screen(0));
    app.add_term(term(2), screen(0));
    app.focused = Some(term(1));
    app.key_frame(Vec::new());
    app
}

fn row_text(app: &ClientApp, t: TerminalId, r: u16) -> String {
    let s: String = app.terms[&t]
        .grid
        .row(r)
        .iter()
        .map(|c| {
            if c.text.is_empty() {
                " "
            } else {
                c.text.as_str()
            }
        })
        .collect();
    s.trim_end().to_owned()
}

fn cursor_col(app: &ClientApp, t: TerminalId) -> u16 {
    app.terms[&t].grid.cursor.col
}

fn is_key(m: &ClientMsg, to: TerminalId, kind: KeyKind) -> bool {
    matches!(m, ClientMsg::Key { term, event } if *term == to && event.kind == kind)
}

#[test]
fn commit_goes_to_the_key_target_as_text() {
    let mut app = app();
    app.focused = Some(term(2));
    app.selection = Some(Selection::new(term(2), Pos::default()));
    app.key_frame(vec![preedit("ni")]);
    assert_eq!(row_text(&app, term(2), 1), "   ni");
    assert_eq!(
        row_text(&app, term(1), 1),
        "",
        "only the keyboard's terminal"
    );
    app.take_sent();
    app.key_frame(vec![commit("你好")]);
    assert_eq!(
        app.take_sent(),
        [ClientMsg::Text {
            term: term(2),
            text: "你好".to_owned()
        }],
        "the commit is typed text; the server encodes it"
    );
    assert_eq!(row_text(&app, term(2), 1), "", "the preedit is gone");
    assert_eq!(cursor_col(&app, term(2)), 3);
    assert!(app.selection.is_none(), "typed input clears the selection");
}

#[test]
fn commit_goes_to_the_scratch_terminal_when_it_has_the_keyboard() {
    let mut app = app();
    app.show(with_scratch(
        split(SplitDir::Right, term(1), term(2)),
        term(3),
    ));
    app.add_term(term(3), screen(0));
    app.scratch.focus = true;
    app.key_frame(vec![preedit("ni")]);
    assert_eq!(row_text(&app, term(3), 1), "   ni");
    assert_eq!(row_text(&app, term(1), 1), "");
    app.take_sent();
    app.key_frame(vec![commit("你")]);
    assert_eq!(
        app.take_sent(),
        [ClientMsg::Text {
            term: term(3),
            text: "你".to_owned()
        }]
    );
}

#[test]
fn a_preedit_starting_scrolled_back_returns_to_the_live_screen() {
    let mut app = app();
    app.add_term(term(1), screen(5));
    app.take_sent();
    app.key_frame(vec![preedit("n")]);
    assert_eq!(
        app.take_sent(),
        [ClientMsg::ScrollToBottom { term: term(1) }]
    );
    // The next preedit of the composition asks for nothing more.
    app.key_frame(vec![preedit("ni")]);
    assert_eq!(app.take_sent(), []);
}

#[test]
fn a_click_in_another_pane_ends_the_composition() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    assert_eq!(row_text(&app, term(1), 1), "   ni");
    let (grid2, _) = app.pane_rects(term(2));
    // The harness's pointer pass has no `ime_output` (a window's frame sends
    // the interrupt in the same frame); the interrupt is asked for here.
    app.press_at(grid2.center());
    assert!(app.ime.interrupting());
    let out = app.key_frame(Vec::new()).expect("IME on in terminal 2");
    assert!(!out.should_interrupt_composition, "a frame later: dropped");
    assert_eq!(
        row_text(&app, term(1), 1),
        "",
        "the overlay left terminal 1"
    );
    assert_eq!(cursor_col(&app, term(1)), 3);
    // Keys reach the new terminal.
    app.take_sent();
    app.key_frame(vec![key(Key::A, true), text("a")]);
    let sent = app.take_sent();
    assert!(
        sent.iter().any(|m| is_key(m, term(2), KeyKind::Press)),
        "{sent:?}"
    );
}

#[test]
fn the_keyboard_moving_without_a_click_ends_the_composition() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    // The tab bar, a menu command or the server moves the keyboard.
    app.focus(term(2));
    let out = app.key_frame(Vec::new()).expect("IME on in terminal 2");
    assert!(out.should_interrupt_composition);
    assert_eq!(row_text(&app, term(1), 1), "");
    assert_eq!(row_text(&app, term(2), 1), "", "not carried to terminal 2");
    let (grid2, _) = app.pane_rects(term(2));
    assert_eq!(out.rect, grid2);
}

#[test]
fn a_commit_after_the_keyboard_moved_is_not_typed_elsewhere() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    // The keyboard moves between frames (a server message); the input
    // method's commit for the preedit shown in terminal 1 arrives before
    // the frame's end (D12: not typed into terminal 2).
    app.focus(term(2));
    app.take_sent();
    let out = app.key_frame(vec![commit("你")]).expect("IME on");
    assert_eq!(app.take_sent(), []);
    assert!(out.should_interrupt_composition);
    assert_eq!(row_text(&app, term(1), 1), "");
}

#[test]
fn a_commit_batch_after_the_keyboard_moved_is_not_typed_elsewhere() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    app.focus(term(2));
    app.take_sent();
    // winit on Wayland ends a composition with an empty preedit, then the
    // commit, in one batch.
    let out = app
        .key_frame(vec![preedit(""), commit("你")])
        .expect("IME on");
    assert_eq!(app.take_sent(), [], "typed nowhere");
    assert!(out.should_interrupt_composition);
    assert_eq!(row_text(&app, term(1), 1), "");
    assert_eq!(row_text(&app, term(2), 1), "");
}

#[test]
fn preedits_after_the_keyboard_moved_do_not_start_in_the_new_terminal() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    app.focus(term(2));
    let out = app
        .key_frame(vec![preedit("nih"), preedit("niha")])
        .expect("IME on");
    assert!(out.should_interrupt_composition);
    assert_eq!(row_text(&app, term(1), 1), "");
    assert_eq!(row_text(&app, term(2), 1), "", "no overlay in terminal 2");
    assert_eq!(cursor_col(&app, term(2)), 3);
    // Nothing is left showing to eat keys: a press reaches terminal 2.
    app.take_sent();
    app.key_frame(vec![key(Key::A, true), text("a")]);
    let sent = app.take_sent();
    assert!(
        sent.iter().any(|m| is_key(m, term(2), KeyKind::Press)),
        "{sent:?}"
    );
}

#[test]
fn window_focus_loss_ends_the_composition() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    app.take_sent();
    assert_eq!(app.key_frame_in(false, vec![commit("你")]), None, "IME off");
    assert_eq!(app.take_sent(), [], "nothing typed");
    assert_eq!(row_text(&app, term(1), 1), "", "overlay removed");
    assert_eq!(cursor_col(&app, term(1)), 3);
    // Focused again, keys pass: no preedit is left showing.
    app.key_frame(vec![key(Key::A, true), text("a")]);
    let sent = app.take_sent();
    assert!(
        sent.iter().any(|m| is_key(m, term(1), KeyKind::Press)),
        "{sent:?}"
    );
}

#[test]
fn keys_do_not_leak_during_a_preedit() {
    let mut app = app();
    // A press sent before the composition starts.
    app.key_frame(vec![key(Key::A, true), text("a")]);
    let sent = app.take_sent();
    assert!(
        sent.iter().any(|m| is_key(m, term(1), KeyKind::Press)),
        "{sent:?}"
    );
    app.key_frame(vec![preedit("ni")]);
    app.take_sent();
    // While the preedit shows: presses and text are the input method's; the
    // release of the press sent before still goes out (R5).
    app.key_frame(vec![
        key(Key::A, false),
        key(Key::B, true),
        text("b"),
        key(Key::B, false),
    ]);
    let sent = app.take_sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(is_key(&sent[0], term(1), KeyKind::Release));
    // After the commit, keys pass again.
    app.key_frame(vec![commit("你")]);
    app.take_sent();
    app.key_frame(vec![key(Key::B, true), text("b")]);
    let sent = app.take_sent();
    assert!(
        sent.iter().any(|m| is_key(m, term(1), KeyKind::Press)),
        "{sent:?}"
    );
}

#[test]
fn ime_output_is_the_keyboard_terminals_cursor_cell() {
    let mut app = app();
    let out = app.key_frame(vec![preedit("ni")]).expect("IME on");
    let (grid, _) = app.pane_rects(term(1));
    assert_eq!(out.purpose, egui::IMEPurpose::Terminal);
    assert_eq!(out.rect, grid);
    // The caret: after "ni", two columns right of the program's cursor.
    assert_eq!(out.cursor_rect, cursor_rect(grid, CELL_PX, 1.0, 5, 1));
    assert!(!out.should_interrupt_composition);
}

#[test]
fn the_caret_survives_the_per_frame_cursor_reset() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    // `update_select_cursor` ran after the preedit was drawn: the drawn
    // cursor is still the caret (D10), the program's is unchanged.
    assert_eq!(cursor_col(&app, term(1)), 5);
    assert_eq!(app.terms[&term(1)].program_cursor.col, 3);
    app.key_frame(Vec::new());
    assert_eq!(cursor_col(&app, term(1)), 5, "and in the frames after");
    // Terminal 2 keeps the program's cursor.
    assert_eq!(cursor_col(&app, term(2)), 3);
}

#[test]
fn select_mode_entered_while_composing_shows_its_cursor_at_once() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    app.enter_select_mode(term(1));
    // Away from the program's cursor, so the two cannot be confused.
    let at = app.terms[&term(1)].row_starts[3];
    app.select.as_mut().expect("select mode").cursor = at;
    // The frame ends the preedit (select mode takes the keyboard), which
    // puts the program's cursor back; select mode's cursor must follow it.
    app.key_frame(Vec::new());
    assert!(!app.terms[&term(1)].has_preedit());
    assert_eq!(app.terms[&term(1)].grid.cursor.row, 3);
}

#[test]
fn an_interrupt_that_no_frame_sent_does_not_outlive_the_next_frame() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    // A frame that returned before `ime_output` (no render state) leaves
    // the interrupt of an ended composition behind.
    app.ime_pointer_press();
    assert!(app.ime.interrupting());
    let out = app.key_frame(Vec::new()).expect("IME on");
    assert!(!out.should_interrupt_composition);
    assert!(!app.ime.interrupting());
}

#[test]
fn a_preedit_is_drawn_again_after_a_resize() {
    let mut app = app();
    app.key_frame(vec![preedit("ni")]);
    let mut u = TermUpdate::default();
    u.cols = 100;
    u.rows = 30;
    u.full = true;
    u.cursor.col = 3;
    u.cursor.row = 1;
    app.terms.get_mut(&term(1)).expect("terminal 1").apply(&u);
    assert_eq!(
        row_text(&app, term(1), 1),
        "",
        "a new size drops the overlay"
    );
    app.key_frame(Vec::new());
    assert_eq!(
        row_text(&app, term(1), 1),
        "   ni",
        "drawn again on the new grid"
    );
    assert_eq!(cursor_col(&app, term(1)), 5);
}

#[test]
fn a_preedit_is_drawn_once_its_terminal_has_a_screen() {
    let mut app = app();
    app.terms.remove(&term(1));
    app.key_frame(vec![preedit("ni")]);
    app.add_term(term(1), screen(0));
    app.key_frame(Vec::new());
    assert_eq!(row_text(&app, term(1), 1), "   ni");
}

/// Turns on something that takes the keyboard from the terminal.
type TurnOn = fn(&mut ClientApp);

#[test]
fn ime_is_off_while_a_mode_dialog_or_the_setting_takes_the_keyboard() {
    let cases: [(&str, TurnOn); 6] = [
        ("setting off", |a| a.settings.keyboard.ime = false),
        ("menu mode", |a| a.menu.enter()),
        ("search bar", |a| a.search.open(term(1))),
        ("select mode", |a| {
            a.select = Some(MarkMode::new(term(1), Pos::default()));
        }),
        ("resize mode", |a| a.resize_mode = a.active_tab_id()),
        ("dialog", |a| {
            assert!(a.open_dialog(super::view::restart_server_dialog()));
        }),
    ];
    for (why, turn_on) in cases {
        let mut app = app();
        app.key_frame(vec![preedit("ni")]);
        assert_eq!(row_text(&app, term(1), 1), "   ni", "{why}");
        turn_on(&mut app);
        assert_eq!(app.key_frame(Vec::new()), None, "{why}: IME off");
        assert_eq!(row_text(&app, term(1), 1), "", "{why}: preedit gone");
        // What the platform still sends is neither shown nor typed.
        app.take_sent();
        app.key_frame(vec![preedit("ma"), commit("吗")]);
        assert_eq!(row_text(&app, term(1), 1), "", "{why}");
        assert!(
            !app.take_sent()
                .iter()
                .any(|m| matches!(m, ClientMsg::Text { .. })),
            "{why}"
        );
    }
}
