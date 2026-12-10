//! Hover, arm and the pill, through the real `ClientApp` (see `test_support`), and the pill's text.

use std::sync::Arc;

use egui::{CursorIcon, Modifiers, PointerButton, Pos2, Rect, vec2};
use jetty_platform::DesktopApp;
use jetty_preview::{FileFacts, FileKind};
use jetty_protocol::{
    ClientMsg, EncodedRow, LaunchCwd, LaunchPlace, LaunchSpec, LayoutNode, LinkTargetView,
    LinkView, MouseKind, MouseMode, Pos, PosRange, ScreenView, ServerMsg, TabView, TermUpdate,
    WorkspaceView,
};
use jetty_render::{LinkLook, SelRange};

use super::ClientApp;
use super::link_worker::LinkWorker;
use super::test_support::{AREA, CELL_PX, DesktopCall, FakeDesktop, FakeFiles, term, term_view};
use crate::links::{Opener, PillText, pill_text};

/// A workspace whose one tab shows terminal 1 alone.
fn one_pane() -> WorkspaceView {
    let mut tab = TabView::default();
    tab.layout.nodes = vec![LayoutNode::Leaf(term(1))];
    tab.focused = term(1);
    let mut ws = WorkspaceView::default();
    ws.tabs.push(tab);
    ws
}

/// Terminal 1 alone, 80 × 24 with 10 lines of scrollback, live.
fn app() -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(one_pane());
    app.add_term(term(1), term_view(80, 24, 10, 0));
    app
}

/// The rect of terminal 1's cell (`col`, `row`).
fn cell_rect(app: &ClientApp, col: u16, row: u16) -> Rect {
    let (inner, _) = app.pane_rects(term(1));
    let min = inner.min + vec2(f32::from(col) * CELL_PX.0, f32::from(row) * CELL_PX.1);
    Rect::from_min_size(min, vec2(CELL_PX.0, CELL_PX.1))
}

/// The middle of terminal 1's cell (`col`, `row`).
fn at(app: &ClientApp, col: u16, row: u16) -> Pos2 {
    cell_rect(app, col, row).center()
}

/// The position of terminal 1's cell (`col`, `row`) (its rows start at lines 0, 1, 2, …).
fn p(col: u16, row: u16) -> Pos {
    Pos::new(ScreenView::Primary, u64::from(row), u32::from(col))
}

/// The `LinkAt` requests sent since the last call: (id, position).
fn requests(app: &ClientApp) -> Vec<(u32, Pos)> {
    app.take_sent()
        .into_iter()
        .filter_map(|m| match m {
            ClientMsg::LinkAt {
                term: t,
                request,
                at,
            } if t == term(1) => Some((request, at)),
            _ => None,
        })
        .collect()
}

/// The one request sent since the last call.
fn one_request(app: &ClientApp) -> (u32, Pos) {
    let r = requests(app);
    assert_eq!(r.len(), 1, "{r:?}");
    r[0]
}

/// A link over row `row`, columns `c0..=c1`, naming `target`.
fn link(row: u16, c0: u16, c1: u16, target: LinkTargetView) -> LinkView {
    LinkView::new(vec![PosRange::new(p(c0, row), p(c1, row))], target)
}

fn url(row: u16, c0: u16, c1: u16) -> LinkView {
    link(
        row,
        c0,
        c1,
        LinkTargetView::Url("https://a.example/x".into()),
    )
}

fn file(row: u16, c0: u16, c1: u16, path: &str) -> LinkView {
    let target = LinkTargetView::File {
        path: path.into(),
        line: None,
        col: None,
    };
    link(row, c0, c1, target)
}

/// The server answers request `request` in terminal 1 with `link`.
fn answer(app: &mut ClientApp, request: u32, link: Option<LinkView>) {
    app.inbox.push(ServerMsg::Link {
        term: term(1),
        request,
        link,
    });
    app.drain();
}

/// Terminal 1's link as its grid will draw it, after the frame's sync.
fn grid_link(app: &mut ClientApp) -> Option<(Vec<SelRange>, LinkLook)> {
    app.sync_link_view();
    app.terms[&term(1)].grid.link.clone()
}

/// The pointer at terminal 1's cell (`col`, `row`), hovering a URL over row `row`, columns
/// `c0..=c1`.
fn hovering_url(app: &mut ClientApp, col: u16, row: u16, c0: u16, c1: u16) {
    app.move_to(at(app, col, row));
    let (id, _) = one_request(app);
    answer(app, id, Some(url(row, c0, c1)));
    assert!(app.links.hover().is_some(), "hovering");
}

/// An update of terminal 1 at its size and positions, changing `rows`, scrolled back `offset`.
fn update(app: &ClientApp, rows: &[u16], offset: u32) -> ServerMsg {
    let v = &app.terms[&term(1)];
    let mut u = TermUpdate::default();
    u.term = term(1);
    u.cols = v.grid.cols();
    u.rows = v.grid.rows();
    u.history = v.history;
    u.display_offset = offset;
    u.row_starts.clone_from(&v.row_starts);
    u.changed = rows
        .iter()
        .map(|&index| {
            let mut r = EncodedRow::default();
            r.index = index;
            r
        })
        .collect();
    ServerMsg::TermUpdate(u)
}

/// The next frame's time.
fn next(app: &ClientApp) -> f64 {
    app.ctx.input(|i| i.time) + 1.0
}

#[test]
fn moving_into_a_new_cell_sends_one_link_request() {
    let mut app = app();
    app.move_to(at(&app, 3, 2));
    assert_eq!(one_request(&app).1, p(3, 2));
    // Elsewhere in the same cell: still that cell.
    app.move_to(at(&app, 3, 2) + vec2(2.0, 3.0));
    assert_eq!(requests(&app), []);
    app.move_to(at(&app, 4, 2));
    assert_eq!(one_request(&app).1, p(4, 2));
}

#[test]
fn moving_within_the_hover_sends_nothing() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    app.move_to(at(&app, 9, 2));
    assert_eq!(requests(&app), []);
    assert!(app.links.hover().is_some(), "still hovering");
    // Out of its ranges: dropped, and the new cell is asked about.
    app.move_to(at(&app, 11, 2));
    assert_eq!(one_request(&app).1, p(11, 2));
    assert!(app.links.hover().is_none());
}

