//! Titles, icon names, the title stack and window operations.

use jetty_vt::{Config, Event, ReplyKind, ReplyKinds, Size};

use crate::support::{feed, reply, screen_row_text, terminal, terminal_with};

fn title(text: &str) -> Event {
    Event::Title(text.to_string())
}

fn icon(text: &str) -> Event {
    Event::IconName(text.to_string())
}

/// A terminal that has set icon name "i1", title "t1", pushed both, and then changed the title.
fn with_pushed_names() -> jetty_vt::Terminal {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b]1;i1\x07\x1b]2;t1\x07\x1b[22;0t\x1b]0;x\x07");
    t
}

#[test]
fn osc_0_1_2_set_icon_name_and_title() {
    let mut t = terminal(10, 1);
    assert_eq!(feed(&mut t, b"\x1b]2;vim\x07"), [title("vim")]);
    assert_eq!(feed(&mut t, b"\x1b]1;ic\x07"), [icon("ic")]);
    assert_eq!(
        feed(&mut t, b"\x1b]0;top\x1b\\"),
        [icon("top"), title("top")]
    );
}

#[test]
fn empty_payload_resets() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b]2;a\x07\x1b]2;\x07\x1b]1;\x07\x1b]0;\x07"),
        [
            title("a"),
            Event::TitleReset,
            Event::IconNameReset,
            Event::IconNameReset,
            Event::TitleReset
        ]
    );
}

#[test]
fn long_title_is_truncated_at_a_char_boundary() {
    let mut t = terminal(10, 1);
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.extend("é".repeat(600).as_bytes());
    bytes.push(0x07);
    assert_eq!(feed(&mut t, &bytes), [title(&"é".repeat(512))]);
}

#[test]
fn invalid_utf8_is_replaced() {
    let mut t = terminal(10, 1);
    assert_eq!(feed(&mut t, b"\x1b]2;a\xffb\x07"), [title("a\u{FFFD}b")]);
}

#[test]
fn title_past_the_osc_cap_is_still_set() {
    let mut t = terminal(10, 1);
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.extend(std::iter::repeat_n(b'a', (1 << 20) + 10));
    bytes.push(0x07);
    assert_eq!(feed(&mut t, &bytes), [title(&"a".repeat(1024))]);
}

#[test]
fn push_and_pop_restore_the_selected_names() {
    let mut t = with_pushed_names();
    assert_eq!(feed(&mut t, b"\x1b[23;2t"), [title("t1")]);

    let mut t = with_pushed_names();
    assert_eq!(feed(&mut t, b"\x1b[23;1t"), [icon("i1")]);

    let mut t = with_pushed_names();
    assert_eq!(feed(&mut t, b"\x1b[23;0t"), [icon("i1"), title("t1")]);

    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b[22t\x1b]2;a\x07\x1b[23t"),
        [title("a"), Event::IconNameReset, Event::TitleReset]
    );
}

#[test]
fn pop_on_an_empty_stack_does_nothing() {
    let mut t = terminal(10, 1);
    assert_eq!(feed(&mut t, b"\x1b[23;0t"), []);
}

#[test]
fn stack_keeps_the_newest_ten() {
    let mut t = terminal(10, 1);
    for n in 1..=11 {
        feed(&mut t, format!("\x1b]2;t{n}\x07\x1b[22;2t").as_bytes());
    }
    let expected: Vec<Event> = (2..=11).rev().map(|n| title(&format!("t{n}"))).collect();
    assert_eq!(expected.len(), 10);
    assert_eq!(feed(&mut t, &b"\x1b[23;2t".repeat(11)), expected);
}

#[test]
fn push_and_pop_with_a_slot_are_ignored() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(
            &mut t,
            b"\x1b]2;a\x07\x1b[22;0;3t\x1b]2;b\x07\x1b[23;0t\x1b[23;0;1t"
        ),
        [title("a"), title("b")]
    );
}

#[test]
fn push_with_an_unknown_ps_is_ignored() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b]2;a\x07\x1b[22;7t\x1b[23;2t"),
        [title("a")]
    );
}

#[test]
fn window_operations_are_consumed() {
    let mut t = terminal(10, 1);
    let events = feed(
        &mut t,
        b"\x1b[1t\x1b[2t\x1b[3;5;5t\x1b[4;100;100t\x1b[8;30;100t\x1b[11t\x1b[13t\x1b[14t\x1b[16t\x1b[19t\x1b[20t\x1b[21t\x1b[24tx",
    );
    assert_eq!(events, []);
    assert_eq!(screen_row_text(&t, 0), "x");
    assert_eq!(t.size(), Size::new(10, 1));
}

#[test]
fn text_area_size_reports_rows_and_columns() {
    let mut t = terminal(10, 3);
    assert_eq!(feed(&mut t, b"\x1b[18t"), [reply("\x1b[8;3;10t")]);
    t.resize(Size::new(7, 2));
    assert_eq!(feed(&mut t, b"\x1b[18t"), [reply("\x1b[8;2;7t")]);
}

#[test]
fn text_area_size_respects_the_policy() {
    let mut config = Config::new(Size::new(10, 3));
    config.replies = ReplyKinds::V1_DEFAULT.without(ReplyKind::TextAreaSize);
    let mut t = terminal_with(config);
    assert_eq!(feed(&mut t, b"\x1b[18t"), []);
}
