//! The modal dialogs: showing the open one (the command palette, a
//! confirmation, the re-run dialog, renaming a tab or a workspace) and
//! carrying out its choice; building the Quit and End Everything
//! confirmation and the re-run dialog for Reopen.

use std::sync::Arc;

use egui::{Color32, Context, FontId, Galley, Key, Ui};
use jetty_config::Action;
use jetty_protocol::{ClientMsg, LaunchSpec, SessionId, SessionView};

use super::activity_view::{AtlasState, atlas_was_reset};
use super::dialog_frame::{self, NARROW, WIDE};
use super::{ClientApp, Confirmed, Dialog, help};
use crate::consent::{self, ConsentPick};
use crate::menus::{cut_name, session_label};
use crate::palette::{self, PaletteOutcome, PaletteTarget};
use crate::workspaces::rename_message;

/// The tallest the re-run dialog's command box and the consent dialog's
/// addition get, in points (a longer text scrolls).
const RERUN_HEIGHT: f32 = 240.0;

impl ClientApp {
    /// Quit and End Everything, once confirmed.
    fn quit_all(&mut self) {
        if matches!(self.conn_state(), Some(crate::ConnState::Ready)) {
            self.quitting = true;
            self.send(ClientMsg::QuitAll);
        } else {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Carries out the palette entry the user chose.
    fn run_palette_target(&mut self, target: &PaletteTarget) {
        match *target {
            PaletteTarget::Action(a) => self.run_action(a),
            PaletteTarget::Command(c) => self.run(c),
        }
    }

    /// Shows the open command palette and carries out its outcome.
    fn show_palette(&mut self) {
        let Some(Dialog::Palette(p)) = self.dialog.as_mut() else {
            return;
        };
        let chord = self
            .bindings
            .iter()
            .find(|(_, a)| *a == Action::CommandPalette)
            .map(|(c, _)| c);
        match palette::show(&self.ctx, p, chord) {
            PaletteOutcome::Open => {}
            PaletteOutcome::Close => self.close_dialog(),
            PaletteOutcome::Run(target) => {
                // Closed first, so a target that opens a dialog shows it.
                self.close_dialog();
                self.run_palette_target(&target);
            }
        }
    }

    /// Shows the open dialog, if any.
    pub(super) fn dialogs(&mut self) {
        if let Some(v) = self.consent_queue.next(!self.dialog.is_open()) {
            self.open_dialog(Dialog::Consent(ConsentDialog::new(v)));
        }
        // These two draw their own frames and carry out their own outcomes.
        match self.dialog.as_ref() {
            Some(Dialog::Palette(_)) => return self.show_palette(),
            Some(Dialog::Settings(_)) => return self.show_settings_dialog(),
            _ => {}
        }
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let mut close = false;
        // Closed by its own answer: the unanswered duty must not run too.
        let mut answered = false;
        let mut send = Vec::new();
        let mut notice = None;
        let mut quit_all = false;
        let mut restart_server = false;
        let ctx = self.ctx.clone();
        match dialog {
            Dialog::Confirm { text, ok, then } => {
                // A long question (the Overview's Quit and End Everything
                // list) scrolls in the frame, keeping the buttons on screen.
                let body = |ui: &mut Ui| {
                    ui.label(text.as_str());
                };
                let (confirmed, cancel) = dialog_frame::dialog(&ctx, NARROW, body, |ui| {
                    let confirmed = ui.button(*ok).clicked();
                    (confirmed, ui.button("Cancel").clicked())
                });
                if confirmed {
                    match then {
                        Confirmed::Send(msgs) => send.append(msgs),
                        Confirmed::QuitAll => quit_all = true,
                        Confirmed::RestartServer => restart_server = true,
                    }
                    close = true;
                } else if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            }
            // Shown above.
            Dialog::Palette(_) | Dialog::Settings(_) => {}
            Dialog::Shortcuts(rows) => close = help::show_shortcuts(&ctx, rows),
            Dialog::About => {
                close = help::show_about(&ctx, &mut self.about_icon);
            }
            Dialog::Consent(c) => {
                let p = show_consent(&ctx, c);
                send.extend(consent::reply(&c.view.adapter, p));
                close = p != ConsentPick::Open;
                answered = close;
            }
            Dialog::Rerun {
                session,
                command,
                label,
                launch,
                missing,
            } => match show_rerun(&ctx, command, label) {
                RerunPick::Open => {}
                RerunPick::Cancel => close = true,
                RerunPick::Reopen { run } => {
                    send.push(rerun_choice(*session, run, launch.clone()));
                    notice = missing.as_deref().map(missing_profile_notice);
                    close = true;
                }
            },
            Dialog::Rename { tab, text } => {
                let prompt = "Rename tab (leave empty to use the program's title)";
                if let Some(title) = rename_dialog(&ctx, prompt, text, &mut close) {
                    send.push(ClientMsg::RenameTab {
                        tab: *tab,
                        title: (!title.is_empty()).then_some(title),
                    });
                }
            }
            Dialog::RenameWorkspace {
                workspace,
                current,
                text,
            } => {
                if let Some(name) = rename_dialog(&ctx, "Rename workspace", text, &mut close) {
                    send.extend(rename_message(*workspace, current, &name));
                }
            }
        }
        for m in send {
            self.send(m);
        }
        if let Some(text) = notice {
            self.show_notice(text);
        }
        if answered {
            self.close_answered_dialog();
        } else if close {
            self.close_dialog();
        }
        if quit_all {
            self.quit_all();
        }
        if restart_server {
            self.restart_server();
        }
    }
}

/// A rename dialog for one frame: `prompt`, the text field (focused), then
/// Rename (or Enter in the field) and Cancel (or Escape). Sets `close` when
/// the user is done; returns the confirmed name, cut by [`cut_name`] (empty
/// when the field was left empty).
fn rename_dialog(
    ctx: &Context,
    prompt: &str,
    text: &mut String,
    close: &mut bool,
) -> Option<String> {
    let mut enter = false;
    let body = |ui: &mut Ui| {
        ui.label(prompt);
        let edit = ui.text_edit_singleline(text);
        if !edit.has_focus() && !edit.lost_focus() {
            edit.request_focus();
        }
        enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    };
    let (rename, cancel) = dialog_frame::dialog(ctx, NARROW, body, |ui| {
        let rename = ui.button("Rename").clicked();
        (rename, ui.button("Cancel").clicked())
    });
    if rename || enter {
        *close = true;
        Some(cut_name(text))
    } else {
        *close |= cancel || ctx.input(|i| i.key_pressed(Key::Escape));
        None
    }
}

/// The consent dialog: a request, its fixed text, and its addition laid out
/// once (so the up to 16 KiB text is not copied or laid out every frame).
pub(super) struct ConsentDialog {
    /// The request.
    pub(super) view: jetty_protocol::ConsentView,
    heading: String,
    intro: String,
    laid_out: Option<LaidOut>,
}

/// What a galley depends on besides the atlas.
#[derive(PartialEq)]
struct LayoutKey {
    wrap_width: f32,
    ppp: f32,
    font: FontId,
    color: Color32,
}

/// The addition's galley and what it was laid out for.
struct LaidOut {
    key: LayoutKey,
    atlas: AtlasState,
    galley: Arc<Galley>,
}

impl ConsentDialog {
    pub(super) fn new(view: jetty_protocol::ConsentView) -> Self {
        Self {
            heading: consent::heading(&view),
            intro: consent::intro(&view),
            view,
            laid_out: None,
        }
    }

    /// The addition's galley for `ui`'s width, scale, font and color: the
    /// cached one unless one of those changed or egui rebuilt its atlas.
    fn galley(&mut self, ui: &Ui) -> Arc<Galley> {
        let key = LayoutKey {
            font: egui::TextStyle::Monospace.resolve(ui.style()),
            wrap_width: ui.available_width(),
            ppp: ui.pixels_per_point(),
            color: ui.visuals().text_color(),
        };
        if let Some(l) = &self.laid_out
            && l.key == key
            && !atlas_was_reset(Some(l.atlas), AtlasState::of(ui))
        {
            return Arc::clone(&l.galley);
        }
        let galley = ui.painter().layout(
            self.view.addition.clone(),
            key.font.clone(),
            key.color,
            key.wrap_width,
        );
        // Read after the layout: a later fall of the fill ratio means a rebuild.
        self.laid_out = Some(LaidOut {
            key,
            atlas: AtlasState::of(ui),
            galley: Arc::clone(&galley),
        });
        galley
    }
}

/// Shows the consent dialog: the exact path and addition (monospace,
/// selectable, scrolling), then Add, Not now and Never (Escape is Not now).
fn show_consent(ctx: &Context, c: &mut ConsentDialog) -> ConsentPick {
    let body = |ui: &mut Ui| {
        ui.heading(c.heading.as_str());
        ui.add_space(6.0);
        ui.add(egui::Label::new(c.intro.as_str()).wrap());
        ui.add_space(6.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(RERUN_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let galley = c.galley(ui);
                    ui.add(egui::Label::new(galley).selectable(true));
                });
        });
        ui.add_space(6.0);
        ui.add(egui::Label::new(consent::outro()).wrap());
    };
    let button = dialog_frame::dialog(ctx, WIDE, body, |ui| {
        let mut button = None;
        for (label, p) in [
            ("Add", ConsentPick::Add),
            ("Not now", ConsentPick::NotNow),
            ("Never", ConsentPick::Never),
        ] {
            if ui.button(label).clicked() {
                button = Some(p);
            }
        }
        button
    });
    consent::pick(button, ctx.input(|i| i.key_pressed(Key::Escape)))
}

