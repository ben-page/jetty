//! Menu, tab-bar and palette commands: launching profiles, closing panes and
//! tabs (asking first when a program is running), Reopen, copying and
//! selecting all, and opening the command palette.

use jetty_protocol::{
    ClientMsg, LaunchPlace, LayoutNode, Pos, SessionId, SpanKind, SplitDir, TabId, TabView,
    TerminalId, WorkspaceView,
};

use super::dialogs::{
    Reopen, missing_profile_notice, quit_all_dialog, reopen_request, rerun_choice, rerun_dialog,
};
use super::empty_window::attach_new_profile;
use super::{ClientApp, Confirmed, CopyTarget, Dialog};
use crate::menus::Command;
use crate::palette::{ActionSource, Palette, PaletteContext, PaletteSource};
use crate::profiles::{launch_spec, reopen_launch, split_launch};
use crate::selection::{SelKind, Selection};

// A loaded `[selection] word_chars` always fits a `Span` request.
const _: () = assert!(jetty_config::MAX_WORD_CHARS_BYTES <= jetty_protocol::MAX_WORD_CHARS);

impl ClientApp {
    /// Carries out a command from a menu, the tab bar or a shortcut.
    pub(super) fn run(&mut self, cmd: Command) {
        if !self.has_workspace()
            && let Some(index) = attach_new_profile(&cmd, self.settings.default_profile_index())
        {
            // No workspace here: a new one attaches in place.
            self.attach_new_here(index, None);
            return;
        }
        // With `new_terminal = "window"` this opens a window instead.
        if matches!(cmd, Command::NewTab | Command::NewTabWith(_)) && self.new_terminal(&cmd) {
            return;
        }
        match cmd {
            Command::NewTab
            | Command::NewTabWith(_)
            | Command::NewWindow
            | Command::Split(..)
            | Command::SplitWith(..) => {
                if let Some(l) = launch_of(cmd, self.key_target()) {
                    self.start(l);
                }
            }
            Command::CloseTerminal(term) => self.close_terminal(term),
            Command::OpenOverview => self.toggle_overview(),
            Command::CloseWindow => {
                self.detached = true;
                self.send(ClientMsg::Detach);
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // Always asks: it sits next to Close Window in the File menu and
            // ends detached workspaces too.
            Command::QuitAll => {
                self.open_dialog(quit_all_dialog());
            }
            Command::OpenPalette => self.open_palette(),
            Command::OpenSettings => self.open_settings(),
            Command::ToggleScratch => self.send(ClientMsg::ToggleScratch),
            Command::PromoteScratch => self.promote_scratch(),
            Command::PromotePane(term) => self.promote_pane(term),
            Command::MoveTabToNewWindow(i) => self.move_tab_to_new_window(i),
            Command::ResizeMode => self.toggle_resize_mode(),
            Command::Resize(dir) => self.nudge_pane(dir, 1),
            Command::ShowShortcuts => self.show_shortcuts(),
            Command::OpenUserGuides => self.open_user_guides(),
            Command::ShowAbout => {
                self.open_dialog(Dialog::About);
            }
            Command::Copy => self.copy(),
            Command::Paste(term) => {
                self.pending_paste = Some(term);
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Command::SelectAll(term) => self.select_all(term),
            Command::Find(term) => self.open_search(term),
            Command::SelectMode(term) => self.enter_select_mode(term),
            Command::FontBigger => self.set_font_px(self.font_px + 1.0),
            Command::FontSmaller => self.set_font_px(self.font_px - 1.0),
            Command::FontReset => self.reset_font_px(),
            Command::SaveFontSize => self.save_font_size(),
            Command::SetTabStyle(style) => self.set_tab_style(style),
            Command::SetTabPosition(position) => self.set_tab_position(position),
            Command::ReopenClosed(session) => self.reopen(session),
            Command::SelectTab(i) => self.send(ClientMsg::SelectTab {
                index: wire_index(i),
            }),
            Command::MoveTab { from, to } => self.send(ClientMsg::MoveTab {
                from: wire_index(from),
                to: wire_index(to),
            }),
            Command::CloseTab(i) => self.close_tabs(
                |j| j == i,
                "A program is still running in this tab. Close it?",
            ),
            Command::CloseOtherTabs(i) => self.close_tabs(
                |j| j != i,
                "A program is still running in another tab. Close the other tabs?",
            ),
            Command::NewWorkspace
            | Command::RenameWorkspace
            | Command::EndWorkspace(_)
            | Command::OpenWorkspace(_)
            | Command::MoveTabToWorkspace(..)
            | Command::MovePaneToWorkspace(..) => self.run_workspace_command(cmd),
            Command::ToggleActivityPanel(term) => self.toggle_activity_panel(term),
            Command::RenameTab(i) => {
                if let Some(tab) = self.ws.as_ref().and_then(|w| w.tabs.get(i)) {
                    let d = Dialog::Rename {
                        tab: tab.id,
                        text: tab.title.clone(),
                    };
                    self.open_dialog(d);
                }
            }
        }
    }

    /// Starts what a launch command asked for.
    fn start(&mut self, l: Launch) {
        match l {
            Launch::Terminal {
                profile,
                place,
                cwd_from,
            } => {
                let index = profile.unwrap_or_else(|| self.settings.default_profile_index());
                self.launch(index, cwd_from, place);
            }
            Launch::Split {
                term,
                dir,
                cwd_from,
            } => {
                let spec = split_launch(
                    &self.settings.profiles,
                    profile_of(self.ws.as_ref(), term),
                    self.settings.default_profile_index(),
                    cwd_from,
                    self.profiles.home.as_deref(),
                    self.settings.shell_integration.enabled,
                );
                let place = LaunchPlace::Split { term, dir };
                self.send(ClientMsg::Launch { spec, place });
            }
            // Commands run in `ui`, after this frame's `logic`: the next
            // frame asks for the activation token.
            Launch::Window { cwd_from } => self.new_window(cwd_from, None),
        }
    }

    /// Starts the profile at `index` at `place`; a `Current` folder is
    /// `cwd_from`'s. An index the settings no longer have does nothing.
    fn launch(&mut self, index: usize, cwd_from: Option<TerminalId>, place: LaunchPlace) {
        let Some(profile) = self.settings.profiles.get(index) else {
            return;
        };
        let spec = launch_spec(
            profile,
            cwd_from,
            self.profiles.home.as_deref(),
            self.settings.shell_integration.enabled,
        );
        self.send(ClientMsg::Launch { spec, place });
    }

    /// Reopens a recently closed session, asking first when it has a last
    /// command to run again.
    fn reopen(&mut self, session: SessionId) {
        let Some(s) = self.closed.iter().find(|s| s.id == session).cloned() else {
            // Gone from the list since the menu was drawn: the server says
            // so if it no longer has it.
            self.send(rerun_choice(session, false, None));
            return;
        };
        let (launch, missing) = match reopen_launch(
            &s,
            &self.settings.profiles,
            self.profiles.home.as_deref(),
            self.settings.shell_integration.enabled,
        ) {
            Ok(launch) => (launch, None),
            Err(name) => (None, Some(name)),
        };
        match reopen_request(&s, launch, missing) {
            Reopen::Ask {
                command,
                launch,
                missing,
            } => {
                self.open_dialog(rerun_dialog(&s, &command, launch, missing));
            }
            Reopen::Send { msg, missing } => {
                self.send(msg);
                if let Some(name) = missing {
                    self.show_notice(missing_profile_notice(&name));
                }
            }
        }
    }

    /// Closes the pane showing `term`, asking first if a terminal the close
    /// ends is busy.
    fn close_terminal(&mut self, term: TerminalId) {
        let ended = self.ws.as_ref().map_or_else(
            || Ended {
                terms: vec![term],
                scratch: None,
            },
            |ws| pane_close_ends(ws, term),
        );
        let msg = ClientMsg::CloseTerminal { term };
        match close_question(
            &ended,
            |t| self.is_busy(t),
            "A program is still running in this pane. Close it?",
        ) {
            Some(q) => self.confirm(q, vec![msg]),
            None => self.send(msg),
        }
    }

    /// Closes the tabs whose index passes `which`, asking first if a terminal
    /// the close ends is busy (the server reports every terminal of the
    /// workspace, the scratch terminal included).
    fn close_tabs(&mut self, which: impl Fn(usize) -> bool, question: &str) {
        let Some(ws) = &self.ws else { return };
        let ended = tabs_close_ends(ws, &which);
        let msgs: Vec<_> = ws
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| which(*i))
            .map(|(_, tab)| ClientMsg::CloseTab { tab: tab.id })
            .collect();
        match close_question(&ended, |t| self.is_busy(t), question) {
            Some(q) => self.confirm(q, msgs),
            None => {
                for m in msgs {
                    self.send(m);
                }
            }
        }
    }

    /// Whether the server last reported a program running in `term`.
    pub(super) fn is_busy(&self, term: TerminalId) -> bool {
        self.busy.get(&term).copied().unwrap_or(false)
    }

    fn confirm(&mut self, text: &str, then: Vec<ClientMsg>) {
        self.open_dialog(Dialog::Confirm {
            text: text.to_owned(),
            ok: "Close",
            then: Confirmed::Send(then),
        });
    }

    /// Asks the server for the selected text; it is copied when it arrives.
    /// The selection names positions, so output arriving meanwhile cannot
    /// shift it.
    pub(super) fn copy(&mut self) {
        let Some(sel) = self.selection.clone() else {
            return;
        };
        self.request_text(&sel, CopyTarget::Clipboard);
    }

    /// Queues `target` for the answer and asks the server for the text of
    /// `sel`. Every `SelectRange` goes through here: answers arrive once
    /// each, in order, and `SelectedText` pops the queue.
    pub(super) fn request_text(&mut self, sel: &Selection, target: CopyTarget) {
        if !self.terms.contains_key(&sel.term) {
            return;
        }
        let Some(v) = self.terms.get(&sel.term) else {
            return;
        };
        // No range starts before what the engine still holds: it answers
        // such a start with nothing.
        let range = sel.range_within(v.oldest);
        self.copy_targets.push_back(target);
        self.send(ClientMsg::SelectRange {
            term: sel.term,
            range,
            block: sel.is_block(),
        });
    }

    /// Asks the server for the word around `at` with the configured word
    /// characters (the loader caps them to fit the request);
    /// [`ClientApp::pending_span`] remembers which answer is wanted.
    pub(super) fn request_span(&mut self, term: TerminalId, at: Pos) {
        let request = self.next_request;
        self.next_request = request.wrapping_add(1);
        self.pending_span = Some((term, request));
        self.send(ClientMsg::Span {
            term,
            request,
            at,
            kind: SpanKind::Word,
            word_chars: self.settings.selection.word_chars.clone(),
        });
    }

    fn select_all(&mut self, term: TerminalId) {
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let Some(last) = v.row_starts.last() else {
            return;
        };
        self.pending_span = None;
        self.selection = Some(Selection {
            term,
            anchor: v.oldest,
            head: Pos::new(last.screen, last.line, u32::MAX),
            kind: SelKind::Line,
            word: None,
        });
        if let Some(sel) = self.selection.clone() {
            self.request_text(&sel, CopyTarget::Primary);
        }
    }

    /// Opens the command palette, listing the built-in actions then each
    /// registered source's entries. Built once per opening, and not while
    /// a dialog is open.
    fn open_palette(&mut self) {
        if self.dialog.is_open() {
            return;
        }
        let cx = PaletteContext {
            settings: &self.settings,
            bindings: &self.bindings,
            workspaces: &self.workspaces.switcher,
            active_tab: self
                .ws
                .as_ref()
                .and_then(|w| usize::try_from(w.active_tab).ok()),
            focused: self.focused,
            movable_pane: self
                .ws
                .as_ref()
                .zip(self.focused)
                .filter(|(w, t)| !super::workspaces::only_terminal(w, *t))
                .map(|(_, t)| t),
        };
        let mut entries = Vec::new();
        ActionSource.entries(&cx, &mut entries);
        for source in &self.palette_sources {
            source.entries(&cx, &mut entries);
        }
        self.open_dialog(Dialog::Palette(Palette::new(entries)));
    }
}

/// A tab index as the protocol carries it.
pub(super) fn wire_index(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX)
}

