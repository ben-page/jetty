//! Status per terminal: the router's glue to `jetty_core::StatusEngine`.
//!
//! Every live terminal, attached or not, has an engine on the
//! [`StatusBoard`]. Signals reach it from four places: terminal events
//! (program reports, bells, notifications), command marks
//! (`Router::on_command_event`), client commands (input, paste, `MarkSeen`)
//! and the poll, which samples each terminal's output counter and
//! foreground process. A change refreshes the workspace showing the
//! terminal only when a status it shows actually changed.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use jetty_core::{
    Attention, Status, StatusEngine, StatusInput, StatusThresholds, Tab, TerminalId,
    TerminalNotification, WindowId, WorkspaceId, loudest,
};
use jetty_protocol::ServerMsg;

use super::Router;
use crate::output_activity::OutputActivity;
use crate::view::{notification_view, status_parts};

/// At most this many notifications per terminal per [`NOTIFY_WINDOW`] leave
/// the server (to its window and the tray helper); the rest are dropped
/// (D17), so a program printing them in a loop cannot overflow a queue and
/// get its window or the helper dropped.
const NOTIFY_LIMIT: usize = 10;
/// The span [`NOTIFY_LIMIT`] applies to.
const NOTIFY_WINDOW: Duration = Duration::from_secs(10);

/// One terminal's status and what the poll last saw of it.
struct Slot {
    engine: StatusEngine,
    /// The output count at the last sample.
    output_seen: u64,
    /// Whether the shell owned the foreground at the last sample; `None`
    /// before the first.
    fg_shell: Option<bool>,
    /// When the notifications forwarded in the last [`NOTIFY_WINDOW`] went out.
    notified: VecDeque<Duration>,
    /// Notifications the guard dropped, for the log.
    dropped: u64,
    /// The terminal runs a launch's command, not a shell (R22).
    command: bool,
}

/// The status engines of the live terminals. Times are durations since the
/// server started.
pub(crate) struct StatusBoard {
    thresholds: StatusThresholds,
    slots: HashMap<TerminalId, Slot>,
}

impl StatusBoard {
    /// A board whose engines use `thresholds`.
    pub(crate) fn new(thresholds: StatusThresholds) -> Self {
        Self {
            thresholds,
            slots: HashMap::new(),
        }
    }

    /// Gives terminal `t` an engine, hidden until a window shows it.
    pub(crate) fn register(&mut self, t: TerminalId, now: Duration) {
        let mut engine = StatusEngine::new(self.thresholds);
        engine.apply(StatusInput::Visible(false), now);
        self.slots.insert(
            t,
            Slot {
                engine,
                output_seen: 0,
                fg_shell: None,
                notified: VecDeque::new(),
                dropped: 0,
                command: false,
            },
        );
    }

    /// Terminal `t` runs a launch's command rather than a shell: the login
    /// shell `exec`s it, keeping the shell's pid, so its foreground pid is
    /// the shell's for life, yet a program owns it (R22).
    pub(crate) fn mark_command(&mut self, t: TerminalId) {
        if let Some(s) = self.slots.get_mut(&t) {
            s.command = true;
        }
    }

    /// Whether `t` runs a launch's command ([`mark_command`](Self::mark_command)).
    pub(crate) fn runs_command(&self, t: TerminalId) -> bool {
        self.slots.get(&t).is_some_and(|s| s.command)
    }

    /// Whether the shell owns `t`'s foreground when its foreground process
    /// group is `pid` and its shell is `shell_pid`: never for a terminal that
    /// runs a launch's command (R22), else when the two are the same.
    pub(crate) fn shell_owns(&self, t: TerminalId, pid: Option<u32>, shell_pid: u32) -> bool {
        !self.runs_command(t) && pid == Some(shell_pid)
    }

    /// Forgets terminal `t`.
    pub(crate) fn forget(&mut self, t: TerminalId) {
        self.slots.remove(&t);
    }

    /// Applies `input` to `t`'s engine. True when its status or message
    /// changed; false for a terminal not on the board.
    pub(crate) fn apply(&mut self, t: TerminalId, input: StatusInput, now: Duration) -> bool {
        self.slots
            .get_mut(&t)
            .is_some_and(|s| s.engine.apply(input, now))
    }