/// What the user did in the re-run dialog this frame.
enum RerunPick {
    /// Nothing yet.
    Open,
    /// Cancel or Escape.
    Cancel,
    /// "Reopen and Run" (`run`) or "Just Reopen".
    Reopen {
        /// Run the last command again.
        run: bool,
    },
}

/// Shows the re-run dialog: the question, the whole command in a
/// monospace, wrapped, scrollable box, and its buttons (Escape is Cancel).
fn show_rerun(ctx: &Context, command: &str, label: &str) -> RerunPick {
    let body = |ui: &mut Ui| {
        ui.label(label);
        ui.add_space(6.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(RERUN_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(command).monospace()).wrap());
                });
        });
    };
    let (run, reopen, cancel) = dialog_frame::dialog(ctx, WIDE, body, |ui| {
        let run = ui.button("Reopen and Run").clicked();
        let reopen = ui.button("Just Reopen").clicked();
        (run, reopen, ui.button("Cancel").clicked())
    });
    if run || reopen {
        RerunPick::Reopen { run }
    } else if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) {
        RerunPick::Cancel
    } else {
        RerunPick::Open
    }
}

/// The confirmation Quit and End Everything always shows.
pub(super) fn quit_all_dialog() -> Dialog {
    Dialog::Confirm {
        text: "This ends every terminal in every workspace, including detached ones.".to_owned(),
        ok: "Quit and End Everything",
        then: Confirmed::QuitAll,
    }
}