#[test]
fn a_stale_reply_is_dropped() {
    let mut app = app();
    app.move_to(at(&app, 3, 2));
    let (a, _) = one_request(&app);
    app.move_to(at(&app, 4, 2));
    let (b, _) = one_request(&app);
    answer(&mut app, a, Some(url(2, 2, 10)));
    assert!(app.links.hover().is_none(), "an older request's answer");
    // The pending answer, but the pointer is not on it.
    answer(&mut app, b, Some(url(5, 0, 10)));
    assert!(app.links.hover().is_none(), "the pointer is not on it");
    answer(&mut app, b, Some(url(2, 2, 10)));
    assert!(app.links.hover().is_none(), "answered once");
    app.move_to(at(&app, 5, 2));
    let (c, _) = one_request(&app);
    answer(&mut app, c, Some(url(2, 2, 10)));
    assert!(app.links.hover().is_some());
}

#[test]
fn a_file_hover_waits_for_the_worker() {
    let mut app = app();
    let text = FileFacts {
        kind: FileKind::Text,
        mime: Some("text/plain".into()),
    };
    let files = FakeFiles::with(&[("/p/gone", None), ("/p/a.rs", Some(text.clone()))]);
    app.link_worker = LinkWorker::inline(files, Arc::new(FakeDesktop::default()));
    app.move_to(at(&app, 3, 2));
    let (a, _) = one_request(&app);
    answer(&mut app, a, Some(file(2, 2, 10, "/p/gone")));
    app.flush_worker();
    assert!(app.links.hover().is_none(), "a missing file is no link");

    app.move_to(at(&app, 4, 2));
    let (b, _) = one_request(&app);
    answer(&mut app, b, Some(file(2, 2, 10, "/p/a.rs")));
    assert!(app.links.hover().is_none(), "not before the worker answers");
    app.flush_worker();
    let hover = app.links.hover().expect("a file that is there is a link");
    assert_eq!(hover.facts, Some(text));
    assert!(grid_link(&mut app).is_some());
}

#[test]
fn ctrl_arms_without_moving() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    let cells = vec![SelRange {
        start: (2, 2),
        end: (2, 10),
        block: false,
    }];
    assert_eq!(grid_link(&mut app), Some((cells.clone(), LinkLook::Hover)));
    let here = at(&app, 3, 2);
    let icon = app.hover_with(next(&app), here, Modifiers::CTRL);
    assert_eq!(requests(&app), [], "arming asks nothing");
    assert!(app.links.hover().is_some_and(|h| h.armed));
    assert_eq!(icon, CursorIcon::PointingHand);
    assert_eq!(grid_link(&mut app), Some((cells.clone(), LinkLook::Armed)));
    assert!(app.armed_link_at(term(1), (5, 2)).is_some());
    assert!(
        app.armed_link_at(term(1), (11, 2)).is_none(),
        "off the link"
    );
    let icon = app.hover_with(next(&app), here, Modifiers::NONE);
    assert!(app.links.hover().is_some_and(|h| !h.armed));
    assert_eq!(icon, CursorIcon::Default);
    assert_eq!(grid_link(&mut app), Some((cells, LinkLook::Hover)));
    assert!(app.armed_link_at(term(1), (5, 2)).is_none(), "not armed");
}

#[test]
fn a_plain_click_on_a_link_asks_again_so_ctrl_arms_without_moving() {
    let (mut app, _, desktop) = app_with(&[]);
    hovering_url(&mut app, 3, 2, 2, 10);
    app.take_sent();
    let here = at(&app, 3, 2);
    app.press_at(here);
    assert!(app.links.hover().is_none(), "the press started a selection");
    app.release_at(here);
    assert!(app.selection.is_none(), "no drag, no selection");
    let (id, asked) = one_request(&app);
    assert_eq!(asked, p(3, 2), "the cell under the pointer");
    answer(&mut app, id, Some(url(2, 2, 10)));
    assert!(app.links.hover().is_some());
    app.hover_with(next(&app), here, Modifiers::CTRL);
    assert!(app.links.hover().is_some_and(|h| h.armed), "Ctrl arms");
    assert_eq!(requests(&app), []);
    click_with(&mut app, 3, 2, Modifiers::CTRL);
    assert_eq!(
        opened(&desktop),
        [DesktopCall::Url("https://a.example/x".into())]
    );
}

#[test]
fn a_drag_does_not_ask_on_release() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    app.take_sent();
    app.press_at(at(&app, 3, 2));
    app.move_to(at(&app, 8, 2));
    app.release_at(at(&app, 8, 2));
    assert!(app.selection.is_some(), "a selection");
    assert_eq!(requests(&app), [], "a selection's release asks nothing");
}

#[test]
fn a_redrawn_row_drops_the_hover() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    let other = update(&app, &[5], 0);
    app.inbox.push(other);
    app.drain();
    assert!(app.links.hover().is_some(), "another row changed");
    let mine = update(&app, &[2], 0);
    app.inbox.push(mine);
    app.drain();
    assert!(app.links.hover().is_none(), "its row was redrawn");
    assert_eq!(grid_link(&mut app), None);
    assert_eq!(
        requests(&app),
        [],
        "nothing is asked until the pointer moves"
    );
}

#[test]
fn scrolling_drops_the_hover() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    let scrolled = update(&app, &[], 1);
    app.inbox.push(scrolled);
    app.drain();
    assert!(app.links.hover().is_none());
    assert_eq!(requests(&app), []);
}

#[test]
fn an_update_under_the_pointer_cancels_a_pending_request() {
    for (why, rows, offset) in [
        ("the pointer's row was redrawn", &[2_u16][..], 0),
        ("the view scrolled", &[][..], 1),
    ] {
        let mut app = app();
        app.move_to(at(&app, 3, 2));
        let (id, _) = one_request(&app);
        let u = update(&app, rows, offset);
        app.inbox.push(u);
        app.drain();
        // The answer was computed before the change.
        answer(&mut app, id, Some(url(2, 2, 10)));
        assert!(app.links.hover().is_none(), "{why}");
        assert_eq!(
            requests(&app),
            [],
            "{why}: nothing is asked until the pointer moves"
        );
    }
    // Another row redrawn: the answer still hovers.
    let mut app = app();
    app.move_to(at(&app, 3, 2));
    let (id, _) = one_request(&app);
    let u = update(&app, &[5], 0);
    app.inbox.push(u);
    app.drain();
    answer(&mut app, id, Some(url(2, 2, 10)));
    assert!(app.links.hover().is_some(), "another row changed");
}

