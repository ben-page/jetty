//! Attach, input, detach/reattach and workspace views over a real socket.

mod common;

use common::{TestServer, active_terms, attach, canonical_tempdir, leaves};
use jetty_protocol::{ClientMsg, LayoutNode, SplitDir, TabId, TerminalId};

#[test]
fn attach_gets_workspace_and_full_update() {
    let server = TestServer::start();
    let mut c = server.connect();
    let ws = c.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(ws.name, "workspace-1");
    assert_eq!(ws.active_tab, 0);
    let t = active_terms(&ws);
    assert_eq!(t.len(), 1);
    let (_, u) = c.wait_update(t[0], |_| true);
    assert!(u.full, "the first update of a newly shown terminal is full");
    assert_eq!((u.cols, u.rows), (80, 24));
    assert_eq!(u.changed.len(), 24);
    c.wait_until("closed sessions", |c| c.closed.is_some());
}

#[test]
fn input_is_echoed() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    // The typed line shows `$((6*7))`; only the shell's output shows 42.
    c.type_str(t, "echo $((6*7))\n");
    c.wait_screen(t, "42");
}

#[test]
fn detach_and_reattach_keeps_terminals_running() {
    let server = TestServer::start();
    let (mut c1, t) = attach(&server);
    let ws1 = c1.workspace.clone().expect("workspace");
    c1.type_str(t, "MARK=$((1000+234)); echo ok$((1+1))\n");
    c1.wait_screen(t, "ok2");
    c1.send(&ClientMsg::Detach);
    c1.wait_eof();

    let mut c2 = server.connect();
    let ws2 = c2.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(ws2.id, ws1.id, "reattached to the detached workspace");
    assert_eq!(active_terms(&ws2), vec![t]);
    c2.type_str(t, "echo M$MARK\n");
    c2.wait_screen(t, "M1234");
}

#[test]
fn second_client_gets_separate_workspace() {
    let server = TestServer::start();
    let (mut c1, t1) = attach(&server);
    let (mut c2, t2) = attach(&server);
    let w1 = c1.workspace.clone().expect("ws1");
    let w2 = c2.workspace.clone().expect("ws2");
    assert_ne!(w1.id, w2.id);
    assert_eq!(w1.name, "workspace-1");
    assert_eq!(w2.name, "workspace-2");
    assert_ne!(t1, t2);
    // Each client sees only its own terminal.
    c1.type_str(t1, "echo one$((0+1))\n");
    c1.wait_screen(t1, "one1");
    c2.type_str(t2, "echo two$((1+1))\n");
    c2.wait_screen(t2, "two2");
    assert_eq!(c1.screen_text(t2), "");
}

#[test]
fn new_tab_split_close_reflected_in_workspace_view() {
    let server = TestServer::start();
    let (mut c, _) = attach(&server);

    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(ws.active_tab, 1, "a new tab becomes active");
    let t2 = leaves(&ws.tabs[1])[0];

    c.send(&ClientMsg::Split {
        term: TerminalId::from(t2),
        dir: SplitDir::Right,
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && leaves(&w.tabs[1]).len() == 2);
    assert!(matches!(
        ws.tabs[1].layout.nodes[0],
        LayoutNode::Split {
            dir: SplitDir::Right,
            ..
        }
    ));
    let new = leaves(&ws.tabs[1])[1];
    assert_eq!(ws.tabs[1].focused.0, new, "the new pane takes focus");

    c.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(new),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && leaves(&w.tabs[1]).len() == 1);
    assert_eq!(leaves(&ws.tabs[1]), vec![t2]);

    let tab: TabId = ws.tabs[1].id;
    c.send(&ClientMsg::CloseTab { tab });
    let ws = c.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(ws.active_tab, 0);
}