/// What a close ends on the server: the closed tabs' (or the pane's)
/// terminals, and the scratch terminal when the close leaves the workspace
/// with no tab (the server then ends the window and its scratch terminal).
#[derive(Debug, PartialEq)]
pub(super) struct Ended {
    /// The closed tabs' terminals, or the closed pane.
    pub terms: Vec<TerminalId>,
    /// The scratch terminal, if the close ends it too.
    pub scratch: Option<TerminalId>,
}

/// What closing the tabs whose index passes `which` ends.
pub(super) fn tabs_close_ends(ws: &WorkspaceView, which: &dyn Fn(usize) -> bool) -> Ended {
    let mut terms = Vec::new();
    let mut closed = 0;
    for (_, tab) in ws.tabs.iter().enumerate().filter(|(i, _)| which(*i)) {
        terms.extend(tab_terms(tab));
        closed += 1;
    }
    Ended {
        terms,
        scratch: scratch_if(ws, closed > 0 && closed == ws.tabs.len()),
    }
}

/// What closing the pane (or scratch terminal) `term` ends.
pub(super) fn pane_close_ends(ws: &WorkspaceView, term: TerminalId) -> Ended {
    let last_pane = match ws.tabs.as_slice() {
        [only] => tab_terms(only).eq([term]),
        _ => false,
    };
    Ended {
        terms: vec![term],
        scratch: scratch_if(ws, last_pane),
    }
}

