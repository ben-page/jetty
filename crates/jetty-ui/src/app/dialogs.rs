//! The modal dialogs: showing the open one (the command palette, a
//! confirmation, the re-run dialog, renaming a tab or a workspace, naming a
//! new workspace) and
//! carrying out its choice; building the Quit and End Everything
//! confirmation and the re-run dialog for Reopen and for a restored
//! terminal's held command.

use std::collections::HashSet;
use std::sync::Arc;

use egui::{Color32, Context, FontId, Galley, Id, Key, Ui};
use jetty_config::Action;
use jetty_protocol::{
    ClientMsg, LaunchSpec, LayoutNode, SessionId, SessionView, TerminalId, WorkspaceView,
};

use super::activity_view::{AtlasState, atlas_was_reset};
use super::dialog_frame::{self, NARROW, WIDE};
use super::{ClientApp, Confirmed, Dialog, help};
use crate::consent::{self, ConsentPick};
use crate::menus::{cut_name, session_label};
use crate::palette::{self, PaletteOutcome, PaletteTarget};
use crate::workspaces::{new_workspace_name, rename_message};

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
                self.close_answered_dialog();
                self.run_palette_target(&target);
            }
        }
    }

    /// Opens the consent request that waited for the open dialog to close.
    fn open_waiting_consent(&mut self) {
        if let Some(v) = self.consent_queue.next(!self.dialog.is_open()) {
            self.open_dialog(Dialog::Consent(ConsentDialog::new(v)));
        }
    }

    /// With no dialog open, asks about the next held command of this window's workspace (see [`held_dialog`]),
    /// once per terminal.
    fn open_held_dialog(&mut self) {
        if self.dialog.is_open() {
            return;
        }
        let busy = |t| self.is_busy(t);
        let Some(d) = self
            .ws
            .as_ref()
            .and_then(|ws| held_dialog(ws, self.focused, &self.held_asked, &busy))
        else {
            return;
        };
        if let Dialog::Held { term, .. } = &d {
            self.held_asked.insert(*term);
        }
        self.open_dialog(d);
    }

    /// Shows the open held-command dialog and sends its answer: Run or Don't Run; Cancel leaves the command held. After
    /// Run the terminal may be asked about again: the server keeps the command when a program started meanwhile, and
    /// the prompt comes back once the terminal is idle.
    fn show_held_dialog(&mut self, armed: bool, focus_safe: bool) {
        let Some(Dialog::Held {
            term,
            command,
            label,
        }) = self.dialog.as_ref()
        else {
            return;
        };
        let term = *term;
        match show_rerun(&self.ctx, command, label, HELD_BUTTONS, armed, focus_safe) {
            RerunPick::Open => {}
            RerunPick::Cancel => self.close_dialog(),
            RerunPick::Reopen { run } => {
                if run {
                    self.held_asked.remove(&term);
                }
                self.send(ClientMsg::AnswerHeld { term, run });
                self.close_answered_dialog();
            }
        }
    }

    /// Opens a dialog that waited for none to be open: a consent request, else a held command's question.
    fn open_waiting_dialog(&mut self) {
        self.open_waiting_consent();
        self.open_held_dialog();
    }

    /// Shows the open dialog if it draws its own frame and carries out its own outcome (the palette, the settings
    /// dialog, a held command's question); `false` for any other.
    fn show_own_frame_dialog(&mut self, armed: bool, focus_safe: bool) -> bool {
        match self.dialog.as_ref() {
            Some(Dialog::Palette(_)) => self.show_palette(),
            Some(Dialog::Settings(_)) => self.show_settings_dialog(),
            Some(Dialog::Held { .. }) => self.show_held_dialog(armed, focus_safe),
            _ => return false,
        }
        true
    }

    /// Shows the open dialog, if any.
    pub(super) fn dialogs(&mut self) {
        self.open_waiting_dialog();
        // False only for a dialog the user did not open, inside its arming.
        let armed = self.arm_dialog();
        // The first Tab goes to the safe button.
        let focus_safe = self.dialog.is_open() && self.dialog_keyboard_start(armed);
        if self.show_own_frame_dialog(armed, focus_safe) {
            return;
        }
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let mut close = false;
        // Closed by its own answer (`close` need not be set too): the
        // unanswered duty must not run.
        let mut answered = false;
        let mut send = Vec::new();
        let mut notice = None;
        let mut quit_all = false;
        let mut restart_server = false;
        // New Workspace's Create: the name (`None`: a generated one).
        let mut create_workspace = None;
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
                    (confirmed, safe_button(ui, "Cancel", focus_safe).clicked())
                });
                if confirmed {
                    match then {
                        Confirmed::Send(msgs) => send.append(msgs),
                        Confirmed::QuitAll => quit_all = true,
                        Confirmed::RestartServer => restart_server = true,
                    }
                    answered = true;
                } else if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            }
            // Shown above.
            Dialog::Palette(_) | Dialog::Settings(_) | Dialog::Held { .. } => {}
            Dialog::Shortcuts(rows) => close = help::show_shortcuts(&ctx, rows),
            Dialog::About => {
                close = help::show_about(&ctx, &mut self.about_icon);
            }
            Dialog::Consent(c) => {
                let p = show_consent(&ctx, c, armed, focus_safe);
                send.extend(consent::reply(&c.view.adapter, p));
                answered = p != ConsentPick::Open;
            }
            Dialog::Rerun {
                session,
                command,
                label,
                launch,
                missing,
            } => match show_rerun(&ctx, command, label, REOPEN_BUTTONS, true, focus_safe) {
                RerunPick::Open => {}
                RerunPick::Cancel => close = true,
                RerunPick::Reopen { run } => {
                    send.push(rerun_choice(*session, run, launch.clone()));
                    notice = missing.as_deref().map(missing_profile_notice);
                    answered = true;
                }
            },
            Dialog::Rename { .. }
            | Dialog::RenameWorkspace { .. }
            | Dialog::NewWorkspace { .. } => {
                if let Some(named) = name_dialog(&ctx, dialog, &mut close) {
                    match named {
                        Named::Send(msg) => send.extend(msg),
                        Named::CreateWorkspace(name) => create_workspace = Some(name),
                    }
                    answered = true;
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
        if let Some(name) = create_workspace {
            self.start_new_workspace(name);
        }
    }
}

/// A dialog's safe button, labelled `label`, taking the keyboard focus when
/// `focus` (the dialog's first Tab, see `dialog_slot`).
fn safe_button(ui: &mut Ui, label: &str, focus: bool) -> egui::Response {
    let button = ui.button(label);
    if focus {
        button.request_focus();
    }
    button
}

/// What a confirmed name dialog does.
enum Named {
    /// Send this, if anything (an unchanged workspace name sends nothing).
    Send(Option<ClientMsg>),
    /// Start a new workspace with this name (`None`: a generated one).
    CreateWorkspace(Option<String>),
}

