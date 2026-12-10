//! The activity panel's opening through the real `ClientApp` (see
//! `test_support`): an agent's panel stays closed until the user opens it,
//! its "N commands" pill opens it, and the choice is saved for every window.

use egui::{Event, Modifiers, PointerButton, Pos2};
use jetty_config::SettingChange;
use jetty_protocol::{
    ActivityEntryView, AgentView, EntryStateView, ServerMsg, SplitDir, TerminalView,
};

use super::ClientApp;
use super::activity_view::pill_id;
use super::test_support::{shapes, split, term, term_view};

/// Terminal 1 (an agent that ran `commands` commands) above terminal 2 (a
/// shell), with the settings' defaults.
fn agent_beside_a_shell(commands: u64) -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(split(SplitDir::Down, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 0, 0));
    app.add_term(term(2), term_view(80, 24, 0, 0));
    let mut agent = TerminalView::default();
    agent.id = term(1);
    agent.agent = Some(AgentView::default());
    app.statuses.terminals.insert(term(1), agent);
    let entries = (1..=commands)
        .map(|id| {
            let mut e = ActivityEntryView::default();
            e.id = id;
            e.command = format!("cargo test {id}");
            e.state = EntryStateView::Passed;
            e
        })
        .collect();
    let msg = ServerMsg::Activity {
        term: term(1),
        reset: true,
        entries,
    };
    app.activity_message(term(1), &msg);
    app.relayout();
    app
}

/// One frame drawing the pills at `time`, given `events`; runs the command
/// a click picked, as the window does. Returns the drawn texts.
fn pill_frame(app: &mut ClientApp, time: f64, events: Vec<Event>) -> Vec<String> {
    let mut texts = Vec::new();
    let out = app.frame_in(super::test_support::AREA, time, events, |app, ui| {
        if let Some(c) = app.draw_activity_pills(ui) {
            app.run(c);
        }
    });
    for s in shapes(&out) {
        if let egui::Shape::Text(t) = s {
            texts.push(t.galley.text().to_owned());
        }
    }
    texts
}

fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn an_agents_panel_stays_closed_and_a_pill_counts_its_commands() {
    let mut app = agent_beside_a_shell(3);
    assert!(!app.activity_panel_open(term(1)), "never opens by itself");
    assert_eq!(app.geom.panels.len(), 0);
    // egui sizes a new area invisibly first.
    pill_frame(&mut app, 1.0, Vec::new());
    let texts = pill_frame(&mut app, 1.1, Vec::new());
    assert_eq!(texts, ["3 commands"], "only the agent's pane has one");
    // In the agent's pane, at its top right (the panel's side).
    let pill = app
        .ctx
        .memory(|m| m.area_rect(pill_id(term(1))))
        .expect("drawn");
    let (_, outer) = app.pane_rects(term(1));
    assert!(outer.contains_rect(pill), "{pill:?} in {outer:?}");
    assert!(pill.center().x > outer.center().x && pill.center().y < outer.center().y);
}

#[test]
fn an_agent_with_no_commands_has_no_pill() {
    let mut app = agent_beside_a_shell(0);
    pill_frame(&mut app, 1.0, Vec::new());
    assert_eq!(pill_frame(&mut app, 1.1, Vec::new()), Vec::<String>::new());
}

#[test]
fn the_pill_opens_the_panel_and_saves_the_choice_for_every_window() {
    let mut app = agent_beside_a_shell(1);
    pill_frame(&mut app, 1.0, Vec::new());
    pill_frame(&mut app, 1.1, Vec::new());
    let at = app
        .ctx
        .memory(|m| m.area_rect(pill_id(term(1))))
        .expect("drawn")
        .center();
    pill_frame(
        &mut app,
        2.0,
        vec![Event::PointerMoved(at), press(at, true)],
    );
    pill_frame(&mut app, 2.1, vec![press(at, false)]);
    assert!(app.settings.activity_panel.open_for_agents);
    assert_eq!(app.take_saved(), [SettingChange::ActivityPanelOpen(true)]);
    app.relayout();
    assert!(app.activity_panel_open(term(1)));
    assert_eq!(app.geom.panels.len(), 1);
    // The open panel needs no pill.
    pill_frame(&mut app, 3.0, Vec::new());
    assert_eq!(pill_frame(&mut app, 3.1, Vec::new()), Vec::<String>::new());
}

#[test]
fn closing_an_agents_panel_is_saved_too_but_a_shells_stays_in_this_window() {
    let mut app = agent_beside_a_shell(1);
    app.settings.activity_panel.open_for_agents = true;
    app.relayout();
    assert!(app.activity_panel_open(term(1)));
    app.toggle_activity_panel(term(1));
    assert!(!app.settings.activity_panel.open_for_agents);
    assert_eq!(app.take_saved(), [SettingChange::ActivityPanelOpen(false)]);
    // A shell's panel is its own, in this window: nothing is saved.
    app.toggle_activity_panel(term(2));
    assert!(app.activity_panel_open(term(2)));
    assert_eq!(app.take_saved(), Vec::<SettingChange>::new());
}
