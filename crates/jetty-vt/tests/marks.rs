//! Shell marks stored on rows, prompt navigation and command output through `Terminal`.

use jetty_vt::{Direction, MarkKinds, QueryError, Size, Terminal, TextShape};

#[path = "support/query.rs"]
mod support;

use support::{at, feed, p, range, term, text_all};

const CYCLE: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out1\r\nout2\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07";

fn fed(cols: u16, rows: u16, scrollback: usize, input: &[u8]) -> Terminal {
    let mut t = term(cols, rows, scrollback);
    feed(&mut t, input);
    t
}

fn marks(t: &Terminal, row: usize) -> MarkKinds {
    t.grid().rows()[row].marks()
}

/// The prompt nearest (`row`, `col`) in `direction`, as (row, column).
fn pr(
    t: &Terminal,
    from: (i64, u16),
    direction: Direction,
) -> Result<Option<(i64, u16)>, QueryError> {
    t.prompt(p(t, from.0, from.1), direction)
        .map(|o| o.map(|q| at(t, q)))
}

#[test]
fn marks_are_stored_on_the_cursor_row() {
    let t = fed(20, 6, 0, CYCLE);
    assert_eq!(marks(&t, 0), MarkKinds::PROMPT | MarkKinds::INPUT);
    assert_eq!(marks(&t, 1), MarkKinds::OUTPUT);
    assert_eq!(marks(&t, 2), MarkKinds::empty());
    assert_eq!(
        marks(&t, 3),
        MarkKinds::COMMAND_END | MarkKinds::PROMPT | MarkKinds::INPUT
    );
    assert_eq!(t.grid().rows()[3].exit_status(), Some(0));
    for row in 0..3 {
        assert_eq!(t.grid().rows()[row].exit_status(), None);
    }
}

#[test]
fn prompt_start_does_a_fresh_line() {
    let t = fed(10, 3, 0, b"abc\x1b]133;A\x07$ ");
    assert_eq!(marks(&t, 0), MarkKinds::empty());
    assert_eq!(marks(&t, 1), MarkKinds::PROMPT);
    assert_eq!((t.cursor().row, t.cursor().col), (1, 2));

    let t = fed(10, 3, 0, b"\x1b]133;A\x07$ ");
    assert_eq!(marks(&t, 0), MarkKinds::PROMPT);
    assert_eq!((t.cursor().row, t.cursor().col), (0, 2));

    let t = fed(5, 3, 0, b"abcde\x1b]133;A\x07$");
    assert_eq!(marks(&t, 0), MarkKinds::empty());
    assert_eq!(marks(&t, 1), MarkKinds::PROMPT);
}

#[test]
fn prompt_navigation() {
    use Direction::{Backward as Bk, Forward as F};
    let t = fed(20, 6, 0, CYCLE);
    assert_eq!(pr(&t, (3, 0), Bk), Ok(Some((0, 0))));
    assert_eq!(pr(&t, (0, 0), F), Ok(Some((3, 0))));
    assert_eq!(pr(&t, (0, 0), Bk), Ok(None));
    assert_eq!(pr(&t, (3, 5), F), Ok(None));
    assert_eq!(pr(&t, (2, 4), Bk), Ok(Some((0, 0))));
}

#[test]
fn command_output_range() {
    let t = fed(20, 6, 0, CYCLE);
    let output = |row, col| {
        t.command_output(p(&t, row, col))
            .map(|o| o.map(|r| (range(&t, r), r)))
    };
    let (span, r) = output(1, 2).expect("held").expect("a command output");
    assert_eq!(span, ((1, 0), (2, 19)));
    assert_eq!(
        text_all(&t, r.start, r.end, TextShape::Stream).as_deref(),
        Ok("out1\nout2")
    );
    let (span, _) = output(0, 0).expect("held").expect("a command output");
    assert_eq!(span, ((1, 0), (2, 19)));
    assert_eq!(output(3, 0).map(|o| o.map(|(s, _)| s)), Ok(None));
}

#[test]
fn command_output_of_a_running_command() {
    let t = fed(
        20,
        6,
        0,
        b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07step1\r\nstep2",
    );
    let r = t
        .command_output(p(&t, 0, 0))
        .expect("held")
        .expect("a command output");
    assert_eq!(range(&t, r), ((1, 0), (2, 19)));
}