/// The workspace's scratch terminal when `empties` (the close leaves no tab).
fn scratch_if(ws: &WorkspaceView, empties: bool) -> Option<TerminalId> {
    ws.scratch.as_ref().filter(|_| empties).map(|s| s.term)
}

/// Asked when a close would end a busy scratch terminal.
const SCRATCH_BUSY: &str =
    "A program is still running in the Scratch Terminal. Close the window's last tab and end it?";
/// Asked when both the closed terminals and the scratch terminal are busy.
const BOTH_BUSY: &str = "Programs are still running in this tab and in the Scratch Terminal. \
     Close the window's last tab and end them?";

/// The question a close asks before it runs, or `None` to close at once.
/// `own` asks about a busy terminal among `ended.terms`.
pub(super) fn close_question<'q>(
    ended: &Ended,
    busy: impl Fn(TerminalId) -> bool,
    own: &'q str,
) -> Option<&'q str> {
    let own_busy = ended.terms.iter().any(|&t| busy(t));
    match (own_busy, ended.scratch.is_some_and(&busy)) {
        (_, false) => own_busy.then_some(own),
        (false, true) => Some(SCRATCH_BUSY),
        (true, true) => Some(BOTH_BUSY),
    }
}

/// Shown when Move Tab to New Window is asked of a window's only tab (the
/// menus disable it; the shortcut and the palette reach it).
pub(super) const ONLY_ONE_TAB: &str = "This window has only one tab.";

