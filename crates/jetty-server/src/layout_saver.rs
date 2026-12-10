//! When the workspace layouts are saved (ADR-0034): at most once per [`SAVE_DELAY`] after a change, only when
//! something besides titles changed, never again after a restart froze them, and at once when Quit and End
//! Everything clears them. Time comes in as an argument, so the rules are tested without a clock.

use std::time::{Duration, Instant};

use jetty_core::{SavedLayout, SavedPane, SavedTerminal};

/// How long after a change the layouts are saved. Changes inside it share one save, so a burst writes once, and a
/// crash loses at most this much.
pub(crate) const SAVE_DELAY: Duration = Duration::from_secs(1);

/// Decides when the router sends the layouts to the persist thread.
#[derive(Debug)]
pub(crate) struct LayoutSaver {
    delay: Duration,
    /// When the pending change is saved.
    due: Option<Instant>,
    /// The last layouts sent, titles blanked; `None` before the first.
    last: Option<SavedLayout>,
    /// A terminal ended on its own since the last save.
    ended_since_save: bool,
    /// A restart is under way: the saved layouts are what the next server restores.
    frozen: bool,
}

impl LayoutSaver {
    pub(crate) fn new(delay: Duration) -> Self {
        Self {
            delay,
            due: None,
            last: None,
            ended_since_save: false,
            frozen: false,
        }
    }

    /// Something that may change the layouts happened at `now`. The first change after a save sets the deadline;
    /// later ones do not move it.
    pub(crate) fn changed(&mut self, now: Instant) {
        if !self.frozen && self.due.is_none() {
            self.due = Some(now + self.delay);
        }
    }

    /// A terminal ended on its own (its program exited, or a signal ended it).
    pub(crate) fn ended_on_its_own(&mut self) {
        self.ended_since_save = true;
    }

    /// When the router must wake to save, if a change is pending.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// The layouts to send at `now`, from `current`: `None` when no save is due, or when only titles changed since
    /// the last save (a title that changes many times a second must not write the file as often).
    pub(crate) fn due(
        &mut self,
        now: Instant,
        current: impl FnOnce() -> SavedLayout,
    ) -> Option<SavedLayout> {
        if self.due.is_none_or(|d| now < d) {
            return None;
        }
        self.due = None;
        self.offer(current())
    }

    /// Quit and End Everything: the empty layouts to send now; nothing is restored.
    pub(crate) fn clear(&mut self) -> SavedLayout {
        self.due = None;
        self.ended_since_save = false;
        self.last = Some(SavedLayout::default());
        SavedLayout::default()
    }

    /// A restart (`SIGTERM`): the layouts to send before the terminals end, then nothing more is saved. A pending
    /// change is saved from `current` only when no terminal ended on its own since the last save: the shells of a
    /// shutting-down session can end before the server's own signal arrives, and the layouts from before that are
    /// the ones to restore.
    pub(crate) fn freeze(&mut self, current: impl FnOnce() -> SavedLayout) -> Option<SavedLayout> {
        let pending = self.due.take().is_some() || self.last.is_none();
        let save = (pending && !self.ended_since_save)
            .then(current)
            .and_then(|l| self.offer(l));
        self.frozen = true;
        save
    }

    /// The model can no longer be trusted (a panic ends everything): nothing more is saved, so the layouts last
    /// saved are the ones the next server restores, as after a crash.
    pub(crate) fn abandon(&mut self) {
        self.due = None;
        self.frozen = true;
    }

    /// The server is exiting: the final layouts from `current`, unless a restart froze them.
    pub(crate) fn finish(&mut self, current: impl FnOnce() -> SavedLayout) -> Option<SavedLayout> {
        if self.frozen {
            return None;
        }
        self.due = None;
        self.offer(current())
    }

    fn offer(&mut self, layout: SavedLayout) -> Option<SavedLayout> {
        self.ended_since_save = false;
        let shape = without_titles(&layout);
        if self.last.as_ref() == Some(&shape) {
            return None;
        }
        self.last = Some(shape);
        Some(layout)
    }
}