/// What Reopen does with a recently closed session.
#[derive(Debug, PartialEq)]
pub(super) enum Reopen {
    /// The session has a last command: ask whether to run it again.
    Ask {
        /// The command, as the server reported it.
        command: String,
        /// The session's profile resolved, for starting it again.
        launch: Option<LaunchSpec>,
        /// The profile that no longer exists, if so: the notice waits until
        /// the reopen is sent.
        missing: Option<String>,
    },
    /// Reopen at once with this message.
    Send {
        /// The reopen message.
        msg: ClientMsg,
        /// The profile that no longer exists, if so.
        missing: Option<String>,
    },
}

/// The notice for a reopen whose profile `name` no longer exists.
pub(super) fn missing_profile_notice(name: &str) -> String {
    format!("Profile \"{name}\" no longer exists; reopened a shell instead.")
}

/// What reopening `s` does with its resolved profile `launch`: ask first
/// when it has a last command, else reopen it without running anything.
pub(super) fn reopen_request(
    s: &SessionView,
    launch: Option<LaunchSpec>,
    missing: Option<String>,
) -> Reopen {
    match s.last_command.as_deref() {
        Some(command) if !command.is_empty() => Reopen::Ask {
            command: command.to_owned(),
            launch,
            missing,
        },
        _ => Reopen::Send {
            msg: rerun_choice(s.id, false, launch),
            missing,
        },
    }
}