/// The open rename or New Workspace dialog for one frame: its answer once
/// confirmed; `None` while it is open or when it closed unanswered (`close`
/// set). Any other dialog: `None`.
fn name_dialog(ctx: &Context, dialog: &mut Dialog, close: &mut bool) -> Option<Named> {
    match dialog {
        Dialog::Rename { tab, text } => {
            let prompt = "Rename tab (leave empty to use the program's title)";
            let title = rename_dialog(ctx, prompt, "Rename", text, close)?;
            Some(Named::Send(Some(ClientMsg::RenameTab {
                tab: *tab,
                title: (!title.is_empty()).then_some(title),
            })))
        }
        Dialog::RenameWorkspace {
            workspace,
            current,
            text,
        } => {
            let name = rename_dialog(ctx, "Rename workspace", "Rename", text, close)?;
            Some(Named::Send(rename_message(*workspace, current, &name)))
        }
        Dialog::NewWorkspace { text } => {
            let prompt = "Name the new workspace (leave empty for a generated name)";
            let name = rename_dialog(ctx, prompt, "Create", text, close)?;
            Some(Named::CreateWorkspace(new_workspace_name(&name)))
        }
        _ => None,
    }
}

/// A name dialog for one frame: `prompt`, the text field (focused), then
/// the `ok` button (Rename, Create; or Enter in the field) and Cancel (or
/// Escape). Sets `close` when the user is done; returns the confirmed name,
/// cut by [`cut_name`] (empty when the field was left empty).
fn rename_dialog(
    ctx: &Context,
    prompt: &str,
    ok: &str,
    text: &mut String,
    close: &mut bool,
) -> Option<String> {
    let mut enter = false;
    let body = |ui: &mut Ui| {
        ui.label(prompt);
        let edit = ui.text_edit_singleline(text);
        // Once, when the dialog opens: Tab must be able to leave the field.
        let opening = super::dialog_slot::opening(ui.ctx());
        let focused = Id::unique("jetty-rename-focused");
        if ui.data(|d| d.get_temp::<u64>(focused)) != Some(opening) {
            edit.request_focus();
            ui.data_mut(|d| d.insert_temp(focused, opening));
        }
        enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    };
    let (rename, cancel) = dialog_frame::dialog(ctx, NARROW, body, |ui| {
        let rename = ui.button(ok).clicked();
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
/// Until `armed` the buttons are drawn disabled and Escape answers nothing.
/// Not now is the safe button, focused when `focus_safe`.
fn show_consent(
    ctx: &Context,
    c: &mut ConsentDialog,
    armed: bool,
    focus_safe: bool,
) -> ConsentPick {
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
        if !armed {
            ui.disable();
        }
        let mut button = None;
        for (label, p) in [
            ("Add", ConsentPick::Add),
            ("Not now", ConsentPick::NotNow),
            ("Never", ConsentPick::Never),
        ] {
            let safe = focus_safe && p == ConsentPick::NotNow;
            if safe_button(ui, label, safe).clicked() {
                button = Some(p);
            }
        }
        button
    });
    let escape = armed && ctx.input(|i| i.key_pressed(Key::Escape));
    consent::pick(button, escape)
}

/// What the user did in the re-run dialog this frame.
enum RerunPick {
    /// Nothing yet.
    Open,
    /// Cancel or Escape.
    Cancel,
    /// The run button (`run`) or the other one ("Just Reopen", "Don't Run").
    Reopen {
        /// Run the last command again.
        run: bool,
    },
}

/// The re-run dialog's buttons besides Cancel: the one that runs, the other
/// one, and which of them all is safe (takes the first Tab).
#[derive(Clone, Copy)]
struct RerunButtons {
    run: &'static str,
    other: &'static str,
    safe: SafeButton,
}

/// The re-run dialog's safe button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SafeButton {
    /// The other one: it runs nothing.
    Other,
    /// Cancel: the other one changes something too.
    Cancel,
}

/// The re-run dialog's buttons for Reopen: run, then reopen without running
/// (safe: it runs nothing).
const REOPEN_BUTTONS: RerunButtons = RerunButtons {
    run: "Reopen and Run",
    other: "Just Reopen",
    safe: SafeButton::Other,
};
/// The re-run dialog's buttons for a restored terminal's held command: run it, or drop it (Cancel, which leaves it
/// held, is safe).
const HELD_BUTTONS: RerunButtons = RerunButtons {
    run: "Run",
    other: "Don't Run",
    safe: SafeButton::Cancel,
};

