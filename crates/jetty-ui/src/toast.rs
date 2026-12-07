//! The "Move to *repo* workspace" toast: one slot, shown for [`TOAST_TIME`]
//! after the server offers a move. Pure state with injected instants; the
//! drawing is in `app::workspaces`.

use std::time::{Duration, Instant};

use jetty_protocol::TerminalId;

/// How long a toast stays up.
pub const TOAST_TIME: Duration = Duration::from_secs(8);

/// An offer to move a terminal to the workspace of the repo it moved into.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoToast {
    /// The terminal that moved into the repo.
    pub term: TerminalId,
    /// The repo's display name.
    pub repo_name: String,
    /// The message, built once from `repo_name` ([`toast_text`]) so drawing
    /// allocates nothing per frame.
    pub text: String,
    /// The button label, built with `text`.
    pub button: String,
    /// When the toast appeared.
    pub shown_at: Instant,
}

/// The window's toast: at most one; a newer offer replaces an older one.
#[derive(Default)]
pub struct Toasts {
    slot: Option<RepoToast>,
}

impl Toasts {
    /// Shows an offer for `term` at `now`, replacing any toast. Ignored when
    /// auto workspace per repo is off.
    pub fn offer(&mut self, term: TerminalId, repo_name: String, now: Instant, auto_on: bool) {
        if auto_on {
            let (text, button) = toast_text(&repo_name);
            self.slot = Some(RepoToast {
                term,
                repo_name,
                text,
                button,
                shown_at: now,
            });
        }
    }

    /// The toast to draw at `now`, if it has not run out.
    pub fn visible(&self, now: Instant) -> Option<&RepoToast> {
        self.slot
            .as_ref()
            .filter(|t| now.saturating_duration_since(t.shown_at) < TOAST_TIME)
    }

    /// How long until the visible toast runs out (`None`: no toast).
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.visible(now)
            .map(|t| TOAST_TIME.saturating_sub(now.saturating_duration_since(t.shown_at)))
    }

    /// Removes the toast.
    pub fn dismiss(&mut self) {
        self.slot = None;
    }

    /// Removes the toast if its terminal is no longer `live`.
    pub fn retain_terminals(&mut self, live: impl Fn(TerminalId) -> bool) {
        if self.slot.as_ref().is_some_and(|t| !live(t.term)) {
            self.slot = None;
        }
    }
}

/// The toast's message and its button label for `repo_name`.
pub fn toast_text(repo_name: &str) -> (String, String) {
    (
        format!("This terminal is now in {repo_name}"),
        format!("Move to {repo_name} workspace"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    #[test]
    fn offer_shows_until_toast_time() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "jetty".into(), t0, true);
        let near = t0 + Duration::from_millis(7900);
        assert_eq!(toasts.visible(near).map(|x| x.term), Some(t(1)));
        assert_eq!(toasts.remaining(near), Some(Duration::from_millis(100)));
        assert!(toasts.visible(t0 + TOAST_TIME).is_none());
        assert!(toasts.remaining(t0 + TOAST_TIME).is_none());
    }

    #[test]
    fn newer_offer_replaces_older() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "a".into(), t0, true);
        let later = t0 + Duration::from_secs(5);
        toasts.offer(t(2), "b".into(), later, true);
        let shown = toasts.visible(later).cloned();
        assert_eq!(
            shown.map(|x| (x.term, x.repo_name)),
            Some((t(2), "b".into()))
        );
        // The new one has its own full time.
        assert!(toasts.visible(t0 + Duration::from_secs(9)).is_some());
    }

    #[test]
    fn offer_ignored_when_auto_is_off() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "a".into(), t0, false);
        assert!(toasts.visible(t0).is_none());
    }

    #[test]
    fn gone_terminal_clears_toast() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "a".into(), t0, true);
        toasts.retain_terminals(|x| x == t(1));
        assert!(toasts.visible(t0).is_some());
        toasts.retain_terminals(|x| x == t(2));
        assert!(toasts.visible(t0).is_none());
    }

    #[test]
    fn dismiss_clears_toast() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "a".into(), t0, true);
        toasts.dismiss();
        assert!(toasts.visible(t0).is_none());
    }

    #[test]
    fn offer_keeps_the_copy_to_draw() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        toasts.offer(t(1), "jetty".into(), t0, true);
        let shown = toasts.visible(t0).expect("toast");
        assert_eq!(
            (shown.text.clone(), shown.button.clone()),
            toast_text("jetty")
        );
    }

    #[test]
    fn toast_copy() {
        assert_eq!(
            toast_text("jetty"),
            (
                "This terminal is now in jetty".to_string(),
                "Move to jetty workspace".to_string()
            )
        );
    }
}