#[test]
fn title_and_cwd_propagate() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let (_dir, path) = canonical_tempdir();
    c.type_str(
        t,
        &format!(
            "printf '\\033]7;file://localhost%s\\007' '{path}'; printf '\\033]2;jt-%s\\007' $((40+2))\n"
        ),
    );
    c.wait_workspace(|w| w.tabs[0].title == "jt-42");

    // The cwd reported by OSC 7 is inherited by a new tab.
    c.send(&ClientMsg::NewTab {
        cwd_from: Some(TerminalId::from(t)),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = leaves(&ws.tabs[1])[0];
    c.type_str(t2, "pwd\n");
    c.wait_screen(t2, &path);
    assert!(c.notices.is_empty(), "unexpected notices: {:?}", c.notices);
}

#[test]
fn switching_tab_sends_full_update_for_newly_visible_terminals() {
    let server = TestServer::start();
    let (mut c, t1) = attach(&server);
    c.type_str(t1, "echo first$((1+1))\n");
    c.wait_screen(t1, "first2");
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);

    // t1 is hidden and idle: its emulator has no damage, yet showing it again
    // must resend every row.
    c.send(&ClientMsg::SelectTab { index: 0 });
    let (_, u) = c.wait_update(t1, |_| true);
    assert!(u.full);
    assert_eq!(u.changed.len(), usize::from(u.rows));
    assert!(c.screen_text(t1).contains("first2"));
}

#[test]
fn foreground_busy_reported_on_change() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.wait_until("initial busy state", |c| c.busy.get(&t) == Some(&false));
    c.type_str(t, "sleep 30\n");
    c.wait_until("busy", |c| c.busy.get(&t) == Some(&true));
    c.type_str(t, "\x03");
    c.wait_until("idle again", |c| c.busy.get(&t) == Some(&false));
}

#[test]
fn busy_reported_for_background_tabs() {
    let server = TestServer::start();
    let (mut c, t1) = attach(&server);
    c.wait_until("initial busy state", |c| c.busy.get(&t1) == Some(&false));
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);
    assert!(
        !active_terms(&ws).contains(&t1),
        "t1 is in a background tab"
    );
    // A program starts in the background tab: closing that tab must ask.
    c.type_str(t1, "sleep 30\n");
    c.wait_until("background busy", |c| c.busy.get(&t1) == Some(&true));

    // A reattached window learns about every tab, not just the active one.
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    let mut c2 = server.connect();
    c2.wait_workspace(|w| w.tabs.len() == 2);
    c2.wait_until("busy on attach", |c| c.busy.get(&t1) == Some(&true));
}

fn root_ratio(ws: &jetty_protocol::WorkspaceView) -> Option<f32> {
    match ws.tabs.first()?.layout.nodes.first()? {
        LayoutNode::Split { ratio, .. } => Some(*ratio),
        _ => None,
    }
}

#[test]
fn set_ratio_persists_across_reattach() {
    let server = TestServer::start();
    let (mut c, t1) = attach(&server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t1),
        dir: SplitDir::Right,
    });
    let ws = c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let t2 = leaves(&ws.tabs[0])[1];
    c.send(&ClientMsg::SetRatio {
        tab: ws.tabs[0].id,
        a: TerminalId::from(t1),
        b: TerminalId::from(t2),
        ratio: 0.3,
    });
    c.wait_workspace(|w| root_ratio(w).is_some_and(|r| (r - 0.3).abs() < 1e-6));

    c.send(&ClientMsg::Detach);
    c.wait_eof();
    let mut c2 = server.connect();
    let ws2 = c2.wait_workspace(|w| !w.tabs.is_empty());
    let r = root_ratio(&ws2).expect("still split");
    assert!((r - 0.3).abs() < 1e-6, "ratio after reattach: {r}");
}

#[test]
fn select_text_returns_the_text() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo sel$((5*5))\n");
    c.wait_screen(t, "sel25");
    c.send(&ClientMsg::SelectText {
        term: TerminalId::from(t),
        start: (0, 0),
        end: (23, 79),
        block: false,
    });
    c.wait_until("selected text", |c| {
        c.selected.as_deref().is_some_and(|s| s.contains("sel25"))
    });
}

#[test]
fn copy_after_scrolling_returns_the_selected_text() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let term = TerminalId::from(t);
    // 60 numbered lines push the earlier ones into history.
    c.type_str(
        t,
        "i=0; while [ $i -lt 60 ]; do echo L$((i+100)); i=$((i+1)); done\n",
    );
    c.wait_screen(t, "L159");
    c.drain_quiet(std::time::Duration::from_millis(200));

    c.send(&ClientMsg::Scroll { term, delta: 10 });
    c.wait_update(t, |u| u.display_offset == 10);
    let top = c.screen_rows(t)[0].trim_end().to_owned();
    assert!(
        top.starts_with('L'),
        "viewport top after scrolling: {top:?}"
    );

    // Viewport row 0 at display offset 10 is live line -10.
    let select = |c: &mut common::TestClient| {
        c.selected = None;
        c.send(&ClientMsg::SelectText {
            term,
            start: (-10, 0),
            end: (-10, 79),
            block: false,
        });
        c.wait_until("selected text", |c| c.selected.is_some());
        c.selected.clone().expect("selected").trim_end().to_owned()
    };
    assert_eq!(select(&mut c), top, "copied while scrolled back");
    // The same live line names the same text after returning to the bottom.
    c.send(&ClientMsg::ScrollToBottom { term });
    c.wait_update(t, |u| u.display_offset == 0);
    assert_eq!(select(&mut c), top, "copied at the live screen");
}