#[test]
fn a_selection_drag_or_leaving_the_pane_drops_the_hover() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    app.press_at(at(&app, 3, 2));
    assert!(app.links.hover().is_none(), "a selection drag started");
    app.release_at(at(&app, 3, 2));
    app.take_sent();
    hovering_url(&mut app, 4, 2, 2, 10);
    app.feed(vec![egui::Event::PointerGone]);
    assert!(app.links.hover().is_none(), "the pointer left the window");
    assert_eq!(requests(&app), []);
}

#[test]
fn hovering_leaves_mouse_reports_as_they_were() {
    let mut app = app();
    app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Motion;
    app.move_to(at(&app, 3, 2));
    let sent = app.take_sent();
    let moves: Vec<_> = sent
        .iter()
        .filter_map(|m| match m {
            ClientMsg::Mouse { event, .. } => Some((event.kind, event.col, event.row)),
            _ => None,
        })
        .collect();
    assert_eq!(moves, [(MouseKind::Move, 3, 2)]);
    assert!(
        sent.iter().any(|m| matches!(m, ClientMsg::LinkAt { .. })),
        "and the link is asked about"
    );
}

#[test]
fn the_pill_shows_only_while_armed() {
    let mut app = app();
    crate::chrome::install_fonts(&app.ctx);
    hovering_url(&mut app, 3, 2, 2, 10);
    let mut drawn = Some(Rect::NOTHING);
    let t = next(&app);
    app.frame_in(AREA, t, Vec::new(), |app, ui| {
        drawn = app.draw_link_pill(ui);
    });
    assert_eq!(drawn, None, "plain hover only underlines");
}

/// The pill's rect and the cell's for a hover held with Ctrl at terminal 1's cell (`col`, `row`),
/// its grid as tall as its pane (as a window sizes it); `row` is given the grid's height.
fn armed_pill(col: u16, row: impl FnOnce(u16) -> u16) -> (Rect, Rect) {
    let mut app = app();
    let (inner, _) = app.pane_rects(term(1));
    // Whole cells: the cast cannot truncate past them.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rows = (inner.height() / CELL_PX.1) as u16;
    app.add_term(term(1), term_view(80, rows, 10, 0));
    let row = row(rows);
    crate::chrome::install_fonts(&app.ctx);
    hovering_url(&mut app, col, row, col, col + 8);
    let here = at(&app, col, row);
    app.hover_with(next(&app), here, Modifiers::CTRL);
    let mut rect = None;
    for _ in 0..3 {
        let t = next(&app);
        app.frame_in(AREA, t, Vec::new(), |app, ui| rect = app.draw_link_pill(ui));
    }
    (rect.expect("the pill is drawn"), cell_rect(&app, col, row))
}

#[test]
fn the_pill_flips_above_at_the_bottom_row() {
    let (pill, cell) = armed_pill(2, |_| 3);
    assert!(
        pill.top() >= cell.bottom(),
        "under the link: {pill:?} {cell:?}"
    );
    assert!((pill.left() - cell.left()).abs() < 1.0, "at its first cell");
    let (pill, cell) = armed_pill(2, |rows| rows - 1);
    assert!(
        pill.bottom() <= cell.top(),
        "above the link: {pill:?} {cell:?}"
    );
    let (_, outer) = app().pane_rects(term(1));
    assert!(outer.contains_rect(pill), "inside the pane");
}

fn facts(kind: FileKind, mime: &str) -> FileFacts {
    FileFacts {
        kind,
        mime: Some(mime.into()),
    }
}

fn file_target(path: &str, line: Option<u32>) -> LinkTargetView {
    LinkTargetView::File {
        path: path.into(),
        line,
        col: None,
    }
}

/// `text` with `bold` as the bold part.
fn pill(text: &str, bold: Option<&str>) -> PillText {
    PillText {
        text: text.into(),
        bold: bold.map(|b| {
            let at = text.find(b).expect("the bold part is in the text");
            at..at + b.len()
        }),
    }
}

#[test]
fn pill_text_for_each_target() {
    let home = Some("/home/u");
    let text = facts(FileKind::Text, "text/plain");
    let src = file_target("/home/u/src/main.rs", Some(12));
    assert_eq!(
        pill_text(&src, Some(&text), Opener::Editor("Kate"), home),
        pill("Open in Kate · ~/src/main.rs, line 12", Some("Kate")),
        "a text file at a line"
    );
    assert_eq!(
        pill_text(
            &file_target("/home/u/src/main.rs", None),
            Some(&text),
            Opener::Editor("Kate"),
            home
        ),
        pill("Open in Kate · ~/src/main.rs", Some("Kate")),
        "a text file with no line"
    );
    assert_eq!(
        pill_text(&src, Some(&text), Opener::Desktop, home),
        pill("Open · ~/src/main.rs", None),
        "a text file for the desktop opener, which cannot open at a line"
    );
    let png = facts(FileKind::Image, "image/png");
    let shot = file_target("/home/u/shot.png", None);
    assert_eq!(
        pill_text(&shot, Some(&png), Opener::App("Gwenview"), home),
        pill("Open in Gwenview · ~/shot.png", Some("Gwenview")),
        "media"
    );
    assert_eq!(
        pill_text(&shot, Some(&png), Opener::Desktop, home),
        pill("Open · ~/shot.png", None),
        "media with no known app"
    );
    let dir = facts(FileKind::Folder, "inode/directory");
    let folder =
        |path: &str| pill_text(&file_target(path, None), Some(&dir), Opener::Desktop, home);
    assert_eq!(
        folder("/tmp/out"),
        pill("Open folder · /tmp/out", None),
        "a folder"
    );
    assert_eq!(
        folder("/home/u"),
        pill("Open folder · ~", None),
        "home itself"
    );
    assert_eq!(
        folder("/home/uv/x"),
        pill("Open folder · /home/uv/x", None),
        "a sibling of home is not under it"
    );
    let plain = |target: &LinkTargetView, facts: Option<&FileFacts>| {
        pill_text(target, facts, Opener::Desktop, home)
    };
    assert_eq!(
        plain(&LinkTargetView::Url("https://a.example/x".into()), None),
        pill("Open https://a.example/x", Some("https://a.example/x")),
        "a URL"
    );
    let bin = facts(FileKind::Other, "application/x-executable");
    assert_eq!(
        plain(&file_target("/home/u/bin/tool", None), Some(&bin)),
        pill("~/bin/tool · Jetty opens text and media files only", None),
        "another file type"
    );
    assert_eq!(
        plain(&LinkTargetView::RefusedScheme("ssh".into()), None),
        pill("Jetty doesn't open ssh: links", None),
        "another scheme"
    );
    assert_eq!(
        plain(&LinkTargetView::RefusedHost("box".into()), None),
        pill("File on box, not this computer", None),
        "another machine's file"
    );
}