#[test]
fn continuation_prompts_are_not_prompts() {
    use Direction::{Backward as Bk, Forward as F};
    let t = fed(
        20,
        4,
        0,
        b"\x1b]133;A\x07$ for x\r\n\x1b]133;P;k=c\x07> done",
    );
    assert_eq!(pr(&t, (1, 0), Bk), Ok(Some((0, 0))));
    assert_eq!(pr(&t, (0, 0), F), Ok(None));
}

#[test]
fn marks_scroll_into_history() {
    let mut input = b"\x1b]133;A\x07$ a\r\n".to_vec();
    input.extend(b"x\r\n".repeat(4));
    input.push(b'y');
    let t = fed(10, 3, 20, &input);
    assert_eq!(pr(&t, (2, 0), Direction::Backward), Ok(Some((-3, 0))));
}

#[test]
fn marks_are_evicted_with_their_rows() {
    let mut t = fed(10, 2, 1, b"\x1b]133;A\x07$\r\n");
    assert_eq!(pr(&t, (1, 0), Direction::Backward), Ok(Some((0, 0))));
    feed(&mut t, b"x\r\ny\r\nz");
    assert_eq!(pr(&t, (1, 0), Direction::Backward), Ok(None));
}

#[test]
fn marks_move_through_reflow() {
    let mut input = b"\x1b]133;A\x07$ ".to_vec();
    input.extend(b"x".repeat(15));
    input.extend(b"\r\n\x1b]133;A\x07$ ");
    let mut t = fed(10, 10, 100, &input);
    t.resize(Size::new(5, 10));
    let texts: Vec<String> = t.grid().rows()[..5]
        .iter()
        .map(|row| {
            row.cells()
                .iter()
                .map(|c| c.ch())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    assert_eq!(texts, ["$ xxx", "xxxxx", "xxxxx", "xx", "$"]);
    assert_eq!(pr(&t, (9, 0), Direction::Backward), Ok(Some((4, 0))));
    assert_eq!(pr(&t, (4, 0), Direction::Backward), Ok(Some((0, 0))));
}

#[test]
fn marks_on_the_alternate_screen_stay_there() {
    let mut t = fed(10, 3, 0, b"\x1b[?1049h\x1b]133;A\x07$\r\n");
    assert_eq!(marks(&t, 0), MarkKinds::PROMPT);
    let q = p(&t, 1, 0);
    assert_eq!(
        t.prompt(q, Direction::Backward)
            .map(|o| o.map(|r| at(&t, r))),
        Ok(Some((0, 0)))
    );
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(marks(&t, 0), MarkKinds::empty());
    assert_eq!(
        t.prompt(q, Direction::Backward),
        Err(QueryError::OtherScreen)
    );
}

#[test]
fn osc_633_marks() {
    let t = fed(
        20,
        6,
        0,
        b"\x1b]633;A\x07$ \x1b]633;B\x07ls\r\n\x1b]633;C\x07out\r\n\x1b]633;D;1\x07\x1b]633;A\x07$ ",
    );
    assert_eq!(marks(&t, 0), MarkKinds::PROMPT | MarkKinds::INPUT);
    assert_eq!(marks(&t, 1), MarkKinds::OUTPUT);
    assert_eq!(marks(&t, 2), MarkKinds::COMMAND_END | MarkKinds::PROMPT);
    assert_eq!(t.grid().rows()[2].exit_status(), Some(1));
    let r = t
        .command_output(p(&t, 0, 0))
        .expect("held")
        .expect("a command output");
    assert_eq!(range(&t, r), ((1, 0), (1, 19)));
}

#[test]
fn mark_query_errors() {
    let mut t = fed(10, 2, 2, b"\x1b]133;A\x07$\r\nb\r\n");
    let old = p(&t, 0, 0);
    feed(&mut t, b"c\r\nd\r\ne\r\nf\r\ng");
    assert_eq!(t.prompt(old, Direction::Forward), Err(QueryError::Stale));
    assert_eq!(t.command_output(old), Err(QueryError::Stale));

    let q = p(&t, 0, 0);
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(
        t.prompt(q, Direction::Forward),
        Err(QueryError::OtherScreen)
    );
    assert_eq!(t.command_output(q), Err(QueryError::OtherScreen));
}