/// What Move Tab to New Window does with the tab at an index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MoveTabOutcome {
    /// Ask the server to move this tab.
    Move(TabId),
    /// The window has only this tab: say so.
    OnlyTab,
    /// No tab at that index.
    Nothing,
}

/// What Move Tab to New Window does with tab `i` of `ws`.
pub(super) fn move_tab_outcome(ws: &WorkspaceView, i: usize) -> MoveTabOutcome {
    match ws.tabs.get(i) {
        None => MoveTabOutcome::Nothing,
        Some(_) if ws.tabs.len() < 2 => MoveTabOutcome::OnlyTab,
        Some(tab) => MoveTabOutcome::Move(tab.id),
    }
}

/// What a launch command starts.
#[derive(Clone, Debug, PartialEq)]
enum Launch {
    /// The profile at `profile` (`None`: the default) at `place`; a
    /// `Current` folder is `cwd_from`'s.
    Terminal {
        profile: Option<usize>,
        place: LaunchPlace,
        cwd_from: Option<TerminalId>,
    },
    /// A split of `term` that starts what [`split_launch`] picks for its
    /// profile, in `cwd_from`'s folder.
    Split {
        term: TerminalId,
        dir: SplitDir,
        cwd_from: Option<TerminalId>,
    },
    /// A window on a new workspace whose tab starts in `cwd_from`'s folder.
    Window { cwd_from: Option<TerminalId> },
}

/// The name of the profile terminal `t` of `ws` was launched from, if any.
fn profile_of(ws: Option<&WorkspaceView>, t: TerminalId) -> Option<&str> {
    ws?.terminals
        .iter()
        .find(|v| v.id == t)
        .and_then(|v| v.profile.as_deref())
}