    /// One poll sample of `t`: output since the last sample becomes one
    /// `Output`, however much arrived, and the foreground becomes
    /// `ForegroundShell`. A program in the foreground is reported on every
    /// sample, because a command's start mark can reach the router after the
    /// poll first saw its program (D15); the shell only on its return, so a
    /// status printed at the prompt is not dropped by the next poll. True
    /// when `t`'s status or message changed.
    pub(crate) fn sample(
        &mut self,
        t: TerminalId,
        activity: &OutputActivity,
        fg_shell: bool,
        now: Duration,
    ) -> bool {
        let Some(s) = self.slots.get_mut(&t) else {
            return false;
        };
        let mut changed = false;
        if activity.changed_since(t, &mut s.output_seen) {
            changed |= s.engine.apply(StatusInput::Output, now);
        }
        if !fg_shell || s.fg_shell == Some(false) {
            changed |= s.engine.apply(StatusInput::ForegroundShell(fg_shell), now);
        }
        s.fg_shell = Some(fg_shell);
        changed
    }

    /// Lets every engine's due timers fire; returns the terminals whose
    /// status or message changed.
    pub(crate) fn tick_all(&mut self, now: Duration) -> Vec<TerminalId> {
        self.slots
            .iter_mut()
            .filter_map(|(t, s)| s.engine.tick(now).then_some(*t))
            .collect()
    }

    /// When the earliest engine timer is due, if any is pending.
    pub(crate) fn next_deadline(&self) -> Option<Duration> {
        self.slots
            .values()
            .filter_map(|s| s.engine.next_deadline())
            .min()
    }

    /// `t`'s status; idle for a terminal not on the board.
    pub(crate) fn status(&self, t: TerminalId) -> Status {
        self.slots
            .get(&t)
            .map_or(Status::Idle, |s| s.engine.status())
    }

    /// The terminals on the board whose status is Needs you.
    pub(crate) fn needs_you(&self) -> impl Iterator<Item = TerminalId> + '_ {
        self.slots
            .iter()
            .filter(|(_, s)| s.engine.status() == Status::NeedsYou)
            .map(|(t, _)| *t)
    }

    /// The message shown with `t`'s status, if any.
    pub(crate) fn message(&self, t: TerminalId) -> Option<&str> {
        self.slots.get(&t).and_then(|s| s.engine.message())
    }

    /// A tab's status: the loudest of its terminals' (spec §5.2). The
    /// scratch terminal is in no tab (D16).
    pub(crate) fn tab_status(&self, tab: &Tab) -> Status {
        loudest(tab.layout.terminals().into_iter().map(|t| self.status(t)))
    }

    /// `t`'s status app (`StatusEngine::app`), if a record names one.
    pub(crate) fn app(&self, t: TerminalId) -> Option<&str> {
        self.slots.get(&t).and_then(|s| s.engine.app())
    }

    /// `t`'s root status record's title (`StatusEngine::title`), if any.
    pub(crate) fn title(&self, t: TerminalId) -> Option<&str> {
        self.slots.get(&t).and_then(|s| s.engine.title())
    }

    /// Whether the shell owned `t`'s foreground at the last poll; `None`
    /// before the first sample.
    pub(crate) fn foreground_is_shell(&self, t: TerminalId) -> Option<bool> {
        self.slots.get(&t).and_then(|s| s.fg_shell)
    }

    /// Whether a notification from `t` at `now` may go to its window: at
    /// most [`NOTIFY_LIMIT`] per [`NOTIFY_WINDOW`] (D17). A refused one is
    /// counted and logged at `debug`.
    pub(crate) fn allow_notification(&mut self, t: TerminalId, now: Duration) -> bool {
        let Some(s) = self.slots.get_mut(&t) else {
            return false;
        };
        while s
            .notified
            .front()
            .is_some_and(|at| now.saturating_sub(*at) >= NOTIFY_WINDOW)
        {
            s.notified.pop_front();
        }
        if s.notified.len() >= NOTIFY_LIMIT {
            s.dropped += 1;
            tracing::debug!(
                terminal = t.get(),
                dropped = s.dropped,
                "notification flood: dropped a terminal notification"
            );
            return false;
        }
        s.notified.push_back(now);
        true
    }
}

/// Tells the engines that a connection now shows `new` instead of `old`. A
/// terminal it stops showing stays visible while `elsewhere` says another
/// connection shows it: a window (a tab moved between windows may be shown
/// by its new window first) or a preview (R9).
pub(super) fn publish_visibility(
    status: &mut StatusBoard,
    elsewhere: impl Fn(TerminalId) -> bool,
    (old, new): (&[TerminalId], &[TerminalId]),
    now: Duration,
) {
    for t in old.iter().filter(|t| !new.contains(t) && !elsewhere(**t)) {
        status.apply(*t, StatusInput::Visible(false), now);
    }
    for t in new.iter().filter(|t| !old.contains(t)) {
        status.apply(*t, StatusInput::Visible(true), now);
    }
}