/// Shows the re-run dialog: the question, the whole command in a
/// monospace, wrapped, scrollable box, and its buttons, `run` and `other`
/// then Cancel (Escape is Cancel). Until it is `armed` (a dialog the user did
/// not open, see `dialog_slot`) its buttons are disabled and Escape counts for
/// nothing. The safe button takes the focus when `focus_safe`.
fn show_rerun(
    ctx: &Context,
    command: &str,
    label: &str,
    buttons: RerunButtons,
    armed: bool,
    focus_safe: bool,
) -> RerunPick {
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
        if !armed {
            ui.disable();
        }
        let run = ui.button(buttons.run).clicked();
        let other_safe = focus_safe && buttons.safe == SafeButton::Other;
        let reopen = safe_button(ui, buttons.other, other_safe).clicked();
        let cancel_safe = focus_safe && buttons.safe == SafeButton::Cancel;
        (
            run,
            reopen,
            safe_button(ui, "Cancel", cancel_safe).clicked(),
        )
    });
    if !armed {
        RerunPick::Open
    } else if run || reopen {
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

/// The re-run dialog for the next restored terminal of the active tab of `ws` that holds a command, is not `busy`
/// (running a program) and that this window has not asked about (`asked`): the `focused` terminal first, then the
/// tab's reading order. `None` when there is none.
pub(super) fn held_dialog(
    ws: &WorkspaceView,
    focused: Option<TerminalId>,
    asked: &HashSet<TerminalId>,
    busy: &dyn Fn(TerminalId) -> bool,
) -> Option<Dialog> {
    let tab = ws.tabs.get(usize::try_from(ws.active_tab).ok()?)?;
    let mut order: Vec<TerminalId> = tab
        .layout
        .nodes
        .iter()
        .filter_map(|n| match n {
            LayoutNode::Leaf(t) => Some(*t),
            _ => None,
        })
        .collect();
    if let Some(f) = focused.filter(|f| order.contains(f)) {
        order.retain(|t| *t != f);
        order.insert(0, f);
    }
    order
        .into_iter()
        .filter(|t| !asked.contains(t) && !busy(*t))
        .find_map(|t| {
            let command = ws
                .terminals
                .iter()
                .find(|v| v.id == t)?
                .held_command
                .as_deref()
                .filter(|c| !c.is_empty())?;
            Some(Dialog::Held {
                term: t,
                command: visible_controls(command),
                label: format!(
                    "Run this again in “{}”? It was running when Jetty last stopped:",
                    tab.title
                ),
            })
        })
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
    use crate::app::test_support::{AREA, button, split, term};
    use egui::{Event, Modifiers, PointerButton, Pos2};
    use jetty_protocol::{SplitDir, TerminalView};

    /// `ws` with `held` as the commands its terminals hold.
    fn holding(mut ws: WorkspaceView, held: &[(TerminalId, &str)]) -> WorkspaceView {
        ws.tabs[0].title = "web".into();
        ws.terminals = held
            .iter()
            .map(|(t, c)| {
                let mut v = TerminalView::default();
                v.id = *t;
                v.held_command = Some((*c).to_owned());
                v
            })
            .collect();
        ws
    }

    fn idle(_: TerminalId) -> bool {
        false
    }

    #[allow(clippy::needless_pass_by_value)] // takes `held_dialog`'s result as it comes
    fn held_term(d: Option<Dialog>) -> Option<TerminalId> {
        match d.as_ref() {
            Some(Dialog::Held { term, .. }) => Some(*term),
            _ => None,
        }
    }

    #[test]
    fn the_held_prompt_asks_for_the_focused_terminal_first_and_once() {
        let ws = holding(
            split(SplitDir::Right, term(1), term(2)),
            &[(term(1), "npm run dev"), (term(2), "make watch")],
        );
        let mut asked = HashSet::new();
        assert_eq!(
            held_term(held_dialog(&ws, Some(term(2)), &asked, &idle)),
            Some(term(2))
        );
        assert_eq!(
            held_term(held_dialog(&ws, None, &asked, &idle)),
            Some(term(1))
        );
        asked.insert(term(2));
        assert_eq!(
            held_term(held_dialog(&ws, Some(term(2)), &asked, &idle)),
            Some(term(1))
        );
        asked.insert(term(1));
        assert_eq!(
            held_term(held_dialog(&ws, Some(term(2)), &asked, &idle)),
            None
        );
        // A terminal running a program waits until it is idle.
        let two_busy = |t: TerminalId| t == term(2);
        assert_eq!(
            held_term(held_dialog(&ws, Some(term(2)), &HashSet::new(), &two_busy)),
            Some(term(1))
        );
        let Some(Dialog::Held { command, label, .. }) =
            held_dialog(&ws, Some(term(1)), &HashSet::new(), &idle)
        else {
            panic!("a held dialog");
        };
        assert_eq!(command, "npm run dev");
        assert!(label.contains("“web”"), "{label}");
    }

    #[test]
    fn only_the_active_tab_and_a_held_command_are_asked_about() {
        let plain = holding(split(SplitDir::Right, term(1), term(2)), &[]);
        assert!(held_dialog(&plain, None, &HashSet::new(), &idle).is_none());
        let mut background = holding(
            split(SplitDir::Right, term(1), term(2)),
            &[(term(3), "make")],
        );
        let mut tab = background.tabs[0].clone();
        tab.layout.nodes = vec![LayoutNode::Leaf(term(3))];
        background.tabs.push(tab);
        assert!(held_dialog(&background, None, &HashSet::new(), &idle).is_none());
        background.active_tab = 1;
        assert_eq!(
            held_term(held_dialog(&background, None, &HashSet::new(), &idle)),
            Some(term(3))
        );
    }

    fn click(app: &mut ClientApp, pos: Pos2) {
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        app.show_dialog(AREA, 1, vec![Event::PointerMoved(pos)]);
        for events in [vec![press(true)], vec![press(false)]] {
            let time = app.ctx.input(|i| i.time) + 0.1;
            app.frame_in(AREA, time, events, |app, _| app.dialogs());
        }
    }

    #[test]
    fn a_window_showing_a_held_command_asks_and_sends_the_answer() {
        for (label, run) in [("Run", true), ("Don't Run", false)] {
            let mut app = ClientApp::for_test();
            app.show(holding(
                split(SplitDir::Right, term(1), term(2)),
                &[(term(1), "npm run dev")],
            ));
            let out = app.show_dialog(AREA, 8, Vec::new());
            assert!(
                matches!(app.dialog.as_ref(), Some(Dialog::Held { .. })),
                "{label}"
            );
            click(&mut app, button(&out, label).center());
            assert!(!app.dialog.is_open(), "{label}");
            assert!(
                app.take_sent()
                    .contains(&ClientMsg::AnswerHeld { term: term(1), run }),
                "{label}"
            );
            // Don't Run is asked once in this window, even while the view still shows it held. After Run, a view
            // that still holds it (a program started meanwhile) asks again once the terminal is idle.
            app.busy.insert(term(1), run);
            app.show_dialog(AREA, 2, Vec::new());
            assert!(!app.dialog.is_open(), "{label}");
            app.busy.insert(term(1), false);
            app.show_dialog(AREA, 2, Vec::new());
            assert_eq!(app.dialog.is_open(), run, "{label}");
        }
    }

    #[test]
    fn the_held_prompt_takes_no_answer_until_it_arms() {
        let escape = || Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut app = ClientApp::for_test();
        app.show(holding(
            split(SplitDir::Right, term(1), term(2)),
            &[(term(1), "npm run dev")],
        ));
        // Jetty opened it, not the user: typing that was meant for the terminal must not answer it.
        let t0 = app.ctx.input(|i| i.time);
        app.frame_in(AREA, t0 + 0.05, Vec::new(), |app, _| app.dialogs());
        app.frame_in(AREA, t0 + 0.1, vec![escape()], |app, _| app.dialogs());
        assert!(
            matches!(app.dialog.as_ref(), Some(Dialog::Held { .. })),
            "unarmed"
        );
        app.show_dialog(AREA, 2, vec![escape()]);
        assert!(!app.dialog.is_open(), "armed: Escape cancels");
    }

    #[test]
    fn the_held_prompts_first_tab_lands_on_cancel() {
        // Don't Run drops the command, so Cancel (which leaves it held) is
        // the safe button: Tab then Space answers nothing.
        let tab = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut app = ClientApp::for_test();
        app.show(holding(
            split(SplitDir::Right, term(1), term(2)),
            &[(term(1), "npm run dev")],
        ));
        // Each frame a second after the last: armed by the second.
        app.show_dialog(AREA, 3, Vec::new());
        app.show_dialog(AREA, 1, vec![tab(egui::Key::Tab)]);
        app.show_dialog(AREA, 1, vec![tab(egui::Key::Space)]);
        assert_eq!(app.take_sent(), Vec::new());
        assert!(!app.dialog.is_open(), "Cancel closed it");
    }

    #[test]
    fn cancel_leaves_the_command_held_unanswered() {
        let mut app = ClientApp::for_test();
        app.show(holding(
            split(SplitDir::Right, term(1), term(2)),
            &[(term(1), "npm run dev")],
        ));
        let out = app.show_dialog(AREA, 8, Vec::new());
        click(&mut app, button(&out, "Cancel").center());
        assert!(!app.dialog.is_open());
        assert!(
            !app.take_sent()
                .iter()
                .any(|m| matches!(m, ClientMsg::AnswerHeld { .. }))
        );
    }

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

    /// A press of `key` with Shift held.
    fn shift_press(key: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }]
    }

    #[test]
    fn the_first_tab_lands_on_the_safe_button_not_the_leftmost() {
        // Enter picks nothing, so Tab is the keyboard's way to a button: the
        // first Tab (or Shift+Tab) focuses the safe one, so the habit Tab
        // then Enter (or Space) cannot confirm. (A dialog the user did not
        // open takes neither inside its arming time, below.)
        let cases = || {
            [
                (
                    "Confirm",
                    Dialog::Confirm {
                        text: "Detach?".into(),
                        ok: "Detach",
                        then: Confirmed::Send(vec![ClientMsg::Detach]),
                    },
                    Vec::new(),
                ),
                ("Quit and End Everything", quit_all_dialog(), Vec::new()),
                (
                    "Re-run",
                    rerun_dialog(&closed(4, Some("make")), "make", None, None),
                    vec![rerun_choice(SessionId::from(4), false, None)],
                ),
            ]
        };
        for first in [press(Key::Tab), shift_press(Key::Tab)] {
            for then in [Key::Space, Key::Enter] {
                for (name, d, picked) in cases() {
                    let mut app = ClientApp::for_test();
                    assert!(app.open_dialog(d));
                    app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
                    app.show_dialog(super::super::test_support::AREA, 1, first.clone());
                    app.show_dialog(super::super::test_support::AREA, 1, press(then));
                    assert_eq!(app.take_sent(), picked, "{name} {then:?}");
                    assert!(!app.dialog.is_open(), "{name} {then:?}: closed");
                    assert!(!app.quitting, "{name}");
                }
            }
        }
    }

    #[test]
    fn a_second_tab_moves_on_from_the_safe_button() {
        // Past the safe button the keyboard reaches every button: from
        // Cancel, the next Tab goes round to the confirming one.
        let mut app = ClientApp::for_test();
        assert!(app.open_dialog(Dialog::Confirm {
            text: "Detach?".into(),
            ok: "Detach",
            then: Confirmed::Send(vec![ClientMsg::Detach]),
        }));
        app.show_dialog(super::super::test_support::AREA, 3, Vec::new());
        for _ in 0..2 {
            app.show_dialog(super::super::test_support::AREA, 1, press(Key::Tab));
        }
        app.show_dialog(super::super::test_support::AREA, 1, press(Key::Space));
        assert_eq!(app.take_sent(), vec![ClientMsg::Detach]);
    }

    #[test]
    fn a_dialog_takes_the_keyboard_from_the_terminal_area() {
        // The terminal area holds egui's focus (and its Tab) while no dialog
        // is open; a dialog the user opens takes it, so its first Tab still
        // lands on the safe button.
        let mut app = ClientApp::for_test();
        let area = super::super::test_support::AREA;
        // The window's order: the terminal area, then the dialogs.
        let frame = |app: &mut ClientApp, time: f64, events| {
            app.frame_in(area, time, events, |app, ui| {
                app.hold_keyboard_focus(ui, area);
                app.dialogs();
            })
        };
        frame(&mut app, 1.0, Vec::new());
        assert!(app.ctx.memory(egui::Memory::focused).is_some());
        assert!(app.open_dialog(quit_all_dialog()));
        for t in 2..5 {
            frame(&mut app, f64::from(t), Vec::new());
        }
        frame(&mut app, 5.0, press(Key::Tab));
        let out = frame(&mut app, 6.0, press(Key::Enter));
        assert!(!app.dialog.is_open(), "Cancel closed it");
        // Quit not started (the test app's failed link would close the window).
        assert!(!app.quitting);
        let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            !commands.contains(&egui::ViewportCommand::Close),
            "{commands:?}"
        );
    }

    /// The clock when an arming test's dialog is first shown, in seconds.
    const T0: f64 = 10.0;

    /// A key event: `key` pressed or released, a repeat or not.
    fn key(key: Key, pressed: bool, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A press and release of `key` in one frame.
    fn tap(k: Key) -> Vec<egui::Event> {
        vec![key(k, true, false), key(k, false, false)]
    }

    /// The primary button pressed or released at `pos`, the pointer there.
    fn primary(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// One frame of the open dialog (the real `dialogs`) at `time` with
    /// `events`.
    fn dialog_at(app: &mut ClientApp, time: f64, events: Vec<egui::Event>) -> egui::FullOutput {
        app.frame_in(super::super::test_support::AREA, time, events, |app, _| {
            app.dialogs();
        })
    }

    /// The widget holding egui's keyboard focus, if any.
    fn focus(app: &ClientApp) -> Option<egui::Id> {
        app.ctx.memory(egui::Memory::focused)
    }

    /// The consent dialog's Add answer.
    fn add() -> ClientMsg {
        ClientMsg::Consent {
            adapter: "claude-code".into(),
            choice: jetty_protocol::ConsentChoice::Add,
        }
    }

    /// The alpha of the color the label `text` was drawn in (a disabled
    /// widget is drawn faded).
    fn alpha(out: &egui::FullOutput, text: &str) -> u8 {
        super::super::test_support::shapes(out)
            .into_iter()
            .find_map(|s| match s {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t.fallback_color.a()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text:?} is drawn"))
    }

    #[test]
    fn tab_then_space_inside_the_arming_time_answers_nothing() {
        // Built as in the test above, and as the server's request opens it.
        for arrives in [false, true] {
            let mut app = ClientApp::for_test();
            if arrives {
                app.deliver(consent_request("claude-code"));
            } else {
                let d = Dialog::Consent(ConsentDialog::new(consent_view("claude-code")));
                assert!(app.open_dialog(d));
            }
            for t in [0.0, 0.1, 0.2] {
                dialog_at(&mut app, T0 + t, Vec::new());
            }
            dialog_at(&mut app, T0 + 0.3, press(Key::Tab));
            assert_eq!(focus(&app), None, "{arrives}: Tab focused nothing");
            dialog_at(&mut app, T0 + 0.4, press(Key::Space));
            assert_eq!(app.take_sent(), Vec::new(), "{arrives}");
            assert_eq!(asking(&app), Some("claude-code"), "{arrives}: still open");
        }
    }

    /// One frame in the window's order for what this test models: the
    /// dialogs, then the repo toast (as `app.rs` draws them).
    fn dialog_and_toast_at(
        app: &mut ClientApp,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        app.frame_in(super::super::test_support::AREA, time, events, |app, _| {
            app.dialogs();
            app.draw_toast();
        })
    }

    #[test]
    fn the_repo_toast_takes_no_focus_while_a_dialog_is_open() {
        let mut app = ClientApp::for_test();
        app.settings.workspaces.auto_per_repo = true;
        app.offer_repo_move(jetty_protocol::TerminalId::from(1), "jetty".into());
        assert!(app.toasts.visible(std::time::Instant::now()).is_some());
        app.deliver(consent_request("claude-code"));
        // Models chrome-less dialogs then toast; the toast stays up (8 s of
        // real time) while the test's clock is explicit.
        for t in [0.0, 0.1, 0.2] {
            dialog_and_toast_at(&mut app, T0 + t, Vec::new());
        }
        // Inside the arming time: Tab then Space answers nothing anywhere.
        dialog_and_toast_at(&mut app, T0 + 0.3, press(Key::Tab));
        assert_eq!(focus(&app), None, "Tab focused nothing while unarmed");
        dialog_and_toast_at(&mut app, T0 + 0.4, press(Key::Space));
        assert_eq!(app.take_sent(), Vec::new(), "nothing pressed while unarmed");
        assert!(app.toasts.visible(std::time::Instant::now()).is_some());
        assert_eq!(asking(&app), Some("claude-code"), "still open");
        // Armed: Tab reaches the dialog's buttons, not the toast's.
        for t in [0.5, 0.6] {
            dialog_and_toast_at(&mut app, T0 + t, Vec::new());
        }
        dialog_and_toast_at(&mut app, T0 + 0.7, press(Key::Tab));
        dialog_and_toast_at(&mut app, T0 + 0.8, press(Key::Space));
        assert_eq!(
            app.take_sent(),
            vec![not_now("claude-code")],
            "Tab reached the dialog"
        );
        assert!(app.toasts.visible(std::time::Instant::now()).is_some());
        // Closed: the toast takes Tab focus again.
        assert!(!app.dialog.is_open());
        dialog_and_toast_at(&mut app, T0 + 0.9, Vec::new());
        dialog_and_toast_at(&mut app, T0 + 1.0, press(Key::Tab));
        assert!(focus(&app).is_some(), "the toast's button takes Tab again");
    }

    #[test]
    fn an_armed_consent_dialog_takes_tab_then_space() {
        let mut app = ClientApp::for_test();
        app.deliver(consent_request("claude-code"));
        // The repaint the dialog asks for at its arming time comes at 0.5.
        for t in [0.0, 0.1, 0.2, 0.5] {
            dialog_at(&mut app, T0 + t, Vec::new());
        }
        // The first Tab lands on Not now, the safe answer; the next on Never,
        // the one after goes round to Add.
        dialog_at(&mut app, T0 + 0.6, press(Key::Tab));
        dialog_at(&mut app, T0 + 0.7, press(Key::Space));
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
        assert!(!app.dialog.is_open(), "closed");
        let mut app = ClientApp::for_test();
        app.deliver(consent_request("claude-code"));
        for t in [0.0, 0.1, 0.2, 0.5] {
            dialog_at(&mut app, T0 + t, Vec::new());
        }
        for t in [0.6, 0.7, 0.8] {
            dialog_at(&mut app, T0 + t, press(Key::Tab));
        }
        dialog_at(&mut app, T0 + 0.9, press(Key::Space));
        assert_eq!(app.take_sent(), vec![add()]);
    }

    #[test]
    fn escape_in_the_arrival_frame_is_not_not_now() {
        // Held into the dialog, or pressed and released in its first frame;
        // the dialog opened by the request, or by the queue it waited in.
        for held in [true, false] {
            for queued in [false, true] {
                let name = format!("held {held}, queued {queued}");
                let mut app = ClientApp::for_test();
                app.set_conn_state(crate::ConnState::Ready);
                if queued {
                    assert!(app.open_dialog(Dialog::About));
                    app.deliver(consent_request("claude-code"));
                    app.close_dialog();
                    assert_eq!(asking(&app), None, "{name}: waits");
                } else {
                    app.deliver(consent_request("claude-code"));
                }
                let escape = if held {
                    press(Key::Escape)
                } else {
                    tap(Key::Escape)
                };
                dialog_at(&mut app, T0, escape);
                assert_eq!(app.take_sent(), Vec::new(), "{name}");
                assert_eq!(asking(&app), Some("claude-code"), "{name}: still open");
                // Released, then armed: Escape is Not now again.
                dialog_at(&mut app, T0 + 0.1, vec![key(Key::Escape, false, false)]);
                dialog_at(&mut app, T0 + 0.5, Vec::new());
                dialog_at(&mut app, T0 + 0.6, tap(Key::Escape));
                assert_eq!(app.take_sent(), vec![not_now("claude-code")], "{name}");
                assert!(!app.dialog.is_open(), "{name}: closed");
            }
        }
    }

    #[test]
    fn a_key_held_since_before_the_dialog_keeps_it_unarmed() {
        let mut app = ClientApp::for_test();
        // Tab goes down before the request arrives.
        dialog_at(&mut app, T0 - 0.1, vec![key(Key::Tab, true, false)]);
        app.deliver(consent_request("claude-code"));
        dialog_at(&mut app, T0, Vec::new());
        // It repeats past the arming time; Space after it answers nothing.
        for t in [0.5, 0.6, 0.7, 0.8] {
            dialog_at(&mut app, T0 + t, vec![key(Key::Tab, true, true)]);
        }
        assert_eq!(focus(&app), None, "the repeats focused nothing");
        dialog_at(&mut app, T0 + 0.9, tap(Key::Space));
        dialog_at(&mut app, T0 + 0.95, tap(Key::Escape));
        assert_eq!(app.take_sent(), Vec::new());
        assert_eq!(asking(&app), Some("claude-code"), "still open");
        // Released after a last repeat: the frame that sees it arms the
        // dialog but takes nothing (the repeat focuses no button for the
        // Space after it); then the dialog takes Tab and Space.
        let last = vec![key(Key::Tab, true, true), key(Key::Tab, false, false)];
        dialog_at(&mut app, T0 + 1.0, last);
        assert_eq!(focus(&app), None, "the last repeat focused nothing");
        dialog_at(&mut app, T0 + 1.05, tap(Key::Space));
        assert_eq!(app.take_sent(), Vec::new(), "armed by the release frame");
        dialog_at(&mut app, T0 + 1.1, tap(Key::Tab));
        dialog_at(&mut app, T0 + 1.2, tap(Key::Space));
        assert_eq!(
            app.take_sent(),
            vec![not_now("claude-code")],
            "the safe button"
        );
    }

    #[test]
    fn a_held_key_holds_off_arming_for_two_seconds_at_most() {
        // egui keeps a key pressed as `1` and released under Shift as `!`
        // down until the window loses focus: its release never reads.
        let mut app = ClientApp::for_test();
        app.set_conn_state(crate::ConnState::Ready);
        dialog_at(&mut app, T0 - 0.1, vec![key(Key::Num1, true, false)]);
        app.deliver(consent_request("claude-code"));
        for t in [0.0, 0.5, 1.0, 1.5] {
            dialog_at(&mut app, T0 + t, Vec::new());
        }
        dialog_at(&mut app, T0 + 1.9, tap(Key::Escape));
        assert_eq!(app.take_sent(), Vec::new(), "held, inside two seconds");
        dialog_at(&mut app, T0 + 2.0, Vec::new());
        dialog_at(&mut app, T0 + 2.1, tap(Key::Escape));
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
    }

    #[test]
    fn a_pointer_button_held_since_before_the_dialog_keeps_it_unarmed() {
        let mut app = ClientApp::for_test();
        app.set_conn_state(crate::ConnState::Ready);
        // Pressed on the terminal area before the request arrives.
        dialog_at(&mut app, T0 - 0.1, primary(egui::pos2(5.0, 5.0), true));
        app.deliver(consent_request("claude-code"));
        dialog_at(&mut app, T0, Vec::new());
        dialog_at(&mut app, T0 + 0.1, Vec::new());
        let out = dialog_at(&mut app, T0 + 0.2, Vec::new());
        let on_add = super::super::test_support::button(&out, "Add").center();
        dialog_at(&mut app, T0 + 0.3, vec![egui::Event::PointerMoved(on_add)]);
        dialog_at(&mut app, T0 + 0.5, Vec::new());
        // Still held past the arming time: Escape answers nothing.
        dialog_at(&mut app, T0 + 1.0, tap(Key::Escape));
        // Released on Add: no click.
        dialog_at(&mut app, T0 + 1.1, primary(on_add, false));
        dialog_at(&mut app, T0 + 1.2, Vec::new());
        assert_eq!(app.take_sent(), Vec::new());
        assert_eq!(asking(&app), Some("claude-code"), "still open");
        // Armed once released: a click on Add is Add.
        dialog_at(&mut app, T0 + 1.3, primary(on_add, true));
        dialog_at(&mut app, T0 + 1.4, primary(on_add, false));
        assert_eq!(app.take_sent(), vec![add()]);
    }

    #[test]
    fn losing_window_focus_lets_a_dialog_held_by_a_button_arm() {
        // egui clears the keys down when the window loses focus, but not
        // the pointer buttons: the button stops holding the dialog anyway.
        let mut app = ClientApp::for_test();
        app.set_conn_state(crate::ConnState::Ready);
        dialog_at(&mut app, T0 - 0.1, primary(egui::pos2(5.0, 5.0), true));
        app.deliver(consent_request("claude-code"));
        dialog_at(&mut app, T0, Vec::new());
        dialog_at(&mut app, T0 + 0.3, vec![egui::Event::WindowFocused(false)]);
        dialog_at(&mut app, T0 + 0.4, vec![egui::Event::WindowFocused(true)]);
        assert!(
            app.ctx.input(|i| i.pointer.primary_down()),
            "egui still reads the button down"
        );
        dialog_at(&mut app, T0 + 0.5, Vec::new());
        dialog_at(&mut app, T0 + 0.6, tap(Key::Escape));
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
    }

    #[test]
    fn a_press_and_release_inside_the_arming_time_answers_nothing() {
        let mut app = ClientApp::for_test();
        app.set_conn_state(crate::ConnState::Ready);
        app.deliver(consent_request("claude-code"));
        dialog_at(&mut app, T0, Vec::new());
        dialog_at(&mut app, T0 + 0.1, Vec::new());
        let out = dialog_at(&mut app, T0 + 0.2, Vec::new());
        let on_add = super::super::test_support::button(&out, "Add").center();
        dialog_at(&mut app, T0 + 0.25, primary(on_add, true));
        dialog_at(&mut app, T0 + 0.3, primary(on_add, false));
        dialog_at(&mut app, T0 + 0.35, tap(Key::Tab));
        dialog_at(&mut app, T0 + 0.4, tap(Key::Space));
        dialog_at(&mut app, T0 + 0.42, tap(Key::Enter));
        dialog_at(&mut app, T0 + 0.45, tap(Key::Escape));
        assert_eq!(app.take_sent(), Vec::new());
        assert_eq!(asking(&app), Some("claude-code"), "still open");
        assert_eq!(focus(&app), None);
        // Nothing was held when it opened: armed at 0.5.
        dialog_at(&mut app, T0 + 0.5, Vec::new());
        dialog_at(&mut app, T0 + 0.6, tap(Key::Escape));
        assert_eq!(app.take_sent(), vec![not_now("claude-code")]);
    }

    #[test]
    fn a_dialog_the_user_opened_is_armed_at_once() {
        let cases = [
            (
                "Confirm",
                Dialog::Confirm {
                    text: "Detach?".into(),
                    ok: "Detach",
                    then: Confirmed::Send(vec![ClientMsg::Detach]),
                },
                Vec::new(),
            ),
            (
                "Re-run",
                rerun_dialog(&closed(4, Some("make")), "make", None, None),
                vec![rerun_choice(SessionId::from(4), false, None)],
            ),
        ];
        // Tab then Space at once, on the safe button: Cancel, Just Reopen.
        for (name, d, picked) in cases {
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(d));
            dialog_at(&mut app, T0, Vec::new());
            dialog_at(&mut app, T0 + 0.01, tap(Key::Tab));
            dialog_at(&mut app, T0 + 0.02, tap(Key::Space));
            assert_eq!(app.take_sent(), picked, "{name}");
            assert!(!app.dialog.is_open(), "{name}: closed");
        }
        // Escape in its first frame closes it.
        let mut app = ClientApp::for_test();
        assert!(app.open_dialog(quit_all_dialog()));
        dialog_at(&mut app, T0, tap(Key::Escape));
        assert!(!app.dialog.is_open(), "Escape closed it");
    }

    #[test]
    fn an_unarmed_dialog_asks_for_a_repaint_at_its_arming_time() {
        let delay =
            |out: &egui::FullOutput| out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        let mut app = ClientApp::for_test();
        app.deliver(consent_request("claude-code"));
        // The first frames size and centre the dialog.
        for t in [0.0, 0.05, 0.1, 0.15, 0.2] {
            dialog_at(&mut app, T0 + t, Vec::new());
        }
        let out = dialog_at(&mut app, T0 + 0.25, Vec::new());
        let d = delay(&out).as_secs_f64();
        assert!((d - 0.25).abs() < 1e-3, "{d}");
        // The frame that arms it draws again at once, with the buttons on.
        let out = dialog_at(&mut app, T0 + 0.5, Vec::new());
        assert_eq!(delay(&out), std::time::Duration::ZERO);

        // A key held since before it: asked again at the two-second bound.
        let mut app = ClientApp::for_test();
        dialog_at(&mut app, T0 - 0.1, vec![key(Key::Num1, true, false)]);
        app.deliver(consent_request("claude-code"));
        for t in [0.0, 0.05, 0.1, 0.15, 0.2] {
            dialog_at(&mut app, T0 + t, Vec::new());
        }
        let out = dialog_at(&mut app, T0 + 0.5, Vec::new());
        let d = delay(&out).as_secs_f64();
        assert!((d - 1.5).abs() < 1e-3, "{d}");
    }

    #[test]
    fn an_unarmed_dialog_draws_its_buttons_disabled() {
        let mut app = ClientApp::for_test();
        app.deliver(consent_request("claude-code"));
        dialog_at(&mut app, T0, Vec::new());
        dialog_at(&mut app, T0 + 0.1, Vec::new());
        let out = dialog_at(&mut app, T0 + 0.2, Vec::new());
        for label in ["Add", "Not now", "Never"] {
            assert!(alpha(&out, label) < 255, "{label}: faded");
        }
        dialog_at(&mut app, T0 + 0.5, Vec::new());
        let out = dialog_at(&mut app, T0 + 0.6, Vec::new());
        for label in ["Add", "Not now", "Never"] {
            assert_eq!(alpha(&out, label), 255, "{label}: on");
        }
    }

    #[test]
    fn keys_typed_around_an_unarmed_dialog_reach_no_terminal() {
        use super::super::test_support::{split, term};
        // The window's order: the request in `logic`, then the keys, then
        // the dialogs.
        let frame = |app: &mut ClientApp, t: f64, events: Vec<egui::Event>| {
            app.frame_in(super::super::test_support::AREA, t, events, |app, ui| {
                app.handle_keys();
                app.hold_keyboard_focus(ui, super::super::test_support::AREA);
                app.dialogs();
            });
        };
        let typed = |c: &str| {
            let k = match c {
                "a" => Key::A,
                _ => Key::Space,
            };
            vec![
                key(k, true, false),
                egui::Event::Text(c.into()),
                key(k, false, false),
            ]
        };
        let mut app = ClientApp::for_test();
        app.show(split(jetty_protocol::SplitDir::Right, term(1), term(2)));
        app.add_term(term(1), super::super::test_support::term_view(80, 24, 0, 0));
        app.focused = Some(term(1));
        frame(&mut app, T0 - 0.2, Vec::new());
        // The control: with no dialog, a typed key reaches terminal 1.
        frame(&mut app, T0 - 0.1, typed("a"));
        assert!(
            app.take_sent()
                .iter()
                .any(|m| matches!(m, ClientMsg::Key { term: t, .. } if *t == term(1))),
            "typed into terminal 1"
        );
        assert_eq!(
            focus(&app),
            Some(super::super::view::terminal_focus_id()),
            "the control: the terminal area holds the focus"
        );
        app.deliver(consent_request("claude-code"));
        frame(&mut app, T0, typed("a"));
        assert_eq!(focus(&app), None, "taken in the dialog's first frame");
        frame(&mut app, T0 + 0.1, tap(Key::Tab));
        frame(&mut app, T0 + 0.2, typed(" "));
        frame(&mut app, T0 + 0.3, tap(Key::Enter));
        frame(&mut app, T0 + 0.4, tap(Key::Escape));
        assert_eq!(app.take_sent(), Vec::new());
        assert_eq!(asking(&app), Some("claude-code"), "still open");
        assert_eq!(focus(&app), None, "no widget took it since");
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

    /// `key` pressed with `modifiers` held.
    fn press_with(key: Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    }

    #[test]
    fn tab_reaches_the_rename_buttons() {
        use super::super::test_support::AREA;
        let rename_tab = |tab, title: &str| ClientMsg::RenameTab {
            tab,
            title: Some(title.into()),
        };
        let tab = jetty_protocol::TabId::from(7);
        let open = |d: Dialog| {
            let mut app = ClientApp::for_test();
            assert!(app.open_dialog(d));
            app.show_dialog(AREA, 3, Vec::new());
            app
        };
        let tab_dialog = || Dialog::Rename {
            tab,
            text: "logs".into(),
        };

        // Tab leaves the field for Rename; a frame later the field does not
        // take the focus back, and Enter on Rename sends one message.
        // A typed character tells the field from the button: it only
        // reaches the field.
        let typed = || vec![egui::Event::Text("x".into())];
        let mut app = open(tab_dialog());
        app.show_dialog(AREA, 1, press(Key::Tab));
        app.show_dialog(AREA, 2, Vec::new());
        app.show_dialog(AREA, 1, typed());
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), vec![rename_tab(tab, "logs")]);
        assert!(!app.dialog.is_open());

        // Tab twice reaches Cancel, which closes without a message.
        let mut app = open(tab_dialog());
        for _ in 0..2 {
            app.show_dialog(AREA, 2, press(Key::Tab));
        }
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), Vec::new());
        assert!(!app.dialog.is_open());

        // Shift+Tab goes back to the field, where Enter still confirms.
        let mut app = open(tab_dialog());
        app.show_dialog(AREA, 2, press(Key::Tab));
        app.show_dialog(AREA, 2, press_with(Key::Tab, egui::Modifiers::SHIFT));
        app.show_dialog(AREA, 2, Vec::new());
        app.show_dialog(AREA, 1, typed());
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), vec![rename_tab(tab, "logsx")]);

        // The workspace rename too.
        let workspace = jetty_protocol::WorkspaceId::from(3);
        let mut app = open(Dialog::RenameWorkspace {
            workspace,
            current: "old".into(),
            text: "new".into(),
        });
        app.show_dialog(AREA, 2, press(Key::Tab));
        app.show_dialog(AREA, 1, enter());
        assert_eq!(
            app.take_sent(),
            rename_message(workspace, "old", "new")
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert!(!app.dialog.is_open());

        // Tab twice reaches its Cancel too.
        let mut app = open(Dialog::RenameWorkspace {
            workspace,
            current: "old".into(),
            text: "new".into(),
        });
        for _ in 0..2 {
            app.show_dialog(AREA, 2, press(Key::Tab));
        }
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), Vec::new());
        assert!(!app.dialog.is_open());
    }

    /// New Workspace asks for a name first: Create (or Enter) starts the
    /// workspace with it, a blank name leaves the server to generate one,
    /// and Cancel (or Escape) starts nothing.
    #[test]
    fn new_workspace_asks_for_a_name_first() {
        use super::super::test_support::AREA;
        use crate::menus::Command;
        use jetty_config::WindowMode;
        use jetty_protocol::AttachTo;
        let typed = |t: &str| vec![egui::Event::Text(t.into())];
        let asked = |mode: WindowMode| {
            let mut app = with_workspace();
            app.settings.workspaces.window_mode = mode;
            app.focused = Some(super::super::test_support::term(1));
            app.run(Command::NewWorkspace);
            assert!(
                matches!(app.dialog.as_ref(), Some(Dialog::NewWorkspace { .. })),
                "{mode:?}: the dialog opens"
            );
            assert_eq!(app.take_sent(), vec![], "{mode:?}: nothing yet");
            app.show_dialog(AREA, 3, Vec::new());
            app
        };
        let switch = |name: Option<&str>, app: &ClientApp| ClientMsg::SwitchWorkspace {
            to: AttachTo::NewWorkspace {
                cwd_from: Some(super::super::test_support::term(1)),
                name: name.map(str::to_owned),
            },
            launch: app.profiles.default_launch(&app.settings),
        };

        // Switcher mode: Enter in the field creates it here, named.
        let mut app = asked(WindowMode::Switcher);
        app.show_dialog(AREA, 1, typed(" release prep "));
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), vec![switch(Some("release prep"), &app)]);
        assert!(!app.dialog.is_open());

        // Left empty: a generated name.
        let mut app = asked(WindowMode::Single);
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), vec![switch(None, &app)]);

        // Escape starts nothing.
        let mut app = asked(WindowMode::Switcher);
        app.show_dialog(AREA, 1, typed("docs"));
        app.show_dialog(AREA, 1, press(Key::Escape));
        assert!(!app.dialog.is_open());
        assert_eq!(app.take_sent(), vec![]);
        assert!(app.windows.next_launch_for_test(Some("t".into())).is_none());

        // Window mode: a window opens on it, named.
        let mut app = asked(WindowMode::Window);
        app.show_dialog(AREA, 1, typed("docs"));
        app.show_dialog(AREA, 1, enter());
        assert_eq!(app.take_sent(), vec![]);
        let launch = app
            .windows
            .next_launch_for_test(Some("t".into()))
            .expect("a window");
        assert_eq!(
            launch.target,
            crate::WindowTarget::NewWorkspace {
                cwd_from: app.key_target(),
                profile: None,
                name: Some("docs".into()),
            }
        );

        // A window with no workspace asks too, then attaches it in place.
        let mut app = ClientApp::for_test();
        app.empty = super::super::empty_window::EmptyWindow::new(&AttachTo::Overview);
        app.run(Command::NewWorkspace);
        assert!(matches!(
            app.dialog.as_ref(),
            Some(Dialog::NewWorkspace { .. })
        ));
        app.show_dialog(AREA, 3, Vec::new());
        app.show_dialog(AREA, 1, typed("docs"));
        app.show_dialog(AREA, 1, enter());
        let sent = app.take_sent();
        assert!(
            matches!(
                sent.as_slice(),
                [ClientMsg::SwitchWorkspace {
                    to: AttachTo::NewWorkspace { cwd_from: None, name: Some(n) },
                    launch: Some(_),
                }] if n == "docs"
            ),
            "{sent:?}"
        );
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

    /// The ways the user opens a name dialog (renaming, naming a new
    /// workspace), by name, with the dialog each opens.
    fn name_openers() -> [(&'static str, Opener, Opened); 3] {
        use crate::menus::Command;
        [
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
                "New Workspace",
                |a| a.run(Command::NewWorkspace),
                |d| matches!(d, Dialog::NewWorkspace { .. }),
            ),
        ]
    }

    /// Every way the user opens a dialog, by name, with the dialog it opens.
    fn openers() -> impl Iterator<Item = (&'static str, Opener, Opened)> {
        use crate::menus::Command;
        let all: [(&'static str, Opener, Opened); 10] = [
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
        ];
        all.into_iter().chain(name_openers())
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

    /// A dialog's name, a way to build it, and the events that carry out
    /// its choice.
    type Answered = (&'static str, fn() -> Dialog, Vec<Vec<egui::Event>>);

    #[test]
    fn a_carried_out_choice_closes_the_dialog_answered() {
        // A duty added later to `close_dialog` for one of these kinds must
        // not run when the dialog's own choice was carried out; Escape is
        // the control, closing each one unanswered.
        use super::super::test_support::AREA;
        // The first Tab lands on the safe button: Cancel for a confirmation
        // (a second Tab reaches its OK), Just Reopen for Re-run (an answer).
        let tab_tab_space = || vec![press(Key::Tab), press(Key::Tab), press(Key::Space)];
        let tab_space = || vec![press(Key::Tab), press(Key::Space)];
        let field_enter = || vec![Vec::new(), enter()];
        let cases: [Answered; 4] = [
            (
                "Confirm",
                || Dialog::Confirm {
                    text: "Detach?".into(),
                    ok: "Detach",
                    then: Confirmed::Send(vec![ClientMsg::Detach]),
                },
                tab_tab_space(),
            ),
            (
                "Re-run",
                || rerun_dialog(&closed(4, Some("make")), "make", None, None),
                tab_space(),
            ),
            (
                "Rename",
                || Dialog::Rename {
                    tab: jetty_protocol::TabId::from(7),
                    text: "logs".into(),
                },
                field_enter(),
            ),
            (
                "Rename workspace",
                || Dialog::RenameWorkspace {
                    workspace: jetty_protocol::WorkspaceId::from(3),
                    current: "old".into(),
                    text: "new".into(),
                },
                field_enter(),
            ),
        ];
        for (name, dialog, answer) in cases {
            for escape in [false, true] {
                let mut app = ClientApp::for_test();
                assert!(app.open_dialog(dialog()), "{name}");
                app.show_dialog(AREA, 3, Vec::new());
                let events = if escape {
                    vec![press(Key::Escape)]
                } else {
                    answer.clone()
                };
                for e in events {
                    app.show_dialog(AREA, 1, e);
                }
                assert!(!app.dialog.is_open(), "{name} {escape}: closed");
                assert_eq!(app.take_sent().is_empty(), escape, "{name} {escape}");
                assert_eq!(
                    app.recorded.unanswered_closes,
                    usize::from(escape),
                    "{name} {escape}"
                );
            }
        }
        // The palette's Run too.
        let mut app = with_workspace();
        app.run(crate::menus::Command::OpenPalette);
        let Some(Dialog::Palette(p)) = app.dialog.as_mut() else {
            panic!("the palette is open");
        };
        p.set_query("open settings");
        app.show_dialog(AREA, 1, enter());
        assert!(matches!(app.dialog.as_ref(), Some(Dialog::Settings(_))));
        assert_eq!(app.recorded.unanswered_closes, 0, "palette");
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
        // A request for the adapter already asked about is dropped. (The
        // first of these frames arms the dialog; Escape comes in the next.)
        app.deliver(consent_request("claude-code"));
        app.show_dialog(area, 2, press(Key::Escape));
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