/// The launch `cmd` starts (`None` for a command that launches nothing).
/// Its folder is the keyboard's terminal's, `keys`: the scratch terminal's
/// while it has the keyboard. A split still goes beside the pane the
/// command names.
fn launch_of(cmd: Command, keys: Option<TerminalId>) -> Option<Launch> {
    let terminal = |profile, place| Launch::Terminal {
        profile,
        place,
        cwd_from: keys,
    };
    match cmd {
        Command::NewTab => Some(terminal(None, LaunchPlace::NewTab)),
        Command::NewTabWith(i) => Some(terminal(Some(i), LaunchPlace::NewTab)),
        Command::Split(term, dir) => Some(Launch::Split {
            term,
            dir,
            cwd_from: keys,
        }),
        Command::SplitWith(term, dir, i) => {
            Some(terminal(Some(i), LaunchPlace::Split { term, dir }))
        }
        Command::NewWindow => Some(Launch::Window { cwd_from: keys }),
        _ => None,
    }
}

/// Whether some tab of `ws` shows terminal `t`.
pub(super) fn shows_in_tab(ws: &WorkspaceView, t: TerminalId) -> bool {
    ws.tabs.iter().any(|tab| tab_terms(tab).any(|x| x == t))
}

/// The terminal ids of a tab.
pub(super) fn tab_terms(tab: &TabView) -> impl Iterator<Item = TerminalId> + '_ {
    tab.layout.nodes.iter().filter_map(|n| match n {
        LayoutNode::Leaf(t) => Some(*t),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::Action;
    use jetty_protocol::{Pos, PosRange, ScratchView, ScreenView};

    use super::super::test_support::{split, with_scratch};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// A workspace whose tabs hold these terminals (two terminals split),
    /// with scratch terminal 99.
    fn ws(tabs: &[&[u64]]) -> WorkspaceView {
        let mut ws = WorkspaceView::default();
        for terms in tabs {
            let mut tab = TabView::default();
            if let [a, b] = terms {
                tab.layout.nodes.push(LayoutNode::Split {
                    dir: SplitDir::Right,
                    ratio: 0.5,
                });
                tab.layout.nodes.push(LayoutNode::Leaf(t(*a)));
                tab.layout.nodes.push(LayoutNode::Leaf(t(*b)));
            } else {
                tab.layout.nodes.push(LayoutNode::Leaf(t(terms[0])));
            }
            ws.tabs.push(tab);
        }
        let mut scratch = ScratchView::default();
        scratch.term = t(99);
        ws.scratch = Some(scratch);
        ws
    }

    /// The `SelectRange` ranges among `sent`.
    fn ranges(sent: Vec<ClientMsg>) -> Vec<PosRange> {
        sent.into_iter()
            .filter_map(|m| match m {
                ClientMsg::SelectRange { range, .. } => Some(range),
                _ => None,
            })
            .collect()
    }

    /// Terminal 1 whose oldest held row is the middle of a wrapped line:
    /// line 0 from offset 40.
    fn partly_evicted(screen: ScreenView) -> ClientApp {
        let mut app = ClientApp::for_test();
        let mut v = super::super::test_support::term_view(80, 24, 100, 0);
        for (i, s) in v.row_starts.iter_mut().enumerate() {
            *s = Pos::new(screen, i as u64, 0);
        }
        v.row_starts[0] = Pos::new(screen, 0, 40);
        v.oldest = v.row_starts[0];
        app.add_term(t(1), v);
        app
    }

    #[test]
    fn select_all_starts_at_a_partly_evicted_oldest_line() {
        let mut app = partly_evicted(ScreenView::Primary);
        app.take_sent();
        app.run(Command::SelectAll(t(1)));
        let r = ranges(app.take_sent());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].start, Pos::new(ScreenView::Primary, 0, 40));
        assert_eq!(r[0].end, Pos::new(ScreenView::Primary, 23, u32::MAX));
    }

    #[test]
    fn select_all_with_nothing_evicted_starts_at_offset_0() {
        let mut app = partly_evicted(ScreenView::Primary);
        let v = app.terms.get_mut(&t(1)).unwrap();
        v.row_starts[0] = Pos::new(ScreenView::Primary, 0, 0);
        v.oldest = v.row_starts[0];
        app.take_sent();
        app.run(Command::SelectAll(t(1)));
        let r = ranges(app.take_sent());
        assert_eq!(r[0].start, Pos::new(ScreenView::Primary, 0, 0));
    }

    #[test]
    fn select_all_on_the_alternate_screen_starts_at_its_oldest() {
        let mut app = partly_evicted(ScreenView::Alternate);
        app.take_sent();
        app.run(Command::SelectAll(t(1)));
        let r = ranges(app.take_sent());
        assert_eq!(r[0].start, Pos::new(ScreenView::Alternate, 0, 40));
    }

    #[test]
    fn closing_the_last_tab_ends_the_scratch_terminal() {
        let w = ws(&[&[1, 2]]);
        assert_eq!(
            tabs_close_ends(&w, &|i| i == 0),
            Ended {
                terms: vec![t(1), t(2)],
                scratch: Some(t(99)),
            }
        );
        let w = ws(&[&[1], &[2]]);
        assert_eq!(tabs_close_ends(&w, &|i| i == 0).scratch, None);
        assert_eq!(tabs_close_ends(&w, &|i| i != 1).scratch, None);
    }

    #[test]
    fn closing_the_last_pane_ends_the_scratch_terminal() {
        assert_eq!(
            pane_close_ends(&ws(&[&[1]]), t(1)),
            Ended {
                terms: vec![t(1)],
                scratch: Some(t(99)),
            }
        );
        assert_eq!(pane_close_ends(&ws(&[&[1, 2]]), t(1)).scratch, None);
        assert_eq!(pane_close_ends(&ws(&[&[1], &[2]]), t(1)).scratch, None);
        // Closing the scratch terminal itself ends only it.
        assert_eq!(
            pane_close_ends(&ws(&[&[1]]), t(99)),
            Ended {
                terms: vec![t(99)],
                scratch: None,
            }
        );
    }

    #[test]
    fn a_busy_scratch_terminal_the_close_ends_is_asked_about() {
        let own = "A program is still running in this tab. Close it?";
        let ended = tabs_close_ends(&ws(&[&[1]]), &|_| true);
        assert_eq!(close_question(&ended, |_| false, own), None);
        assert_eq!(close_question(&ended, |x| x == t(1), own), Some(own));
        assert_eq!(
            close_question(&ended, |x| x == t(99), own),
            Some(SCRATCH_BUSY)
        );
        assert_eq!(close_question(&ended, |_| true, own), Some(BOTH_BUSY));
        // A busy scratch terminal the close leaves running asks nothing.
        let ended = tabs_close_ends(&ws(&[&[1], &[2]]), &|i| i == 0);
        assert_eq!(close_question(&ended, |x| x == t(99), own), None);
    }

    #[test]
    fn promote_pane_sends_for_a_split_pane() {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Right, t(1), t(2)));
        app.run(Command::PromotePane(t(2)));
        assert_eq!(app.take_sent(), [ClientMsg::PromotePane { term: t(2) }]);
    }

    #[test]
    fn promote_pane_key_sends_nothing_while_the_scratch_terminal_holds_the_keyboard() {
        let mut app = ClientApp::for_test();
        app.show(with_scratch(split(SplitDir::Right, t(1), t(2)), t(99)));
        app.focused = Some(t(1));
        app.scratch.focus = true;
        app.run_action(Action::PromotePane);
        assert_eq!(app.take_sent(), Vec::new());
    }

    #[test]
    fn promote_pane_key_sends_for_the_focused_split_pane() {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Right, t(1), t(2)));
        app.focused = Some(t(2));
        app.run_action(Action::PromotePane);
        assert_eq!(app.take_sent(), [ClientMsg::PromotePane { term: t(2) }]);
    }

    #[test]
    fn promote_pane_sends_nothing_for_scratch_or_a_lone_pane() {
        let mut app = ClientApp::for_test();
        app.show(with_scratch(split(SplitDir::Right, t(1), t(2)), t(99)));
        app.run(Command::PromotePane(t(99)));
        assert_eq!(app.take_sent(), Vec::new());
        app.show(ws(&[&[1]]));
        app.run(Command::PromotePane(t(1)));
        assert_eq!(app.take_sent(), Vec::new());
        let mut bare = ClientApp::for_test();
        bare.run(Command::PromotePane(t(1)));
        assert_eq!(bare.take_sent(), Vec::new());
    }

    #[test]
    fn open_settings_opens_the_dialog_once() {
        let mut app = ClientApp::for_test();
        app.set_font_px(20.0);
        app.run(Command::OpenSettings);
        let Some(Dialog::Settings(d)) = app.dialog.as_mut() else {
            panic!("the settings dialog opens");
        };
        assert_eq!(d.draft.base(), &app.settings);
        assert!(!d.draft.is_dirty());
        assert_eq!(d.opened_font_px.to_bits(), 20.0f32.to_bits());
        assert_eq!(d.category, jetty_config::Category::Appearance);
        assert!(d.fonts.all.is_empty(), "the renderer fills it");
        assert!(app.render_changes.font_list, "the font list is wanted");
        // Opening again leaves the open dialog as it is.
        d.query = "font".into();
        assert!(app.notice.is_none());
        assert_eq!(app.take_sent(), Vec::new());
        app.run(Command::OpenSettings);
        let Some(Dialog::Settings(d)) = app.dialog.as_ref() else {
            panic!("still open");
        };
        assert_eq!(d.query, "font");
    }

    #[test]
    fn the_open_settings_action_runs_the_open_settings_command() {
        let mut app = ClientApp::for_test();
        app.run_action(jetty_config::Action::OpenSettings);
        assert!(matches!(app.dialog.as_ref(), Some(Dialog::Settings(_))));
    }

    #[test]
    fn moving_the_only_tab_to_a_new_window_shows_a_notice() {
        assert_eq!(move_tab_outcome(&ws(&[&[1]]), 0), MoveTabOutcome::OnlyTab);
        assert_eq!(ONLY_ONE_TAB, "This window has only one tab.");
        let mut two = ws(&[&[1], &[2]]);
        two.tabs[1].id = TabId::from(8);
        assert_eq!(
            move_tab_outcome(&two, 1),
            MoveTabOutcome::Move(TabId::from(8))
        );
        assert_eq!(move_tab_outcome(&two, 5), MoveTabOutcome::Nothing);
    }

    #[test]
    fn a_split_reads_the_profile_of_the_pane_it_splits() {
        let mut w = ws(&[&[1, 2]]);
        let mut named = jetty_protocol::TerminalView::default();
        named.id = t(2);
        named.profile = Some("Notes".into());
        let mut plain = jetty_protocol::TerminalView::default();
        plain.id = t(1);
        w.terminals = vec![plain, named];
        assert_eq!(profile_of(Some(&w), t(2)), Some("Notes"));
        assert_eq!(profile_of(Some(&w), t(1)), None);
        assert_eq!(profile_of(Some(&w), t(7)), None);
        assert_eq!(profile_of(None, t(2)), None);
    }

    #[test]
    fn new_tab_takes_the_keyboards_folder() {
        // Pane 1 is focused; the scratch terminal 99 has the keyboard.
        let keys = Some(t(99));
        assert_eq!(
            launch_of(Command::NewTab, keys),
            Some(Launch::Terminal {
                profile: None,
                place: LaunchPlace::NewTab,
                cwd_from: keys,
            })
        );
        assert_eq!(
            launch_of(Command::NewTabWith(2), keys),
            Some(Launch::Terminal {
                profile: Some(2),
                place: LaunchPlace::NewTab,
                cwd_from: keys,
            })
        );
        assert_eq!(
            launch_of(Command::NewWindow, keys),
            Some(Launch::Window { cwd_from: keys })
        );
        // The split goes beside the focused pane, in the keyboard's folder;
        // what it starts depends on the pane's profile.
        assert_eq!(
            launch_of(Command::Split(t(1), SplitDir::Down), keys),
            Some(Launch::Split {
                term: t(1),
                dir: SplitDir::Down,
                cwd_from: keys,
            })
        );
        // Split with Profile starts the profile chosen.
        assert_eq!(
            launch_of(Command::SplitWith(t(1), SplitDir::Right, 3), keys),
            Some(Launch::Terminal {
                profile: Some(3),
                place: LaunchPlace::Split {
                    term: t(1),
                    dir: SplitDir::Right,
                },
                cwd_from: keys,
            })
        );
        assert_eq!(launch_of(Command::Copy, keys), None);
    }
}