/// The message for the re-run dialog's choice: "Reopen and Run" (`run`) or
/// "Just Reopen", starting `launch` (the session's profile) when given.
pub(super) fn rerun_choice(session: SessionId, run: bool, launch: Option<LaunchSpec>) -> ClientMsg {
    ClientMsg::ReopenClosed {
        session,
        rerun: run,
        launch,
    }
}

/// The re-run dialog for `s`, showing `command` in full: never cut, with
/// control characters other than newline and tab in caret notation (ESC as
/// `^[`, CR as `^M`), so nothing in it hides what follows.
pub(super) fn rerun_dialog(
    s: &SessionView,
    command: &str,
    launch: Option<LaunchSpec>,
    missing: Option<String>,
) -> Dialog {
    Dialog::Rerun {
        launch,
        missing,
        session: s.id,
        command: visible_controls(command),
        label: format!("Reopen “{}”? Its last command was:", session_label(s)),
    }
}

/// `text` with C0 controls (but newline and tab) and DEL in caret notation
/// (`^@` to `^_`, `^?`): plain ASCII, which every font draws (egui's default
/// fonts lack the Control Pictures block).
fn visible_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\u{0}'..='\u{1f}' | '\u{7f}' => {
                out.push('^');
                // XOR 0x40 maps 0x00..=0x1f to '@'..='_' and 0x7f to '?'.
                out.push(char::from(u8::try_from(c).unwrap_or(b'?') ^ 0x40));
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(id: u64, last_command: Option<&str>) -> SessionView {
        let mut s = SessionView::default();
        s.id = SessionId::from(id);
        s.title = "logs".into();
        s.cwd = Some("/var/log".into());
        s.last_command = last_command.map(str::to_owned);
        s
    }

    #[test]
    fn reopen_with_a_last_command_asks_before_rerunning() {
        assert_eq!(
            reopen_request(&closed(3, Some("tail -f log")), None, None),
            Reopen::Ask {
                command: "tail -f log".into(),
                launch: None,
                missing: None,
            }
        );
        assert_eq!(
            reopen_request(&closed(3, None), None, None),
            Reopen::Send {
                msg: ClientMsg::ReopenClosed {
                    session: SessionId::from(3),
                    rerun: false,
                    launch: None,
                },
                missing: None,
            }
        );
    }

    #[test]
    fn reopen_carries_the_launch_and_defers_the_missing_profile_notice() {
        let mut spec = LaunchSpec::default();
        spec.profile = "Claude Code here".into();
        let Reopen::Ask {
            launch, missing, ..
        } = reopen_request(&closed(3, Some("x")), Some(spec.clone()), None)
        else {
            panic!("ask");
        };
        assert_eq!(launch, Some(spec.clone()));
        assert_eq!(missing, None);
        let Reopen::Send { msg, .. } = reopen_request(&closed(3, None), Some(spec.clone()), None)
        else {
            panic!("send");
        };
        assert_eq!(
            msg,
            ClientMsg::ReopenClosed {
                session: SessionId::from(3),
                rerun: false,
                launch: Some(spec.clone()),
            }
        );
        assert_eq!(
            rerun_choice(SessionId::from(3), true, Some(spec.clone())),
            ClientMsg::ReopenClosed {
                session: SessionId::from(3),
                rerun: true,
                launch: Some(spec),
            }
        );

        // With a command to re-run the request only asks: nothing is
        // reopened (so no notice) until the dialog sends it; the name rides
        // along to be shown then.
        let Reopen::Ask { missing, .. } =
            reopen_request(&closed(3, Some("x")), None, Some("Gone".into()))
        else {
            panic!("ask");
        };
        assert_eq!(missing.as_deref(), Some("Gone"));
        assert_eq!(
            missing_profile_notice("Gone"),
            "Profile \"Gone\" no longer exists; reopened a shell instead."
        );
    }

    #[test]
    fn rerun_dialog_buttons_send_the_choice() {
        let s = SessionId::from(9);
        assert_eq!(
            rerun_choice(s, true, None),
            ClientMsg::ReopenClosed {
                session: s,
                rerun: true,
                launch: None
            }
        );
        assert_eq!(
            rerun_choice(s, false, None),
            ClientMsg::ReopenClosed {
                session: s,
                rerun: false,
                launch: None
            }
        );
    }

    #[test]
    fn rerun_dialog_shows_the_whole_command() {
        let line = "x".repeat(666);
        let command = format!("{line}\n{line}\n{line}");
        assert_eq!(command.chars().count(), 2000);
        assert_eq!(command.lines().count(), 3);
        let s = closed(4, Some(&command));
        let Reopen::Ask { command: asked, .. } = reopen_request(&s, None, None) else {
            panic!("a session with a last command must ask");
        };
        let Dialog::Rerun {
            session,
            command: shown,
            label,
            ..
        } = rerun_dialog(&s, &asked, None, None)
        else {
            panic!("the re-run dialog");
        };
        assert_eq!(session, SessionId::from(4));
        assert_eq!(shown, command, "shown unchanged and untruncated");
        assert!(label.contains("logs — /var/log"), "{label}");
    }

    #[test]
    fn rerun_dialog_makes_control_characters_visible() {
        // A paste-end escape, a carriage return that would hide what follows
        // it, a bell and DEL: each shown in caret notation (plain ASCII, so
        // every font draws it), nothing dropped.
        let command = "echo hi\u{1b}[201~\rrm -rf ~\u{7}\u{7f}\tend";
        let s = closed(5, Some(command));
        let Dialog::Rerun { command: shown, .. } = rerun_dialog(&s, command, None, None) else {
            panic!("the re-run dialog");
        };
        assert_eq!(shown, "echo hi^[[201~^Mrm -rf ~^G^?\tend");
    }

    /// A press of Enter.
    fn enter() -> Vec<egui::Event> {
        press(Key::Enter)
    }

    /// A press of `key`.
    fn press(key: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn enter_does_nothing_in_confirm_consent_or_rerun() {
        let mut view = jetty_protocol::ConsentView::default();
        view.adapter = "claude-code".into();
        view.agent_name = "Claude Code".into();
        view.path = "/home/u/.claude/settings.json".into();
        view.addition = "{ \"hooks\": {} }".into();
        let cases = [
            (
                "Confirm",
                Dialog::Confirm {
                    text: "Detach?".into(),
                    ok: "Detach",
                    then: Confirmed::Send(vec![ClientMsg::Detach]),
                },
            ),
            ("Quit and End Everything", quit_all_dialog()),
            ("Consent", Dialog::Consent(ConsentDialog::new(view))),
            (
                "Re-run",
                rerun_dialog(&closed(4, Some("make")), "make", None, None),
            ),
        ];
        for (name, d) in cases {
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(d));
            app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
            let out = app.show_dialog(super::super::test_support::AREA, 1, enter());
            assert_eq!(app.take_sent(), Vec::new(), "{name}");
            assert!(app.dialog.is_open(), "{name}: still open");
            // Quit not started: `quit_all` sets `quitting` when connected and
            // otherwise (the test app's link has failed) closes the window
            // with `ViewportCommand::Close`.
            assert!(!app.quitting, "{name}");
            let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(
                !commands.contains(&egui::ViewportCommand::Close),
                "{name}: {commands:?}"
            );
        }
    }

    #[test]
    fn tab_then_space_picks_the_first_button_read_left_to_right() {
        // Enter picks nothing, so Tab and Space are the keyboard's way to a
        // button: the first Tab lands on the leftmost one.
        let mut view = jetty_protocol::ConsentView::default();
        view.adapter = "claude-code".into();
        view.addition = "{ \"hooks\": {} }".into();
        let cases = [
            (
                "Confirm",
                Dialog::Confirm {
                    text: "Detach?".into(),
                    ok: "Detach",
                    then: Confirmed::Send(vec![ClientMsg::Detach]),
                },
                ClientMsg::Detach,
            ),
            (
                "Consent",
                Dialog::Consent(ConsentDialog::new(view)),
                ClientMsg::Consent {
                    adapter: "claude-code".into(),
                    choice: jetty_protocol::ConsentChoice::Add,
                },
            ),
            (
                "Re-run",
                rerun_dialog(&closed(4, Some("make")), "make", None, None),
                rerun_choice(SessionId::from(4), true, None),
            ),
        ];
        for (name, d, picked) in cases {
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(d));
            app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
            app.show_dialog(super::super::test_support::AREA, 1, press(Key::Tab));
            app.show_dialog(super::super::test_support::AREA, 1, press(Key::Space));
            assert_eq!(app.take_sent(), vec![picked], "{name}");
            assert!(!app.dialog.is_open(), "{name}: closed");
        }
    }

    #[test]
    fn rename_still_confirms_with_enter() {
        let mut app = ClientApp::for_test();
        let tab = jetty_protocol::TabId::from(7);
        assert!(app.open_dialog(Dialog::Rename {
            tab,
            text: "logs".into(),
        }));
        // The field takes the focus once shown.
        app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
        app.show_dialog(super::super::test_support::AREA, 1, enter());
        assert_eq!(
            app.take_sent(),
            vec![ClientMsg::RenameTab {
                tab,
                title: Some("logs".into()),
            }]
        );
        assert!(!app.dialog.is_open());
    }

    #[test]
    fn quit_all_always_asks_first() {
        let Dialog::Confirm { text, ok, then } = quit_all_dialog() else {
            panic!("Quit and End Everything must open a confirmation");
        };
        assert_eq!(
            text,
            "This ends every terminal in every workspace, including detached ones."
        );
        assert_eq!(ok, "Quit and End Everything");
        assert!(matches!(then, Confirmed::QuitAll));
    }

    /// The consent request the server sends for `adapter`.
    fn consent_view(adapter: &str) -> jetty_protocol::ConsentView {
        let mut view = jetty_protocol::ConsentView::default();
        view.adapter = adapter.into();
        view.agent_name = "Claude Code".into();
        view.path = "/home/u/.claude/settings.json".into();
        view.addition = "{ \"hooks\": {} }".into();
        view
    }

    /// The consent request message for `adapter`.
    fn consent_request(adapter: &str) -> jetty_protocol::ServerMsg {
        jetty_protocol::ServerMsg::ConsentRequest(consent_view(adapter))
    }

    /// The Not now answer for `adapter`.
    fn not_now(adapter: &str) -> ClientMsg {
        ClientMsg::Consent {
            adapter: adapter.into(),
            choice: jetty_protocol::ConsentChoice::NotNow,
        }
    }

    /// The adapter the open consent dialog asks about, if one is open.
    fn asking(app: &ClientApp) -> Option<&str> {
        match app.dialog.as_ref() {
            Some(Dialog::Consent(c)) => Some(c.view.adapter.as_str()),
            _ => None,
        }
    }

    /// An app showing workspace 5 (one tab: terminals 1 and 2, terminal 2
    /// busy) with session 4 (last command `make`) recently closed: every
    /// opener has something to open.
    fn with_workspace() -> ClientApp {
        use super::super::test_support::{split, term};
        let mut app = ClientApp::for_test();
        let mut ws = split(jetty_protocol::SplitDir::Right, term(1), term(2));
        ws.id = jetty_protocol::WorkspaceId::from(5);
        app.show(ws);
        app.busy.insert(term(2), true);
        app.closed = vec![closed(4, Some("make"))];
        app
    }

    /// Opens a dialog the way the user does.
    type Opener = fn(&mut ClientApp);

    /// Whether the dialog is the one an opener opens.
    type Opened = fn(&Dialog) -> bool;

    /// Every way the user opens a dialog, by name, with the dialog it opens.
    fn openers() -> [(&'static str, Opener, Opened); 12] {
        use crate::menus::Command;
        [
            (
                "Quit All",
                |a| a.run(Command::QuitAll),
                |d| {
                    matches!(
                        d,
                        Dialog::Confirm {
                            then: Confirmed::QuitAll,
                            ..
                        }
                    )
                },
            ),
            (
                "About",
                |a| a.run(Command::ShowAbout),
                |d| matches!(d, Dialog::About),
            ),
            // Terminal 2 is busy: the close asks first.
            (
                "the confirm helper",
                |a| a.run(Command::CloseTab(0)),
                |d| {
                    matches!(
                        d,
                        Dialog::Confirm {
                            ok: "Close",
                            then: Confirmed::Send(_),
                            ..
                        }
                    )
                },
            ),
            (
                "Rename Tab",
                |a| a.run(Command::RenameTab(0)),
                |d| matches!(d, Dialog::Rename { .. }),
            ),
            (
                "Rename Workspace",
                |a| a.run(Command::RenameWorkspace),
                |d| matches!(d, Dialog::RenameWorkspace { .. }),
            ),
            (
                "End Workspace",
                |a| a.run(Command::EndWorkspace(jetty_protocol::WorkspaceId::from(5))),
                |d| {
                    matches!(
                        d,
                        Dialog::Confirm {
                            ok: crate::end_workspace::OK,
                            ..
                        }
                    )
                },
            ),
            (
                "Keyboard Shortcuts",
                |a| a.run(Command::ShowShortcuts),
                |d| matches!(d, Dialog::Shortcuts(_)),
            ),
            ("Restart Now", ClientApp::ask_restart_server, |d| {
                matches!(
                    d,
                    Dialog::Confirm {
                        then: Confirmed::RestartServer,
                        ..
                    }
                )
            }),
            (
                "the palette",
                |a| a.run(Command::OpenPalette),
                |d| matches!(d, Dialog::Palette(_)),
            ),
            (
                "Settings",
                |a| a.run(Command::OpenSettings),
                |d| matches!(d, Dialog::Settings(_)),
            ),
            (
                "Reopen",
                |a| a.run(Command::ReopenClosed(SessionId::from(4))),
                |d| matches!(d, Dialog::Rerun { .. }),
            ),
            ("the Overview's dialog", open_overview_quit_all, |d| {
                matches!(
                    d,
                    Dialog::Confirm {
                        then: Confirmed::QuitAll,
                        ..
                    }
                )
            }),
        ]
    }

    /// The Overview's Quit and End Everything, as a click on it leaves it:
    /// the overlay's pending dialog, then the window shows it.
    fn open_overview_quit_all(a: &mut ClientApp) {
        let ov = crate::overview::overlay::OverviewState::new(
            jetty_protocol::OverviewRequest::Show,
            None,
            &a.bindings,
            a.overview_list.clone(),
        );
        a.overview = Some(ov);
        if let Some(ov) = &mut a.overview {
            ov.dialog = Some(crate::overview::dialogs::OverviewDialog::QuitAll {
                text: "End everything?".into(),
            });
        }
        a.show_overview_dialog();
    }

    #[test]
    fn every_opener_opens_its_dialog_when_none_is_open() {
        // The control for the refusal below: each row really opens.
        for (name, open, opened) in openers() {
            let mut app = with_workspace();
            open(&mut app);
            assert!(app.dialog.as_ref().is_some_and(opened), "{name}");
            assert_eq!(app.take_sent(), Vec::new(), "{name}: asks first");
        }
    }

    #[test]
    fn an_opener_refuses_while_a_consent_dialog_is_open() {
        for (name, open, _) in openers() {
            // Built as the server's request builds it, then as it arrives:
            // in `logic`, before this frame's menus, keys and banner run.
            for arrives in [false, true] {
                let mut app = with_workspace();
                app.set_conn_state(crate::ConnState::Ready);
                if arrives {
                    app.deliver(consent_request("claude-code"));
                } else {
                    let d = Dialog::Consent(ConsentDialog::new(consent_view("claude-code")));
                    assert!(app.open_dialog(d), "{name}: opens");
                }
                open(&mut app);
                assert_eq!(asking(&app), Some("claude-code"), "{name} {arrives}");
                assert_eq!(
                    app.take_sent(),
                    Vec::new(),
                    "{name} {arrives}: sends nothing"
                );
                assert!(!app.render_changes.font_list, "{name} {arrives}");
                // Still the user's to answer, and answered once.
                app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
                app.show_dialog(super::super::test_support::AREA, 1, press(Key::Escape));
                assert_eq!(app.take_sent(), vec![not_now("claude-code")], "{name}");
                assert!(app.dialog.as_ref().is_none(), "{name}: closed");
                // Refused, not deferred: nothing opens once it closes (the
                // Overview's frame shows its pending dialog every frame).
                app.show_overview_dialog();
                app.show_dialog(super::super::test_support::AREA, 1, Vec::new());
                assert!(!app.dialog.is_open(), "{name} {arrives}: opened later");
            }
        }
    }

    #[test]
    fn the_palette_closes_before_its_target_opens() {
        // A request arriving behind the palette waits; the palette's Run
        // closes it, so the target opens; the request opens after that.
        let mut app = with_workspace();
        app.run(crate::menus::Command::OpenPalette);
        app.deliver(consent_request("claude-code"));
        let Some(Dialog::Palette(p)) = app.dialog.as_mut() else {
            panic!("the palette is open");
        };
        p.set_query("open settings");
        app.show_dialog(super::super::test_support::AREA, 1, enter());
        assert!(
            matches!(app.dialog.as_ref(), Some(Dialog::Settings(_))),
            "the target opened"
        );
        app.show_dialog(super::super::test_support::AREA, 1, Vec::new());
        assert_eq!(asking(&app), None, "waits behind the settings dialog");
        app.close_dialog();
        app.show_dialog(super::super::test_support::AREA, 1, Vec::new());
        assert_eq!(asking(&app), Some("claude-code"));
    }

    #[test]
    fn a_consent_request_behind_another_dialog_opens_when_it_closes() {
        let area = super::super::test_support::AREA;
        let mut app = ClientApp::for_test();
        app.set_conn_state(crate::ConnState::Ready);
        assert!(app.open_dialog(Dialog::About));
        // Two requests for one adapter: the latest waits, once.
        app.deliver(consent_request("claude-code"));
        app.deliver(consent_request("claude-code"));
        assert!(
            matches!(app.dialog.as_ref(), Some(Dialog::About)),
            "About stays"
        );
        app.close_dialog();
        app.show_dialog(area, 1, Vec::new());
        assert_eq!(asking(&app), Some("claude-code"), "opens when About closes");
        // A request for the adapter already asked about is dropped.
        app.deliver(consent_request("claude-code"));
        app.show_dialog(area, 1, press(Key::Escape));
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
        app.show_dialog(area, 1, Vec::new());
        assert_eq!(asking(&app), None, "asked once");

        // A reconnect between: the new server never made the request, and
        // the old one gets no answer.
        assert!(app.open_dialog(Dialog::About));
        app.deliver(consent_request("claude-code"));
        app.reset(crossbeam_channel::unbounded().1);
        assert!(app.dialog.as_ref().is_none());
        app.show_dialog(area, 1, Vec::new());
        assert_eq!(asking(&app), None);
        app.deliver(consent_request("claude-code"));
        app.reset(crossbeam_channel::unbounded().1);
        assert!(app.dialog.as_ref().is_none());
        app.show_dialog(area, 1, Vec::new());
        assert_eq!(asking(&app), None);
        assert_eq!(app.take_sent(), Vec::new(), "no answer on a reconnect");
    }

    #[test]
    fn closing_the_window_answers_not_now_once() {
        use eframe::App as _;
        let open = |live: bool| {
            let mut app = ClientApp::for_test();
            if live {
                app.set_conn_state(crate::ConnState::Ready);
            }
            app.deliver(consent_request("claude-code"));
            assert_eq!(asking(&app), Some("claude-code"));
            app
        };
        // The window closes with the dialog open.
        let mut app = open(true);
        app.on_exit();
        assert_eq!(
            app.take_sent(),
            vec![not_now("claude-code"), ClientMsg::Detach]
        );
        app.on_exit();
        assert_eq!(app.take_sent(), Vec::new(), "once");
        // Closed unanswered, then the window: one Not now.
        let mut app = open(true);
        app.close_dialog();
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
        app.on_exit();
        assert_eq!(app.take_sent(), vec![ClientMsg::Detach]);
        // Answered, then the window: the answer only.
        let mut app = open(true);
        app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
        app.show_dialog(super::super::test_support::AREA, 1, press(Key::Escape));
        app.on_exit();
        assert_eq!(
            app.take_sent(),
            vec![not_now("claude-code"), ClientMsg::Detach]
        );
        // A reconnect between: nothing for the old server's request.
        let mut app = open(true);
        app.reset(crossbeam_channel::unbounded().1);
        app.on_exit();
        assert_eq!(app.take_sent(), vec![ClientMsg::Detach]);
        // No live connection: nothing to answer.
        let mut app = open(false);
        app.close_dialog();
        app.on_exit();
        assert_eq!(app.take_sent(), vec![ClientMsg::Detach]);
    }
}