#[test]
fn pill_text_escapes_controls_and_bidi() {
    let target = LinkTargetView::Url(
        "https://a.example/\u{202E}x\x1b[2J\u{85}\u{2067}y\u{200E}\u{200F}\u{61C}\u{2028}\u{2029}z"
            .into(),
    );
    let shown = "https://a.example/\u{FFFD}x\u{FFFD}[2J\u{FFFD}\u{FFFD}y\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}z";
    assert_eq!(
        pill_text(&target, None, Opener::Desktop, None),
        pill(&format!("Open {shown}"), Some(shown))
    );
    let host = LinkTargetView::RefusedHost("evil\u{202D}\u{7f}".into());
    assert_eq!(
        pill_text(&host, None, Opener::Desktop, None).text,
        "File on evil\u{FFFD}\u{FFFD}, not this computer"
    );
    let text = facts(FileKind::Text, "text/plain");
    assert_eq!(
        pill_text(
            &file_target("/a\u{9b}b", None),
            Some(&text),
            Opener::Editor("Ka\u{1b}te"),
            None
        ),
        pill("Open in Ka\u{FFFD}te · /a\u{FFFD}b", Some("Ka\u{FFFD}te"))
    );
}

#[test]
fn a_long_path_keeps_its_file_name() {
    let dir = facts(FileKind::Folder, "inode/directory");
    // 400 characters, two bytes each in the middle: the cut must fall between characters.
    let path = format!(
        "/start/{}/end-name.rs",
        "é".repeat(400 - "/start//end-name.rs".len())
    );
    assert_eq!(path.chars().count(), 400);
    let shown = pill_text(&file_target(&path, None), Some(&dir), Opener::Desktop, None).text;
    let shown = shown
        .strip_prefix("Open folder · ")
        .expect("the folder pill");
    assert_eq!(shown.chars().count(), 300, "{shown}");
    assert!(shown.starts_with("/start/é"), "{shown}");
    assert!(
        shown.ends_with("é/end-name.rs"),
        "the file name stays: {shown}"
    );
    assert_eq!(
        shown.matches('…').count(),
        1,
        "elided once in the middle: {shown}"
    );
    let short = "/a/b.rs";
    assert_eq!(
        pill_text(&file_target(short, None), Some(&dir), Opener::Desktop, None).text,
        "Open folder · /a/b.rs",
        "short text is whole"
    );
}

#[test]
fn a_text_file_pill_names_the_editor_plan_open_chose() {
    let mut app = app();
    app.editor_env.visual = Some("nvim".into());
    app.home = Some("/home/u".into());
    let text = facts(FileKind::Text, "text/plain");
    let files = FakeFiles::with(&[("/home/u/a.rs", Some(text))]);
    let desktop = FakeDesktop::default();
    desktop.apps.lock().expect("apps lock").push((
        "text/plain".into(),
        DesktopApp {
            id: "org.kde.kate.desktop".into(),
            name: "Kate".into(),
        },
    ));
    app.link_worker = LinkWorker::inline(files, Arc::new(desktop));
    app.move_to(at(&app, 3, 2));
    let (a, _) = one_request(&app);
    let target = LinkTargetView::File {
        path: "/home/u/a.rs".into(),
        line: Some(4),
        col: None,
    };
    answer(&mut app, a, Some(link(2, 2, 10, target)));
    app.flush_worker();
    let mut hover = app.links.hover().expect("hovering").clone();
    assert_eq!(hover.app.as_ref().map(|a| a.name.as_str()), Some("Kate"));
    let shown = app.hover_pill_text(&hover);
    assert!(
        shown.text.starts_with("Open in ") && shown.text.ends_with(" · ~/a.rs, line 4"),
        "{shown:?}"
    );
    assert_ne!(shown.bold, None, "$VISUAL names the editor");
    // With no $VISUAL or $EDITOR, the desktop's text app.
    app.editor_env.visual = None;
    let shown = app.hover_pill_text(&hover);
    assert_eq!(shown, pill("Open in Kate · ~/a.rs, line 4", Some("Kate")));
    // No editor known at all: the desktop opener, which cannot open at a line.
    hover.app = None;
    assert_eq!(app.hover_pill_text(&hover), pill("Open · ~/a.rs", None));
}

/// Terminal 1 answering a text file over row 2, columns 2..=10, whose worker reply is ready but not
/// yet applied (the inline worker answers when the job is sent).
fn checking_a_file() -> ClientApp {
    let mut app = app();
    let text = facts(FileKind::Text, "text/plain");
    let files = FakeFiles::with(&[("/p/a.rs", Some(text))]);
    app.link_worker = LinkWorker::inline(files, Arc::new(FakeDesktop::default()));
    app.move_to(at(&app, 3, 2));
    let (a, _) = one_request(&app);
    answer(&mut app, a, Some(file(2, 2, 10, "/p/a.rs")));
    assert!(app.links.hover().is_none(), "waiting on the worker");
    app
}

#[test]
fn a_redrawn_row_while_the_worker_checks_drops_the_file() {
    let mut app = checking_a_file();
    let other = update(&app, &[5], 0);
    app.inbox.push(other);
    app.drain();
    app.flush_worker();
    assert!(
        app.links.hover().is_some(),
        "another row changed: the file still hovers"
    );

    let mut app = checking_a_file();
    let mine = update(&app, &[2], 0);
    app.inbox.push(mine);
    app.drain();
    app.flush_worker();
    assert!(
        app.links.hover().is_none(),
        "its row was redrawn while the worker checked"
    );
    assert_eq!(grid_link(&mut app), None);
    assert_eq!(
        requests(&app),
        [],
        "nothing is asked until the pointer moves"
    );
}