impl Router {
    /// Time since the server started: the status engines' clock.
    pub(super) fn since_start(&self) -> Duration {
        self.epoch.elapsed()
    }

    /// Terminal `t` is starting: its output is counted and it gets a status.
    pub(super) fn track_status(&mut self, t: TerminalId) {
        self.activity.register(t);
        let now = self.since_start();
        self.status.register(t, now);
    }

    /// Terminal `t` is gone (or never started): its status goes with it.
    pub(super) fn untrack_status(&mut self, t: TerminalId) {
        self.activity.forget(t);
        self.status.forget(t);
    }

    /// How many live terminals need the user: Needs you and not muted (the
    /// rule `jetty-tray` applies to the Overview). Counts across every
    /// workspace, so moving a terminal between workspaces does not change it.
    pub(super) fn needs_you_count(&self) -> u32 {
        let n = self
            .status
            .needs_you()
            .filter(|t| {
                self.model
                    .terminal(*t)
                    .is_some_and(|i| i.attention != Attention::Muted)
            })
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// Gives every window the needs-you count when it differs from the one
    /// last sent.
    pub(super) fn publish_needs_you(&mut self) {
        let count = self.needs_you_count();
        if self.sent_needs_you == Some(count) {
            return;
        }
        self.sent_needs_you = Some(count);
        self.broadcast(&ServerMsg::NeedsYou { count });
    }

    /// Gives window `w` the current count (one that just attached gets it
    /// even when it did not change).
    pub(super) fn give_needs_you(&mut self, w: WindowId) {
        let count = self.needs_you_count();
        if self.sent_needs_you == Some(count) {
            self.send(w, ServerMsg::NeedsYou { count });
        } else {
            self.sent_needs_you = Some(count);
            self.broadcast(&ServerMsg::NeedsYou { count });
        }
    }

    /// Applies `input` to `t`'s status and publishes a change.
    pub(super) fn status_input(&mut self, t: TerminalId, input: StatusInput) {
        let now = self.since_start();
        if self.status.apply(t, input, now) {
            self.status_changed(&[t]);
        }
    }

    /// Every poll: samples the output counter and the foreground process of
    /// every live terminal, attached or not (one `foreground_pid` ioctl
    /// each, shared with the busy flags of `poll_busy` and the agent host's
    /// foreground reports; the shell owns the foreground when that pid is
    /// its own, except in a terminal running a launch's command, R22),
    /// reports status app changes to the agent host, and lets due timers
    /// fire.
    pub(super) fn poll_status(&mut self) {
        let now = self.since_start();
        let mut changed: Vec<TerminalId> = Vec::new();
        for (t, h) in &self.terms {
            let pid = h.foreground_pid();
            let shell = self.status.shell_owns(*t, pid, h.shell_pid());
            // The Overview shows each terminal's busy flag.
            self.overview_dirty |= self.status.foreground_is_shell(*t) != Some(shell);
            if self.status.sample(*t, &self.activity, shell, now) {
                changed.push(*t);
            }
            self.agents.foreground(*t, pid);
            // The shell's return drops a program's working records.
            self.agents.status_app(*t, self.status.app(*t));
        }
        for t in self.status.tick_all(now) {
            if !changed.contains(&t) {
                changed.push(t);
            }
        }
        self.status_changed(&changed);
    }

    /// Between polls: lets status timers fire once one is due.
    pub(super) fn tick_status(&mut self) {
        let now = self.since_start();
        if self.status.next_deadline().is_some_and(|d| d <= now) {
            let changed = self.status.tick_all(now);
            self.status_changed(&changed);
        }
    }

    /// When the next status timer is due, if one is pending.
    pub(super) fn status_wake(&self) -> Option<Instant> {
        self.status.next_deadline().map(|d| self.epoch + d)
    }

    /// A notification from terminal `t`'s program: it feeds `t`'s status
    /// and, within the flood guard (consulted once per event), goes as one
    /// `TerminalNotification` to the window whose workspace holds `t` (which
    /// ignores it) and to every tray helper (the only source of desktop
    /// notifications), whether or not a window holds `t`. With neither it is
    /// dropped. Sent before the loop publishes the Overview, so the helper
    /// sees it before the status it may cause. True when `t`'s status or
    /// message changed.
    pub(super) fn program_notification(
        &mut self,
        t: TerminalId,
        n: &TerminalNotification,
        now: Duration,
    ) -> bool {
        let changed = self
            .status
            .apply(t, StatusInput::Notification(n.status_text()), now);
        if self.status.allow_notification(t, now) {
            let msg = ServerMsg::TerminalNotification(notification_view(t, n));
            if let Some(w) = self.holder_of(t) {
                self.send(w, msg.clone());
            }
            self.tell_trays(&msg);
        }
        changed
    }

    /// Marks the Overview stale, and refreshes each workspace holding one of
    /// `ts` whose shown statuses (tab statuses or terminal views) or tab
    /// titles (a status record's title names its tab) differ from the last
    /// view sent.
    pub(super) fn status_changed(&mut self, ts: &[TerminalId]) {
        if ts.is_empty() {
            return;
        }
        // The Overview shows every terminal, so it is stale even when no
        // window holds one of `ts`.
        self.overview_dirty = true;
        let stale: Vec<WorkspaceId> =
            self.clients
                .iter()
                .filter(|(_, c)| ts.iter().any(|t| c.terms.contains(t)))
                .filter(|(w, c)| {
                    self.model.workspace(c.workspace).is_some_and(|wk| {
                        status_parts(wk, &self.model, &self.status) != c.sent_status
                    }) || self.titles_changed(**w)
                })
                .map(|(_, c)| c.workspace)
                .collect();
        for ws in stale {
            self.refresh(ws);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crossbeam_channel::{never, unbounded};
    use jetty_core::{
        Layout, ReportState, SessionRecord, SessionStore, SplitDir, StatusReport, StoreError,
        TabId, WindowId,
    };
    use jetty_protocol::AttentionView;
    use jetty_pty::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};

    use crate::damage::DamageMap;
    use crate::{NoAgents, NoContext, QueueBudget, ServerConfig};

    struct NullStore;

    impl SessionStore for NullStore {
        fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
            Ok(Vec::new())
        }
        fn save(&self, _items: &[SessionRecord]) -> Result<(), StoreError> {
            Ok(())
        }
    }

    /// Starts nothing: these tests drive the model and the status board
    /// directly.
    struct NoSpawner;

    impl TerminalSpawner for NoSpawner {
        fn spawn(
            &self,
            id: TerminalId,
            _spec: SpawnSpec,
            _sink: Arc<dyn TerminalSink>,
        ) -> Result<Box<dyn TerminalIo>, PtyError> {
            Err(PtyError::EmptyShell { id: id.get() })
        }
    }

    fn router() -> Router {
        let (tx, rx) = unbounded();
        Router::new(
            ServerConfig {
                shell: vec!["sh".into()],
                fallback_shells: Vec::new(),
                scrollback: 10,
                store: Box::new(NullStore),
                spawner: Arc::new(NoSpawner),
                queue_budget: QueueBudget::default(),
                integration_dir: None,
                shell_integration: false,
                rerun_prompt_timeout: Duration::from_secs(1),
                selection_limit: 1024,
                context: Box::new(NoContext),
                status: StatusThresholds::default(),
                agents: Arc::new(NoAgents),
                agent_events: crate::AgentEvents::default(),
                hook_socket: None,
                helper: None,
            },
            Instant::now(),
            rx,
            tx,
            never(),
            Arc::new(DamageMap::default()),
        )
        .expect("router")
    }

    /// A router whose window `w` holds a workspace with `n` terminals (one
    /// per tab), each registered on the status board.
    fn router_with_terminals(n: usize) -> (Router, WorkspaceId, Vec<TerminalId>) {
        let mut r = router();
        let (ws, _) = r.model.attach_window(WindowId::from(1), 0);
        for _ in 1..n {
            let _ = r.model.new_tab(ws, None);
        }
        let ts = r.model.workspace(ws).expect("workspace").terminals();
        assert_eq!(ts.len(), n);
        for t in &ts {
            r.status.register(*t, Duration::ZERO);
        }
        (r, ws, ts)
    }

    #[test]
    fn needs_you_count_follows_status_attention_and_closing() {
        let (mut r, _, ts) = router_with_terminals(2);
        assert_eq!(r.needs_you_count(), 0);
        for t in &ts {
            r.status_input(*t, report(ReportState::Blocked));
        }
        assert_eq!(r.needs_you_count(), 2);
        // Muted: no longer counted.
        r.set_attention(ts[0], AttentionView::Muted);
        assert_eq!(r.needs_you_count(), 1);
        // Watched still counts.
        r.set_attention(ts[0], AttentionView::Watched);
        assert_eq!(r.needs_you_count(), 2);
        r.set_attention(ts[0], AttentionView::Muted);
        // Closed: gone from the count.
        let fx = r.model.close_terminal(ts[1], 0);
        r.forget_terminal(ts[1]);
        let _ = fx;
        assert_eq!(r.needs_you_count(), 0);
    }

    #[test]
    fn needs_you_count_spans_workspaces_so_a_move_keeps_it() {
        let (mut r, ws1, ts) = router_with_terminals(2);
        let (ws2, _) = r.model.attach_window(WindowId::from(2), 0);
        r.status_input(ts[0], report(ReportState::Blocked));
        assert_eq!(r.needs_you_count(), 1);
        let tab = r.model.workspace(ws1).expect("ws1").tabs[0].id;
        let _ = r.model.move_tab_to_workspace(ws1, tab, ws2, None, 0);
        assert!(
            r.model
                .workspace(ws2)
                .expect("ws2")
                .terminals()
                .contains(&ts[0]),
            "the terminal moved"
        );
        assert_eq!(r.needs_you_count(), 1, "counted once, in either workspace");
    }

    fn report(state: ReportState) -> StatusInput {
        StatusInput::Report(StatusReport {
            state,
            id: None,
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        })
    }

    #[test]
    fn tab_status_is_loudest_terminal() {
        let (a, b) = (TerminalId::from(1), TerminalId::from(2));
        let mut board = StatusBoard::new(StatusThresholds::default());
        board.register(a, Duration::ZERO);
        board.register(b, Duration::ZERO);
        let mut layout = Layout::leaf(a);
        assert!(layout.split(a, SplitDir::Right, b));
        let tab = Tab {
            id: TabId::from(1),
            layout,
            focused: a,
            custom_title: None,
        };
        assert_eq!(board.tab_status(&tab), Status::Idle);
        assert!(board.apply(a, report(ReportState::Working), Duration::ZERO));
        assert_eq!(board.tab_status(&tab), Status::Working);
        assert!(board.apply(b, report(ReportState::Done), Duration::ZERO));
        assert_eq!(board.status(a), Status::Working);
        assert_eq!(board.status(b), Status::Done);
        assert_eq!(board.tab_status(&tab), Status::Done);
    }

    #[test]
    fn a_terminal_shown_elsewhere_stays_visible() {
        let t = TerminalId::from(1);
        let mut board = StatusBoard::new(StatusThresholds::default());
        board.register(t, Duration::ZERO);
        let now = Duration::ZERO;
        publish_visibility(&mut board, |_| false, (&[], &[t]), now);
        // It leaves this connection, but a preview (or another window) shows it.
        publish_visibility(&mut board, |_| true, (&[t], &[]), now);
        board.apply(t, StatusInput::Output, now);
        assert_eq!(board.status(t), Status::Idle, "still visible");
        // Shown nowhere else: hidden, so output is new.
        publish_visibility(&mut board, |_| true, (&[], &[t]), now);
        publish_visibility(&mut board, |_| false, (&[t], &[]), now);
        board.apply(t, StatusInput::Output, now);
        assert_eq!(board.status(t), Status::NewOutput);
    }

    #[test]
    fn output_flood_sets_new_output_once() {
        let t = TerminalId::from(1);
        let activity = OutputActivity::default();
        activity.register(t);
        let mut board = StatusBoard::new(StatusThresholds::default());
        // A new terminal is hidden until a window shows it.
        board.register(t, Duration::ZERO);
        let mut changes = 0;
        for round in 1..=3_u64 {
            if round == 2 {
                for _ in 0..10_000 {
                    activity.bump(t);
                }
            }
            let now = Duration::from_millis(500 * round);
            if board.sample(t, &activity, true, now) {
                changes += 1;
            }
            changes += board.tick_all(now).len();
        }
        assert_eq!(changes, 1);
        assert_eq!(board.status(t), Status::NewOutput);
    }

    #[test]
    fn a_command_terminal_never_has_the_shell_in_front() {
        let (shell, command) = (TerminalId::from(1), TerminalId::from(2));
        let mut board = StatusBoard::new(StatusThresholds::default());
        board.register(shell, Duration::ZERO);
        board.register(command, Duration::ZERO);
        board.mark_command(command);
        assert!(board.shell_owns(shell, Some(10), 10));
        assert!(!board.shell_owns(shell, Some(11), 10));
        assert!(!board.shell_owns(shell, None, 10));
        assert!(
            !board.shell_owns(command, Some(10), 10),
            "exec kept the pid"
        );
        assert!(board.runs_command(command));
        assert!(!board.runs_command(shell));
    }
}
