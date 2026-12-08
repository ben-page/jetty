//! The modal dialogs: showing the open one (the command palette, a
//! confirmation, the re-run dialog, renaming a tab or a workspace) and
//! carrying out its choice; building the Quit and End Everything
//! confirmation and the re-run dialog for Reopen.

use std::sync::Arc;

use egui::{Color32, FontId, Galley, Id, Key, Modal, Ui};
use jetty_config::Action;
use jetty_protocol::{ClientMsg, LaunchSpec, SessionId, SessionView};

use super::activity_view::{AtlasState, atlas_was_reset};
use super::{ClientApp, Confirmed, Dialog, help};
use crate::consent::{self, ConsentPick};
use crate::menus::{cut_name, session_label};
use crate::palette::{self, PaletteOutcome, PaletteTarget};
use crate::workspaces::rename_message;

/// The re-run dialog's widest width and its command box's tallest height,
/// in points (a longer command scrolls).
const RERUN_WIDTH: f32 = 560.0;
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
        let Some(Dialog::Palette(p)) = &mut self.dialog else {
            return;
        };
        let chord = self
            .bindings
            .iter()
            .find(|(_, a)| *a == Action::CommandPalette)
            .map(|(c, _)| c);
        match palette::show(&self.ctx, p, chord) {
            PaletteOutcome::Open => {}
            PaletteOutcome::Close => self.dialog = None,
            PaletteOutcome::Run(target) => {
                // Closed first, so a target that opens a dialog shows it.
                self.dialog = None;
                self.run_palette_target(&target);
            }
        }
        if self.dialog.is_none() && self.consent_queue.is_waiting() {
            self.ctx.request_repaint();
        }
    }

    /// Shows the open dialog, if any.
    pub(super) fn dialogs(&mut self) {
        if let Some(v) = self.consent_queue.next(self.dialog.is_none()) {
            self.dialog = Some(Dialog::Consent(ConsentDialog::new(v)));
        }
        if matches!(self.dialog, Some(Dialog::Palette(_))) {
            self.show_palette();
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut send = Vec::new();
        let mut notice = None;
        let mut quit_all = false;
        let mut restart_server = false;
        let ctx = self.ctx.clone();
        Modal::new(Id::unique("jetty-dialog")).show(&ctx, |ui| match dialog {
            Dialog::Confirm { text, ok, then } => {
                // A long question (the Overview's Quit and End Everything
                // list) scrolls, keeping the buttons on screen.
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() * 0.6)
                    .auto_shrink([false, true])
                    .show(ui, |ui| ui.label(text.as_str()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(*ok).clicked() {
                        match then {
                            Confirmed::Send(msgs) => send.append(msgs),
                            Confirmed::QuitAll => quit_all = true,
                            Confirmed::RestartServer => restart_server = true,
                        }
                        close = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            }
            Dialog::Palette(_) => {}
            Dialog::Shortcuts(rows) => close = help::show_shortcuts(ui, rows),
            Dialog::About => close = help::show_about(ui),
            Dialog::Consent(c) => {
                let p = show_consent(ui, c);
                send.extend(consent::reply(&c.view.adapter, p));
                close = p != ConsentPick::Open;
            }
            Dialog::Rerun {
                session,
                command,
                label,
                launch,
                missing,
            } => match show_rerun(ui, command, label) {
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
                if let Some(title) = rename_dialog(ui, prompt, text, &mut close) {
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
                if let Some(name) = rename_dialog(ui, "Rename workspace", text, &mut close) {
                    send.extend(rename_message(*workspace, current, &name));
                }
            }
        });
        for m in send {
            self.send(m);
        }
        if let Some(text) = notice {
            self.show_notice(text);
        }
        if close {
            self.dialog = None;
            if self.consent_queue.is_waiting() {
                // The next consent dialog opens next frame, not on next input.
                self.ctx.request_repaint();
            }
        }
        if quit_all {
            self.quit_all();
        }
        if restart_server {
            self.restart_server();
        }
    }
}

/// A rename dialog's contents for one frame: `prompt`, the text field
/// (focused), Rename (or Enter) and Cancel (or Escape). Sets `close` when the
/// user is done; returns the confirmed name, cut by [`cut_name`] (empty when
/// the field was left empty).
fn rename_dialog(
    ui: &mut egui::Ui,
    prompt: &str,
    text: &mut String,
    close: &mut bool,
) -> Option<String> {
    ui.label(prompt);
    let edit = ui.text_edit_singleline(text);
    if !edit.has_focus() && !edit.lost_focus() {
        edit.request_focus();
    }
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let mut name = None;
    ui.horizontal(|ui| {
        if ui.button("Rename").clicked() || enter {
            name = Some(cut_name(text));
            *close = true;
        }
        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            *close = true;
        }
    });
    name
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

/// Draws the consent dialog: the exact path and addition (monospace,
/// selectable, scrolling), then Add, Not now and Never.
fn show_consent(ui: &mut Ui, c: &mut ConsentDialog) -> ConsentPick {
    ui.set_width(RERUN_WIDTH.min(ui.ctx().content_rect().width() * 0.9));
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
    ui.add_space(8.0);
    ui.horizontal(|ui| {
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
        consent::pick(button, ui.input(|i| i.key_pressed(Key::Escape)))
    })
    .inner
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

/// The re-run dialog's contents: the question, the whole command in a
/// monospace, wrapped, scrollable box, and its buttons (Escape is Cancel).
fn show_rerun(ui: &mut egui::Ui, command: &str, label: &str) -> RerunPick {
    ui.set_width(RERUN_WIDTH.min(ui.ctx().content_rect().width() * 0.9));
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
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let run = ui.button("Reopen and Run").clicked();
        let reopen = ui.button("Just Reopen").clicked();
        if run || reopen {
            RerunPick::Reopen { run }
        } else if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            RerunPick::Cancel
        } else {
            RerunPick::Open
        }
    })
    .inner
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
}