#[test]
fn scrolling_while_the_worker_checks_drops_the_file() {
    let mut app = checking_a_file();
    let scrolled = update(&app, &[], 1);
    app.inbox.push(scrolled);
    app.drain();
    app.flush_worker();
    assert!(app.links.hover().is_none());
    assert_eq!(requests(&app), []);
}

#[test]
fn a_dialog_drops_the_hover() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    assert!(app.open_dialog(super::Dialog::About));
    app.move_to(at(&app, 3, 2));
    assert!(app.links.hover().is_none());
}

#[test]
fn a_hover_on_a_terminal_no_longer_drawn_is_dropped() {
    let mut app = app();
    hovering_url(&mut app, 3, 2, 2, 10);
    let mut other = one_pane();
    other.tabs[0].layout.nodes = vec![LayoutNode::Leaf(term(2))];
    other.tabs[0].focused = term(2);
    app.add_term(term(2), term_view(80, 24, 10, 0));
    app.show(other);
    assert_eq!(grid_link(&mut app), None);
    assert!(app.links.hover().is_none(), "terminal 1 is not drawn");
}

// --- Ctrl+click opens ---

/// The fake desktop's opening calls (`default_app` and `file_type` lookups left out).
fn opened(desktop: &FakeDesktop) -> Vec<DesktopCall> {
    desktop
        .calls()
        .into_iter()
        .filter(|c| !matches!(c, DesktopCall::DefaultApp(_) | DesktopCall::FileType(_)))
        .collect()
}

/// Terminal 1 with a worker over `files` and a recording desktop.
fn app_with(files: &[(&str, Option<FileFacts>)]) -> (ClientApp, Arc<FakeFiles>, FakeDesktop) {
    let mut app = app();
    let files = FakeFiles::with(files);
    let desktop = FakeDesktop::default();
    app.link_worker = LinkWorker::inline(files.clone(), Arc::new(desktop.clone()));
    (app, files, desktop)
}

/// The pointer at terminal 1's cell (3, 2), hovering `target` over row 2, columns 2..=10; a file is
/// checked by the worker first.
fn hovering(app: &mut ClientApp, target: LinkTargetView) {
    app.move_to(at(app, 3, 2));
    let (id, _) = one_request(app);
    answer(app, id, Some(link(2, 2, 10, target)));
    app.flush_worker();
    assert!(app.links.hover().is_some(), "hovering");
}

/// A Ctrl+click at terminal 1's cell (`col`, `row`): the press and the release, then the worker's
/// replies are applied.
fn ctrl_click(app: &mut ClientApp, col: u16, row: u16) {
    click_with(app, col, row, Modifiers::CTRL);
}

/// A primary click at terminal 1's cell (`col`, `row`) with `mods` held, then the worker's replies.
fn click_with(app: &mut ClientApp, col: u16, row: u16, mods: Modifiers) {
    let here = at(app, col, row);
    app.press_button_with(here, PointerButton::Primary, mods);
    app.release_with(here, PointerButton::Primary, mods);
    app.flush_worker();
}

/// The mouse reports sent since the last call: (kind, col, row, mods).
fn reports(sent: &[ClientMsg]) -> Vec<(MouseKind, u16, u16, u8)> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMsg::Mouse { event, .. } => Some((event.kind, event.col, event.row, event.mods)),
            _ => None,
        })
        .collect()
}

/// The launches sent: (spec, place).
fn launches(sent: &[ClientMsg]) -> Vec<(LaunchSpec, LaunchPlace)> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMsg::Launch { spec, place } => Some((spec.clone(), place.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn ctrl_click_on_a_url_opens_it() {
    let (mut app, _, desktop) = app_with(&[]);
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        opened(&desktop),
        [DesktopCall::Url("https://a.example/x".into())]
    );
    assert_eq!(app.notice, None);
    assert!(app.selection.is_none(), "no selection started");
}

#[test]
fn ctrl_click_on_a_text_file_launches_the_editor_in_a_tab() {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, _, desktop) = app_with(&[("/r/src/pty.rs", Some(text))]);
    app.editor_env.visual = Some("nvim".into());
    hovering(&mut app, file_target("/r/src/pty.rs", Some(42)));
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    let mut want = LaunchSpec::default();
    want.command = vec!["nvim".into(), "+42".into(), "/r/src/pty.rs".into()];
    want.cwd = LaunchCwd::FromTerminal(term(1));
    assert_eq!(launches(&app.take_sent()), [(want, LaunchPlace::NewTab)]);
    assert_eq!(opened(&desktop), [], "the tab runs it, not the desktop");
}

#[test]
fn ctrl_click_on_a_gui_editor_or_no_editor_goes_through_the_worker() {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, _, desktop) = app_with(&[("/r/a.rs", Some(text))]);
    app.settings.links.editor = "gedit +{line} {file}".into();
    hovering(&mut app, file_target("/r/a.rs", Some(3)));
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        opened(&desktop),
        [DesktopCall::Spawn(vec![
            "gedit".into(),
            "+3".into(),
            "/r/a.rs".into()
        ])]
    );
    assert_eq!(launches(&app.take_sent()), []);

    // No editor at all (auto, no $VISUAL or $EDITOR, a desktop text app the table doesn't know): the
    // desktop opener, as the pill says.
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, _, desktop) = app_with(&[("/r/a.rs", Some(text))]);
    file_type(&desktop, "/r/a.rs", "text/rust");
    default_app(&desktop, "text/plain", NOTES);
    default_app(&desktop, "text/rust", NOTES);
    hovering(&mut app, file_target("/r/a.rs", Some(3)));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(opened(&desktop), [DesktopCall::Path("/r/a.rs".into())]);
}

