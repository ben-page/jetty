//! End Workspace through the real `ClientApp`: it asks first, Cancel sends
//! nothing, and OK sends `EndWorkspace` for the window's workspace.

use egui::{Event, Key, Modifiers};
use jetty_protocol::{ClientMsg, SplitDir, WorkspaceId};

use super::test_support::{AREA, split, term};
use super::{ClientApp, Confirmed, Dialog};
use crate::menus::Command;

fn press(key: Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

fn app() -> ClientApp {
    let mut app = ClientApp::for_test();
    let mut ws = split(SplitDir::Right, term(1), term(2));
    ws.id = WorkspaceId::from(5);
    ws.name = "jetty".to_owned();
    ws.tabs[0].title = "build".to_owned();
    app.show(ws);
    app.busy.insert(term(2), true);
    app
}

#[test]
fn end_workspace_command_asks_first() {
    let mut app = app();
    app.run(Command::EndWorkspace(WorkspaceId::from(5)));
    let Some(Dialog::Confirm { text, ok, then }) = app.dialog.as_ref() else {
        panic!("a confirmation");
    };
    assert!(
        text.contains("jetty") && text.contains("build (running)"),
        "{text}"
    );
    assert_eq!(*ok, "End Workspace");
    assert!(matches!(then, Confirmed::Send(m)
        if m == &[ClientMsg::EndWorkspace { workspace: WorkspaceId::from(5) }]));
    assert_eq!(app.take_sent(), Vec::<ClientMsg>::new());
}

#[test]
fn cancel_sends_nothing() {
    let mut app = app();
    app.run(Command::EndWorkspace(WorkspaceId::from(5)));
    app.show_dialog(AREA, 3, Vec::new());
    app.show_dialog(AREA, 1, press(Key::Escape));
    assert!(!app.dialog.is_open());
    assert_eq!(app.take_sent(), Vec::<ClientMsg>::new());
}

#[test]
fn confirm_sends_end_workspace() {
    let mut app = app();
    app.run(Command::EndWorkspace(WorkspaceId::from(5)));
    app.show_dialog(AREA, 3, Vec::new());
    // The first Tab lands on Cancel, the second goes round to End Workspace.
    app.show_dialog(AREA, 1, press(Key::Tab));
    app.show_dialog(AREA, 1, press(Key::Tab));
    app.show_dialog(AREA, 1, press(Key::Space));
    assert_eq!(
        app.take_sent(),
        vec![ClientMsg::EndWorkspace {
            workspace: WorkspaceId::from(5)
        }]
    );
    assert!(!app.dialog.is_open());
}