#[test]
fn copy_by_absolute_lines_survives_output() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let term = TerminalId::from(t);
    // 1,200 numbered lines overflow the 1,000-line scrollback.
    c.type_str(
        t,
        "i=0; while [ $i -lt 1200 ]; do echo L$((i+1000)); i=$((i+1)); done\n",
    );
    c.wait_screen(t, "L2199");
    c.drain_quiet(std::time::Duration::from_millis(300));

    // Viewport row 0 at display offset 10 is absolute line `scrolled - 10`.
    c.send(&ClientMsg::Scroll { term, delta: 10 });
    let (_, u) = c.wait_update(t, |u| u.display_offset == 10);
    let top = c.screen_rows(t)[0].trim_end().to_owned();
    assert!(top.starts_with('L'), "viewport top: {top:?}");
    let abs = u.scrolled - 10;

    // More output moves the live-relative line, not the absolute one.
    c.send(&ClientMsg::ScrollToBottom { term });
    c.wait_update(t, |u| u.display_offset == 0);
    c.type_str(
        t,
        "i=0; while [ $i -lt 50 ]; do echo M$((i+100)); i=$((i+1)); done\n",
    );
    c.wait_screen(t, "M149");
    c.drain_quiet(std::time::Duration::from_millis(300));

    let select = |c: &mut common::TestClient, epoch: u32| {
        c.selected = None;
        c.send(&ClientMsg::SelectTextAbs {
            term,
            epoch,
            start: (abs, 0),
            end: (abs, 79),
            block: false,
        });
        c.wait_until("selected text", |c| c.selected.is_some());
        c.selected.clone().expect("selected").trim_end().to_owned()
    };
    assert_eq!(select(&mut c, u.epoch), top, "copied after more output");
    assert_eq!(
        select(&mut c, u.epoch + 1),
        "",
        "a stale epoch answers empty"
    );
}

#[test]
fn selecting_in_a_terminal_that_is_not_the_clients_answers_empty() {
    let server = TestServer::start();
    let (mut c, _) = attach(&server);
    for msg in [
        ClientMsg::SelectText {
            term: TerminalId::from(9999),
            start: (0, 0),
            end: (1, 1),
            block: false,
        },
        ClientMsg::SelectTextAbs {
            term: TerminalId::from(9999),
            epoch: 0,
            start: (0, 0),
            end: (1, 1),
            block: false,
        },
    ] {
        c.selected = None;
        c.send(&msg);
        c.wait_until("an answer", |c| c.selected.is_some());
        assert_eq!(c.selected.as_deref(), Some(""));
    }
}

/// Workspace views received within `quiet` of the last message.
fn count_views(c: &mut common::TestClient, quiet: std::time::Duration) -> usize {
    let mut views = 0;
    while let Some(r) = c.next(quiet) {
        if matches!(r.msg, jetty_protocol::ServerMsg::Workspace(_)) {
            views += 1;
        }
    }
    views
}

#[test]
fn title_spam_from_an_unfocused_terminal_sends_no_views() {
    let server = TestServer::start();
    let (mut c, t1) = attach(&server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t1),
        dir: SplitDir::Right,
    });
    let ws = c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let t2 = leaves(&ws.tabs[0])[1];
    assert_eq!(ws.tabs[0].focused.0, t2, "the new pane takes focus");
    c.wait_screen(t2, "$");
    c.drain_quiet(std::time::Duration::from_millis(300));

    // t1 is not focused: its titles cannot change any tab title.
    c.type_str(
        t1,
        "i=0; while [ $i -lt 50 ]; do printf '\\033]0;spam%d\\007' $i; i=$((i+1)); done; echo spun$((1+1))\n",
    );
    let mut views = 0;
    c.wait_for("spam done", |c, m| {
        views += usize::from(matches!(m, jetty_protocol::ServerMsg::Workspace(_)));
        c.screen_text(t1).contains("spun2")
    });
    views += count_views(&mut c, std::time::Duration::from_millis(300));
    assert_eq!(
        views, 0,
        "workspace views sent for an unfocused terminal's titles"
    );

    // The focused terminal's title still reaches the tab.
    c.type_str(t2, "printf '\\033]0;focused%d\\007' $((40+2))\n");
    c.wait_workspace(|w| w.tabs[0].title == "focused42");
}