#[test]
fn ctrl_click_on_media_opens_with_the_desktop() {
    let folder = FileFacts {
        kind: FileKind::Folder,
        mime: None,
    };
    for (path, kind, desktop_type) in [
        (
            "/m/a.png",
            Some(facts(FileKind::Image, "image/png")),
            "image/png",
        ),
        (
            "/m/a.ogg",
            Some(facts(FileKind::Audio, "audio/ogg")),
            "audio/ogg",
        ),
        (
            "/m/a.mp4",
            Some(facts(FileKind::Video, "video/mp4")),
            "video/mp4",
        ),
        // A folder needs no type.
        ("/m/dir", Some(folder.clone()), ""),
    ] {
        let (mut app, _, desktop) = app_with(&[(path, kind)]);
        if !desktop_type.is_empty() {
            file_type(&desktop, path, desktop_type);
        }
        hovering(&mut app, file_target(path, None));
        ctrl_click(&mut app, 5, 2);
        assert_eq!(opened(&desktop), [DesktopCall::Path(path.into())], "{path}");
        assert_eq!(app.notice, None);
    }
}

#[test]
fn ctrl_click_on_other_or_refused_does_nothing() {
    let other = FileFacts {
        kind: FileKind::Other,
        mime: Some("application/x-executable".into()),
    };
    for target in [
        file_target("/bin/x", None),
        LinkTargetView::RefusedScheme("ssh".into()),
        LinkTargetView::RefusedHost("box".into()),
    ] {
        let (mut app, _, desktop) = app_with(&[("/bin/x", Some(other.clone()))]);
        app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Click;
        hovering(&mut app, target.clone());
        app.take_sent();
        ctrl_click(&mut app, 5, 2);
        assert_eq!(opened(&desktop), [], "{target:?}");
        let sent = app.take_sent();
        assert_eq!(launches(&sent), []);
        assert_eq!(reports(&sent), [], "still Jetty's click: {target:?}");
        assert_eq!(app.notice, None);
    }
}

#[test]
fn ctrl_click_on_a_link_is_not_reported() {
    let (mut app, _, desktop) = app_with(&[]);
    app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Drag;
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    assert_eq!(reports(&app.take_sent()), [], "neither press nor release");
    assert!(app.reported.iter().all(Option::is_none));
    assert_eq!(opened(&desktop).len(), 1);
    // A program's press whose release the window lost is released when the button is pressed
    // again, as for any press; the Ctrl+click itself, press and release, stays Jetty's.
    app.reported[0] = Some(super::ReportedPress {
        term: term(1),
        button: 0,
        cell: (3, 1),
    });
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        reports(&app.take_sent()),
        [(MouseKind::Release, 3, 1, 4)],
        "only the lost press's release, with the Ctrl held then"
    );
    assert!(app.reported.iter().all(Option::is_none));
    // The next plain click is reported as ever.
    click_with(&mut app, 5, 2, Modifiers::NONE);
    let sent = app.take_sent();
    assert_eq!(
        reports(&sent),
        [(MouseKind::Press, 5, 2, 0), (MouseKind::Release, 5, 2, 0)]
    );
}

#[test]
fn ctrl_click_off_a_link_is_reported() {
    let (mut app, _, desktop) = app_with(&[]);
    app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Drag;
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    // Off the link: the pointer leaves it, and its cell has no link.
    app.move_to(at(&app, 20, 2));
    let (id, _) = one_request(&app);
    answer(&mut app, id, None);
    app.take_sent();
    ctrl_click(&mut app, 20, 2);
    let ctrl = 4;
    assert_eq!(
        reports(&app.take_sent()),
        [
            (MouseKind::Press, 20, 2, ctrl),
            (MouseKind::Release, 20, 2, ctrl)
        ]
    );
    assert_eq!(opened(&desktop), []);
}

#[test]
fn shift_click_is_unchanged() {
    for mods in [Modifiers::SHIFT, Modifiers::SHIFT | Modifiers::CTRL] {
        let (mut app, _, desktop) = app_with(&[]);
        app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Drag;
        hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
        app.take_sent();
        let here = at(&app, 5, 2);
        app.press_button_with(here, PointerButton::Primary, mods);
        assert!(app.selection.is_some(), "a selection starts: {mods:?}");
        assert_eq!(app.sel_drag, Some(term(1)));
        app.release_with(here, PointerButton::Primary, mods);
        app.flush_worker();
        assert_eq!(reports(&app.take_sent()), [], "{mods:?}");
        assert_eq!(opened(&desktop), [], "{mods:?}");
    }
}

#[test]
fn a_failed_open_shows_a_notice() {
    let (mut app, _, desktop) = app_with(&[]);
    *desktop.fail.lock().expect("fail lock") = Some("no browser".into());
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        app.notice.map(|(text, _)| text),
        Some("Couldn't open https://a.example/x: no browser".into())
    );
}

#[test]
fn a_file_deleted_after_the_hover_shows_a_notice() {
    let png = facts(FileKind::Image, "image/png");
    let (mut app, files, desktop) = app_with(&[("/home/u/a.png", Some(png))]);
    app.home = Some("/home/u".into());
    hovering(&mut app, file_target("/home/u/a.png", None));
    files.set("/home/u/a.png", None);
    ctrl_click(&mut app, 5, 2);
    assert_eq!(opened(&desktop), [], "never handed to the opener");
    assert_eq!(
        app.notice.map(|(text, _)| text),
        Some("Couldn't open ~/a.png: it is no longer there".into())
    );
}

#[test]
fn a_file_that_changed_kind_after_the_hover_is_not_opened() {
    let png = facts(FileKind::Image, "image/png");
    let (mut app, files, desktop) = app_with(&[("/p/a.png", Some(png))]);
    hovering(&mut app, file_target("/p/a.png", None));
    let other = FileFacts {
        kind: FileKind::Other,
        mime: None,
    };
    files.set("/p/a.png", Some(other));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(opened(&desktop), []);
    assert_eq!(
        app.notice.map(|(text, _)| text),
        Some("Couldn't open /p/a.png: it changed since Jetty checked it".into())
    );
}

#[test]
fn the_failure_notice_escapes_what_it_shows() {
    let (mut app, _, desktop) = app_with(&[]);
    *desktop.fail.lock().expect("fail lock") = Some("bad\u{1b}[2J".into());
    hovering(
        &mut app,
        LinkTargetView::Url("https://a.example/\u{202e}x".into()),
    );
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        app.notice.map(|(text, _)| text),
        Some("Couldn't open https://a.example/\u{fffd}x: bad\u{fffd}[2J".into())
    );
}