/// `layout` with every terminal title blanked.
fn without_titles(layout: &SavedLayout) -> SavedLayout {
    fn blank(t: &mut SavedTerminal) {
        t.title.clear();
    }
    fn walk(p: &mut SavedPane) {
        match p {
            SavedPane::Leaf(t) => blank(t),
            SavedPane::Split { a, b, .. } => {
                walk(a);
                walk(b);
            }
        }
    }
    let mut out = layout.clone();
    for w in &mut out.workspaces {
        for t in &mut w.tabs {
            walk(&mut t.tree);
        }
        if let Some(s) = &mut w.scratch {
            blank(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use jetty_core::{SavedTab, SavedWorkspace};

    use super::*;

    fn layout(cwd: &str, title: &str) -> SavedLayout {
        SavedLayout {
            workspaces: vec![SavedWorkspace {
                name: "w".into(),
                renamed: false,
                repo: None,
                tabs: vec![SavedTab {
                    tree: SavedPane::Leaf(SavedTerminal {
                        cwd: Some(cwd.into()),
                        title: title.into(),
                        ..SavedTerminal::default()
                    }),
                    focused: 0,
                    custom_title: None,
                }],
                active_tab: 0,
                scratch: None,
            }],
        }
    }

    const D: Duration = SAVE_DELAY;

    #[test]
    fn a_burst_of_changes_saves_once_after_the_delay() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        assert_eq!(s.deadline(), None);
        s.changed(t0);
        s.changed(t0 + D / 2);
        assert_eq!(
            s.deadline(),
            Some(t0 + D),
            "later changes do not push it out"
        );
        assert_eq!(s.due(t0 + D / 2, || layout("/a", "x")), None);
        assert_eq!(s.due(t0 + D, || layout("/a", "x")), Some(layout("/a", "x")));
        assert_eq!(s.deadline(), None);
        assert_eq!(
            s.due(t0 + D * 3, || layout("/b", "x")),
            None,
            "nothing pending"
        );
    }

    #[test]
    fn only_a_change_besides_titles_is_written() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        assert!(s.due(t0 + D, || layout("/a", "one")).is_some());
        s.changed(t0 + D);
        assert_eq!(s.due(t0 + D * 2, || layout("/a", "two")), None);
        s.changed(t0 + D * 2);
        assert_eq!(
            s.due(t0 + D * 3, || layout("/b", "two")),
            Some(layout("/b", "two")),
            "a folder change carries the title with it"
        );
    }

    #[test]
    fn clear_saves_empty_at_once_and_drops_a_pending_change() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        assert_eq!(s.clear(), SavedLayout::default());
        assert_eq!(s.deadline(), None);
        assert_eq!(s.finish(SavedLayout::default), None, "already empty");
    }

    #[test]
    fn a_restart_saves_a_pending_change_then_nothing_more() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        assert!(s.due(t0 + D, || layout("/a", "x")).is_some());
        s.changed(t0 + D);
        assert_eq!(s.freeze(|| layout("/b", "x")), Some(layout("/b", "x")));
        s.changed(t0 + D * 2);
        assert_eq!(s.deadline(), None, "frozen");
        assert_eq!(s.finish(SavedLayout::default), None, "the exit keeps them");
    }

    #[test]
    fn a_restart_after_a_terminal_ended_on_its_own_keeps_the_last_save() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        assert!(s.due(t0 + D, || layout("/a", "x")).is_some());
        s.ended_on_its_own();
        s.changed(t0 + D);
        assert_eq!(s.freeze(|| layout("/gone", "x")), None);
        assert_eq!(s.finish(SavedLayout::default), None);
    }

    #[test]
    fn a_restart_with_nothing_saved_yet_saves_now() {
        let mut s = LayoutSaver::new(D);
        assert_eq!(s.freeze(|| layout("/a", "x")), Some(layout("/a", "x")));
    }

    #[test]
    fn after_a_panic_nothing_more_is_saved() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        s.abandon();
        assert_eq!(s.deadline(), None);
        s.changed(t0 + D);
        assert_eq!(s.due(t0 + D * 3, || layout("/a", "x")), None);
        assert_eq!(s.finish(SavedLayout::default), None);
    }

    #[test]
    fn an_ordinary_exit_saves_the_final_layouts() {
        let t0 = Instant::now();
        let mut s = LayoutSaver::new(D);
        s.changed(t0);
        assert!(s.due(t0 + D, || layout("/a", "x")).is_some());
        s.changed(t0 + D);
        assert_eq!(s.finish(SavedLayout::default), Some(SavedLayout::default()));
    }
}