#[test]
fn folder_from_the_os_names_tabs_and_is_inherited_and_recorded() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    // `sh` reports no folder (no OSC 7) and sets no title: the server reads
    // the folder from the OS, and the tab is named after it.
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);

    // A split of it starts there.
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t),
        dir: SplitDir::Down,
    });
    let ws = c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let split = leaves(&ws.tabs[0])[1];
    c.type_str(split, "pwd\n");
    c.wait_screen(split, &dir);

    // So does a new tab opened from it.
    c.send(&ClientMsg::NewTab {
        cwd_from: Some(TerminalId::from(t)),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let tab2 = active_terms(&ws)[0];
    assert_eq!(ws.tabs[1].title, name, "named after the inherited folder");
    c.type_str(tab2, "pwd\n");
    c.wait_screen(tab2, &dir);

    // Closing it records the folder for Recently closed.
    c.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(t),
    });
    c.wait_until("the closed session's folder", |c| {
        c.closed
            .as_ref()
            .and_then(|l| l.first())
            .is_some_and(|s| s.cwd.as_deref() == Some(dir.as_str()))
    });
}

#[test]
fn cd_without_osc7_retitles_a_tab_started_in_a_folder() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);

    // The new tab starts in `dir`; `sh` then reports no folder of its own.
    c.send(&ClientMsg::NewTab {
        cwd_from: Some(TerminalId::from(t)),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let tab2 = active_terms(&ws)[0];
    c.wait_workspace(|w| w.tabs[1].title == name);
    c.type_str(tab2, "cd /tmp\n");
    c.wait_workspace(|w| w.tabs[1].title == "tmp");
}

#[test]
fn shell_exiting_on_its_own_records_its_last_folder() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);
    // A second tab keeps the window open when the first shell ends.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);
    c.type_str(t, "exit\n");
    c.wait_until("the exited shell's last folder", |c| {
        c.closed
            .as_ref()
            .and_then(|l| l.first())
            .is_some_and(|s| s.cwd.as_deref() == Some(dir.as_str()))
    });
}

/// A selection over the limit is answered empty with a notice, and a later
/// request is still answered. That the window is not dropped is pinned by
/// `copy::tests::an_over_the_cap_selection_does_not_drop_the_window`; this
/// pins the reply. The limit is a small test one: a real 63 MiB selection
/// needs gigabytes of cells.
#[test]
fn select_all_over_the_frame_cap_keeps_the_window_connected() {
    const LIMIT: usize = 4096;
    let server = TestServer::start_with_config(|cfg| {
        cfg.selection_limit = LIMIT;
        cfg.queue_budget = jetty_server::QueueBudget {
            bytes: LIMIT,
            msgs: 4096,
        };
    });
    let (mut c, t) = attach(&server);
    let term = TerminalId::from(t);
    // 100 lines of 100 columns: over the limit once selected whole.
    c.type_str(
        t,
        "i=0; while [ $i -lt 100 ]; do printf '%0100d\\n' $i; i=$((i+1)); done; echo done$((1+1))\n",
    );
    c.wait_screen(t, "done2");
    c.drain_quiet(std::time::Duration::from_millis(300));

    c.selected = None;
    c.send(&ClientMsg::SelectText {
        term,
        start: (-100, 0),
        end: (23, 79),
        block: false,
    });
    c.wait_until("selected text", |c| c.selected.is_some());
    assert_eq!(c.selected.as_deref(), Some(""), "over the limit: empty");
    c.wait_until("notice", |c| {
        c.notices
            .iter()
            .any(|n| n == "The selection is larger than 63 MiB and was not copied.")
    });

    // Still connected, and a small selection is still answered in full.
    c.selected = None;
    c.send(&ClientMsg::SelectText {
        term,
        start: (0, 0),
        end: (0, 9),
        block: false,
    });
    c.wait_until("second answer", |c| c.selected.is_some());
}