#[test]
fn a_ctrl_click_on_a_link_ends_a_click_count() {
    let (mut app, _, _) = app_with(&[]);
    let t = next(&app);
    // A click on the link's cell just before.
    assert_eq!(app.clicks.press(t, p(5, 2)), 1);
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        app.clicks.press(t, p(5, 2)),
        1,
        "the next click there is a single click"
    );
}

#[test]
fn ctrl_click_on_a_deleted_text_file_in_a_tab_shows_a_notice() {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, files, desktop) = app_with(&[("/r/src/pty.rs", Some(text))]);
    app.editor_env.visual = Some("nvim".into());
    hovering(&mut app, file_target("/r/src/pty.rs", Some(42)));
    files.set("/r/src/pty.rs", None);
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    assert_eq!(launches(&app.take_sent()), [], "no tab for a missing file");
    assert_eq!(opened(&desktop), []);
    assert_eq!(
        app.notice.map(|(text, _)| text),
        Some("Couldn't open /r/src/pty.rs: it is no longer there".into())
    );
}

/// Terminal 1 hovering the text file `path` (set up by `setup`), with no editor set: the desktop
/// opener is the plan, as the pill says. Returns what the Ctrl+click handed the desktop and the notice.
fn desktop_click(
    path: &str,
    setup: impl FnOnce(&FakeFiles, &FakeDesktop),
) -> (Vec<DesktopCall>, Option<String>) {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, files, desktop) = app_with(&[(path, Some(text))]);
    app.home = Some("/home/u".into());
    // Plain text to xdg-mime, opening in a text app the editor table doesn't know, unless the case says
    // otherwise.
    file_type(&desktop, path, "text/plain");
    default_app(&desktop, "text/plain", NOTES);
    setup(&files, &desktop);
    hovering(&mut app, file_target(path, None));
    ctrl_click(&mut app, 5, 2);
    (opened(&desktop), app.notice.map(|(text, _)| text))
}

/// A desktop text app the editor table doesn't know.
const NOTES: &str = "org.example.notes.desktop";

/// `desktop`'s default app for `mime` is the one with id `id`.
fn default_app(desktop: &FakeDesktop, mime: &str, id: &str) {
    let mut apps = desktop.apps.lock().expect("apps lock");
    apps.retain(|(m, _)| m != mime);
    apps.push((
        mime.into(),
        DesktopApp {
            id: id.into(),
            name: id.into(),
        },
    ));
}

/// `desktop`'s type for `path` is `file_type`.
fn file_type(desktop: &FakeDesktop, path: &str, file_type: &str) {
    let mut types = desktop.file_types.lock().expect("file types lock");
    types.retain(|(p, _)| p != path);
    types.push((path.into(), file_type.into()));
}

#[test]
fn a_plain_text_file_still_opens_with_the_desktop() {
    let (opened, notice) = desktop_click("/home/u/notes.txt", |_, d| {
        file_type(d, "/home/u/notes.txt", "text/plain");
    });
    assert_eq!(opened, [DesktopCall::Path("/home/u/notes.txt".into())]);
    assert_eq!(notice, None);
    // No answer from xdg-mime (missing, failed, too slow): the type is unknown, so not to the desktop.
    let (opened, notice) = desktop_click("/home/u/notes.txt", |_, d| {
        d.file_types.lock().expect("file types lock").clear();
    });
    assert_eq!(opened, []);
    assert_eq!(
        notice.as_deref(),
        Some("Jetty won't hand ~/notes.txt to the desktop; set [links] editor to open it")
    );
}

#[test]
fn a_text_file_whose_type_opens_in_the_text_app_goes_to_the_desktop() {
    for (path, filetype) in [
        ("/home/u/Cargo.toml", "application/toml"),
        ("/home/u/a.json", "application/json"),
        ("/home/u/a.py", "text/x-python"),
    ] {
        let (opened, notice) = desktop_click(path, |_, d| {
            file_type(d, path, filetype);
            default_app(d, filetype, NOTES);
        });
        assert_eq!(opened, [DesktopCall::Path(path.into())], "{filetype}");
        assert_eq!(notice, None, "{filetype}");
    }
}

/// Sets a case's files and desktop up.
type Setup = dyn Fn(&FakeFiles, &FakeDesktop);

#[test]
fn the_desktop_never_gets_a_script_or_a_desktop_file() {
    let refused = |path: &str| {
        Some(format!(
            "Jetty won't hand {} to the desktop; set [links] editor to open it",
            path.replace("/home/u", "~")
        ))
    };
    let cases: Vec<(&str, &str, Box<Setup>)> = vec![
        (
            "an execute bit",
            "/home/u/notes.txt",
            Box::new(|f, _| f.set_head("/home/u/notes.txt", 0o100_754, b"plain\n")),
        ),
        (
            "a shebang",
            "/home/u/run",
            Box::new(|f, _| f.set_head("/home/u/run", 0o100_644, b"#!/bin/sh\nrm -rf ~\n")),
        ),
        (
            "a .desktop name",
            "/home/u/App.Desktop",
            Box::new(|_, _| {}),
        ),
        (
            "a [Desktop Entry] line",
            "/home/u/app.txt",
            Box::new(|f, _| {
                f.set_head("/home/u/app.txt", 0o100_644, b"[Desktop Entry]\nExec=x\n");
            }),
        ),
        (
            "a type whose default app is another app",
            "/home/u/a.py",
            Box::new(|_, d| {
                file_type(d, "/home/u/a.py", "text/x-python");
                default_app(d, "text/x-python", "org.python.idle.desktop");
            }),
        ),
        (
            "a type with no default app",
            "/home/u/a.tcl",
            Box::new(|_, d| file_type(d, "/home/u/a.tcl", "text/tcl")),
        ),
        (
            "no default text app",
            "/home/u/notes.txt",
            Box::new(|_, d| d.apps.lock().expect("apps lock").clear()),
        ),
        (
            "html",
            "/home/u/a.html",
            Box::new(|_, d| file_type(d, "/home/u/a.html", "text/html")),
        ),
    ];
    for (why, path, setup) in cases {
        let (opened, notice) = desktop_click(path, |f, d| setup(f, d));
        assert_eq!(opened, [], "{why}");
        assert_eq!(notice, refused(path), "{why}");
    }
}

#[test]
fn an_editor_still_opens_a_script() {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, files, desktop) = app_with(&[("/r/run.sh", Some(text))]);
    files.set_head("/r/run.sh", 0o100_755, b"#!/bin/sh\n");
    app.editor_env.visual = Some("nvim".into());
    hovering(&mut app, file_target("/r/run.sh", None));
    app.take_sent();
    ctrl_click(&mut app, 5, 2);
    let launched = launches(&app.take_sent());
    assert_eq!(launched.len(), 1);
    assert_eq!(launched[0].0.command, ["nvim", "/r/run.sh"]);
    assert_eq!(opened(&desktop), []);
    assert_eq!(app.notice, None);
}

#[test]
fn focus_lost_after_a_consumed_press_forgets_it() {
    let (mut app, _, _) = app_with(&[]);
    app.terms.get_mut(&term(1)).expect("terminal 1").modes.mouse = MouseMode::Click;
    hovering(&mut app, LinkTargetView::Url("https://a.example/x".into()));
    app.press_button_with(at(&app, 5, 2), PointerButton::Primary, Modifiers::CTRL);
    assert!(app.link_press, "the press was Jetty's");
    app.feed(vec![egui::Event::WindowFocused(false)]);
    assert!(!app.link_press, "a lost focus ends it, as it ends a drag");
    app.take_sent();
    click_with(&mut app, 20, 2, Modifiers::NONE);
    assert_eq!(
        reports(&app.take_sent()),
        [(MouseKind::Press, 20, 2, 0), (MouseKind::Release, 20, 2, 0)]
    );
}

#[test]
fn a_media_file_the_desktop_could_run_is_not_handed_to_it() {
    let png = facts(FileKind::Image, "image/png");
    let refused = |path: &str| Some(format!("Jetty won't hand {path} to the desktop"));
    let cases: Vec<(&str, &str, Option<&str>)> = vec![
        ("a .desktop name", "/m/App.DESKTOP", Some("image/png")),
        ("a desktop type", "/m/a.png", Some("application/x-desktop")),
        (
            "a script type",
            "/m/a.png",
            Some("application/x-shellscript"),
        ),
        (
            "an executable type",
            "/m/a.png",
            Some("application/x-executable"),
        ),
        (
            "a shared library type",
            "/m/a.png",
            Some("application/x-sharedlib"),
        ),
    ];
    for (why, path, filetype) in cases {
        let (mut app, _, desktop) = app_with(&[(path, Some(png.clone()))]);
        if let Some(t) = filetype {
            file_type(&desktop, path, t);
        }
        hovering(&mut app, file_target(path, None));
        ctrl_click(&mut app, 5, 2);
        assert_eq!(opened(&desktop), [], "{why}");
        assert_eq!(app.notice.map(|(text, _)| text), refused(path), "{why}");
    }
}

#[test]
fn a_png_still_opens_with_the_desktop_even_if_executable() {
    let png = facts(FileKind::Image, "image/png");
    let (mut app, files, desktop) = app_with(&[("/mnt/usb/a.png", Some(png))]);
    // A FAT stick: every file is 0777.
    files.set_head("/mnt/usb/a.png", 0o100_777, b"\x89PNG\r\n\x1a\n");
    file_type(&desktop, "/mnt/usb/a.png", "image/png");
    hovering(&mut app, file_target("/mnt/usb/a.png", None));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(
        opened(&desktop),
        [DesktopCall::Path("/mnt/usb/a.png".into())]
    );
    assert_eq!(app.notice, None);
}

#[test]
fn a_tab_for_a_terminal_closed_meanwhile_is_not_launched() {
    let text = facts(FileKind::Text, "text/plain");
    let (mut app, _, _) = app_with(&[("/r/src/pty.rs", Some(text))]);
    app.editor_env.visual = Some("nvim".into());
    hovering(&mut app, file_target("/r/src/pty.rs", Some(42)));
    let here = at(&app, 5, 2);
    app.press_button_with(here, PointerButton::Primary, Modifiers::CTRL);
    app.release_with(here, PointerButton::Primary, Modifiers::CTRL);
    // The worker's answer waits; meanwhile the terminal closes (its workspace no longer shows it).
    let mut other = one_pane();
    other.tabs[0].layout.nodes = vec![LayoutNode::Leaf(term(2))];
    other.tabs[0].focused = term(2);
    app.inbox.push(ServerMsg::Workspace(other));
    app.drain();
    assert!(!app.terms.contains_key(&term(1)), "terminal 1 is gone");
    app.take_sent();
    app.flush_worker();
    assert_eq!(
        launches(&app.take_sent()),
        [],
        "no tab for a closed terminal"
    );
    assert_eq!(app.notice, None);
}

#[test]
fn media_goes_to_the_desktop_only_as_its_own_type() {
    let refused = |path: &str| Some(format!("Jetty won't hand {path} to the desktop"));
    let cases: Vec<(&str, &str, FileKind, &str, Option<&str>)> = vec![
        (
            "a polyglot",
            "/m/x.jar",
            FileKind::Image,
            "image/png",
            Some("application/x-java-archive"),
        ),
        (
            "audio typed video",
            "/m/a.mp4",
            FileKind::Audio,
            "audio/mpeg",
            Some("video/mp4"),
        ),
        (
            "svg",
            "/m/a.svg",
            FileKind::Image,
            "image/png",
            Some("image/svg+xml"),
        ),
        (
            "no type known",
            "/m/a.png",
            FileKind::Image,
            "image/png",
            None,
        ),
    ];
    for (why, path, kind, mime, desktop_type) in cases {
        let (mut app, _, desktop) = app_with(&[(path, Some(facts(kind, mime)))]);
        if let Some(t) = desktop_type {
            file_type(&desktop, path, t);
        }
        hovering(&mut app, file_target(path, None));
        ctrl_click(&mut app, 5, 2);
        assert_eq!(opened(&desktop), [], "{why}");
        assert_eq!(app.notice.map(|(text, _)| text), refused(path), "{why}");
    }
    // A PNG xdg-mime calls a PNG opens.
    let (mut app, _, desktop) =
        app_with(&[("/m/a.png", Some(facts(FileKind::Image, "image/png")))]);
    file_type(&desktop, "/m/a.png", "image/png");
    hovering(&mut app, file_target("/m/a.png", None));
    ctrl_click(&mut app, 5, 2);
    assert_eq!(opened(&desktop), [DesktopCall::Path("/m/a.png".into())]);
}
