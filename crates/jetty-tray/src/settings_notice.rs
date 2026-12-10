//! The decision for the settings-error notice: when `config.toml` reloads with errors and no window is open to
//! show them, the tray helper posts one desktop notification; pure, with no I/O.

use std::collections::VecDeque;

use jetty_config::ConfigError;

use crate::model::Notification;
use crate::policy::{MAX_MESSAGE, clean, escape};

/// One settings error as the notice knows it. Two errors are the same one when their top-level key and message
/// match: the place is left out, so an edit above an error that moves it does not make it new. The body shows its
/// text: the place and the message (`line:col: message`), or the whole error for one with no place in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    /// The top-level key the error cost; `None` when it is about no one key.
    key: Option<String>,
    /// The problem without the file or the place; for an error with no place, its whole text.
    message: String,
    /// What the notice's body shows.
    text: String,
}

impl SettingsError {
    /// What the notice's body shows for this error (before it is cut and escaped).
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What makes two errors the same one.
    #[cfg(test)]
    fn identity(&self) -> (Option<&str>, &str) {
        (self.key.as_deref(), &self.message)
    }

    #[cfg(test)]
    pub(crate) fn of(key: Option<&str>, message: &str, text: &str) -> Self {
        Self {
            key: key.map(str::to_owned),
            message: message.to_owned(),
            text: text.to_owned(),
        }
    }
}

impl From<&ConfigError> for SettingsError {
    /// Uses the error's place and message apart when it has them (a parse or a value error); their message
    /// carries no place (`jetty-config` keeps toml's position out of it), so the identity is free of the line.
    fn from(e: &ConfigError) -> Self {
        let key = e.key().map(str::to_owned);
        if let (Some((line, col)), Some(message)) = (e.place(), e.message()) {
            return Self {
                key,
                message: message.to_owned(),
                text: format!("{line}:{col}: {message}"),
            };
        }
        let text = e.to_string();
        Self {
            key,
            message: text.clone(),
            text,
        }
    }
}

/// What tells a set of errors from another: each error's identity, in a fixed order (errors that trade places are
/// the same set).
type Seen = Vec<(Option<String>, String)>;

/// The identities of `errors`, sorted.
fn identities(errors: &[SettingsError]) -> Seen {
    let mut seen: Seen = errors
        .iter()
        .map(|e| (e.key.clone(), e.message.clone()))
        .collect();
    seen.sort_unstable();
    seen
}

/// What the service does for a reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoticeAction {
    /// Show this notification; its id arrives through [`SettingsNotice::shown`].
    Show(Notification),
    /// Close the notification with this id.
    Close(u32),
}

/// Which settings errors were announced, and the notice on screen or on its way. At most one is on screen.
#[derive(Debug, Default)]
pub(crate) struct SettingsNotice {
    /// The errors already shown, or seen in a window ([`identities`]).
    seen: Seen,
    /// The id of the notice on screen.
    on_screen: Option<u32>,
    /// Shows asked for whose ids have not arrived, oldest first; `true` is still wanted, `false` was withdrawn.
    in_flight: VecDeque<bool>,
}

impl SettingsNotice {
    /// A decision that counts `seen` (the start's errors) as already shown.
    pub(crate) fn new(seen: &[SettingsError]) -> Self {
        Self {
            seen: identities(seen),
            ..Self::default()
        }
    }

    /// The actions for a reload that left `errors` (empty when clean); `markup` says the service renders bodies as
    /// markup. A clean load withdraws the notice and clears `seen` whether or not a window is open; errors with a
    /// window open are only recorded as seen.
    pub(crate) fn on_reload(
        &mut self,
        errors: &[SettingsError],
        window_open: bool,
        markup: bool,
    ) -> Vec<NoticeAction> {
        let set = identities(errors);
        if !errors.is_empty() && (window_open || self.seen == set) {
            if window_open {
                self.seen = set;
            }
            return Vec::new();
        }
        let mut actions = Vec::new();
        if let Some(id) = self.on_screen.take() {
            actions.push(NoticeAction::Close(id));
        }
        for live in &mut self.in_flight {
            *live = false;
        }
        self.seen = set;
        if let Some(first) = errors.first() {
            let summary = if errors.len() == 1 {
                "config.toml has an error".to_owned()
            } else {
                format!("config.toml has {} errors", errors.len())
            };
            let body = clean(&first.text, MAX_MESSAGE);
            self.in_flight.push_back(true);
            actions.push(NoticeAction::Show(Notification {
                summary,
                body: if markup { escape(&body) } else { body },
                urgency: 1,
            }));
        }
        actions
    }

    /// The oldest show's id arrived. `false` means it was withdrawn on its way, and the caller closes it.
    pub(crate) fn shown(&mut self, id: u32) -> bool {
        if self.in_flight.pop_front().unwrap_or(false) {
            self.on_screen = Some(id);
            true
        } else {
            false
        }
    }

    /// The oldest show did not happen (no client, a failed call, a stale server). A wanted one is forgotten as
    /// seen, so the next reload with the same errors tries again.
    pub(crate) fn show_failed(&mut self) {
        if self.in_flight.pop_front() == Some(true) {
            self.seen.clear();
        }
    }

    /// The newest show was never sent (the queue was full, or there is no client); unlike
    /// [`SettingsNotice::show_failed`], it settles the newest. A wanted one is forgotten as seen.
    pub(crate) fn show_not_sent(&mut self) {
        if self.in_flight.pop_back() == Some(true) {
            self.seen.clear();
        }
    }

    /// The client is going away: returns the notice on screen, for the caller to close, and dooms those in flight
    /// (closed when they arrive: [`SettingsNotice::shown`] returns false). The errors stay seen.
    pub(crate) fn withdraw(&mut self) -> Option<u32> {
        for live in &mut self.in_flight {
            *live = false;
        }
        self.on_screen.take()
    }

    /// The notification server was replaced: forgets the notice on screen without closing it and returns its id
    /// (the caller closes it at the old server later). Shows in flight are unaffected; the errors stay seen.
    pub(crate) fn forget_shown(&mut self) -> Option<u32> {
        self.on_screen.take()
    }

    /// Whether `id` is the notice on screen.
    pub(crate) fn is_ours(&self, id: u32) -> bool {
        self.on_screen == Some(id)
    }

    /// The service closed the notice (the user dismissed it); its errors stay seen.
    pub(crate) fn closed(&mut self, id: u32) {
        if self.on_screen == Some(id) {
            self.on_screen = None;
        }
    }

    /// The notification client went away: ids on screen and in flight are dropped, `seen` is kept.
    pub(crate) fn forget_on_screen(&mut self) {
        self.on_screen = None;
        self.in_flight.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> SettingsError {
        SettingsError::of(None, s, s)
    }

    fn note(summary: &str, body: &str) -> NoticeAction {
        NoticeAction::Show(Notification {
            summary: summary.to_owned(),
            body: body.to_owned(),
            urgency: 1,
        })
    }

    #[test]
    fn a_reload_with_errors_and_no_window_shows_one_notice() {
        let mut n = SettingsNotice::new(&[]);
        assert_eq!(
            n.on_reload(&[e("a")], false, false),
            vec![note("config.toml has an error", "a")]
        );
    }

    #[test]
    fn two_errors_name_the_count_and_show_the_first() {
        let mut n = SettingsNotice::new(&[]);
        assert_eq!(
            n.on_reload(&[e("a"), e("b")], false, false),
            vec![note("config.toml has 2 errors", "a")]
        );
    }

    #[test]
    fn the_same_errors_are_announced_once() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        assert!(n.shown(7));
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
    }

    #[test]
    fn a_moved_error_is_not_announced_again() {
        let mut n = SettingsNotice::new(&[]);
        let at = |line: usize| {
            SettingsError::of(Some("font"), "too big", &format!("{line}:11: too big"))
        };
        assert_eq!(
            n.on_reload(&[at(2)], false, false),
            vec![note("config.toml has an error", "2:11: too big")]
        );
        assert!(n.shown(7));
        // A line added above it: the same error at another place.
        assert_eq!(n.on_reload(&[at(3)], false, false), vec![]);
        // Errors that trade places are the same set.
        let other = SettingsError::of(Some("window"), "bad", "9:1: bad");
        n.on_reload(&[at(3), other.clone()], false, false);
        assert!(n.shown(8));
        assert_eq!(n.on_reload(&[other, at(4)], false, false), vec![]);
        // Another message under the same key is another error.
        let worse = SettingsError::of(Some("font"), "too small", "4:11: too small");
        assert_eq!(
            n.on_reload(&[worse], false, false),
            vec![
                NoticeAction::Close(8),
                note("config.toml has an error", "4:11: too small")
            ]
        );
    }

    #[test]
    fn a_config_error_is_known_by_its_key_and_message_and_shown_without_its_path() {
        let placed = |line| ConfigError::Invalid {
            path: "/home/u/.config/jetty/config.toml".into(),
            line,
            col: 11,
            key: Some("font".into()),
            message: "font.size_px is too big".into(),
        };
        let (here, lower) = (
            SettingsError::from(&placed(2)),
            SettingsError::from(&placed(4)),
        );
        assert_eq!(here.text(), "2:11: font.size_px is too big");
        assert_eq!(lower.text(), "4:11: font.size_px is too big");
        assert_eq!(here.identity(), lower.identity());
        // An error with no place in the file is known, and shown, by its whole text.
        let io = ConfigError::Io {
            path: "/c/config.toml".into(),
            source: std::io::Error::other("denied"),
        };
        let e = SettingsError::from(&io);
        assert_eq!(e.text(), "/c/config.toml: denied");
        assert_eq!(e.identity(), (None, "/c/config.toml: denied"));
    }

    #[test]
    fn a_window_open_marks_the_errors_seen() {
        let mut n = SettingsNotice::new(&[]);
        assert_eq!(n.on_reload(&[e("a")], true, false), vec![]);
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
    }

    #[test]
    fn a_clean_load_withdraws_even_with_a_window_open() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        assert_eq!(n.on_reload(&[], true, false), vec![NoticeAction::Close(7)]);
        // A show in flight is doomed too, and `seen` is cleared.
        n.on_reload(&[e("a")], false, false);
        assert_eq!(n.on_reload(&[], true, false), vec![]);
        assert!(!n.shown(8));
        assert_eq!(
            n.on_reload(&[e("a")], false, false),
            vec![note("config.toml has an error", "a")]
        );
    }

    #[test]
    fn the_start_errors_are_seen() {
        let mut n = SettingsNotice::new(&[e("a")]);
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
    }

    #[test]
    fn a_different_set_replaces_the_notice() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        assert_eq!(
            n.on_reload(&[e("a"), e("b")], false, false),
            vec![
                NoticeAction::Close(7),
                note("config.toml has 2 errors", "a")
            ]
        );
    }

    #[test]
    fn a_clean_load_withdraws_and_forgets() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        assert_eq!(n.on_reload(&[], false, false), vec![NoticeAction::Close(7)]);
        assert_eq!(
            n.on_reload(&[e("a")], false, false),
            vec![note("config.toml has an error", "a")]
        );
    }

    #[test]
    fn withdrawn_while_in_flight_is_closed_on_arrival() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        assert_eq!(n.on_reload(&[], false, false), vec![]);
        assert!(!n.shown(9));
        assert!(!n.is_ours(9));
    }

    #[test]
    fn a_dismissed_notice_stays_seen() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        n.closed(7);
        assert!(!n.is_ours(7));
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
    }

    #[test]
    fn forget_on_screen_keeps_seen() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        n.forget_on_screen();
        assert!(!n.is_ours(7));
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
        assert_eq!(n.on_reload(&[], false, false), vec![]);
    }

    #[test]
    fn a_failed_show_is_tried_again() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.show_failed();
        assert_eq!(
            n.on_reload(&[e("a")], false, false),
            vec![note("config.toml has an error", "a")]
        );
    }

    #[test]
    fn a_replaced_show_in_flight_is_closed_on_arrival_and_the_new_one_kept() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.on_reload(&[e("b")], false, false);
        assert!(!n.shown(1));
        assert!(n.shown(2));
        assert!(n.is_ours(2));
    }

    #[test]
    fn three_replacements_in_flight_leave_only_the_last() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.on_reload(&[e("b")], false, false);
        n.on_reload(&[e("c")], false, false);
        assert!(!n.shown(1));
        assert!(!n.shown(2));
        assert!(n.shown(3));
        assert!(n.is_ours(3));
    }

    #[test]
    fn a_clean_load_then_a_new_set_while_in_flight() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        assert_eq!(n.on_reload(&[], false, false), vec![]);
        n.on_reload(&[e("b")], false, false);
        assert!(!n.shown(1));
        assert!(n.shown(2));
    }

    #[test]
    fn a_show_not_sent_settles_the_newest() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.on_reload(&[e("b")], false, false);
        // `b`'s show never left: `a`'s answer is still the one withdrawn, and `b` is tried again.
        n.show_not_sent();
        assert!(!n.shown(1));
        assert!(!n.is_ours(1));
        assert_eq!(
            n.on_reload(&[e("b")], false, false),
            vec![note("config.toml has an error", "b")]
        );
    }

    #[test]
    fn withdraw_returns_the_notice_on_screen_and_dooms_those_in_flight() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        assert_eq!(n.withdraw(), Some(7));
        assert_eq!(n.withdraw(), None);
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        assert_eq!(n.withdraw(), None);
        assert!(!n.shown(8));
        // The errors stay seen.
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
    }

    #[test]
    fn forget_shown_returns_the_notice_on_screen_and_keeps_those_in_flight() {
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        n.shown(7);
        assert_eq!(n.forget_shown(), Some(7));
        assert!(!n.is_ours(7));
        assert_eq!(n.on_reload(&[e("a")], false, false), vec![]);
        let mut n = SettingsNotice::new(&[]);
        n.on_reload(&[e("a")], false, false);
        assert_eq!(n.forget_shown(), None);
        assert!(n.shown(8));
        assert!(n.is_ours(8));
    }

    #[test]
    fn the_body_is_cleaned_capped_and_escaped() {
        let mut n = SettingsNotice::new(&[]);
        assert_eq!(
            n.on_reload(&[e("<b>x</b>")], false, true),
            vec![note("config.toml has an error", "&lt;b&gt;x&lt;/b&gt;")]
        );
        let mut n = SettingsNotice::new(&[]);
        let actions = n.on_reload(&[e(&"x".repeat(300))], false, false);
        let [NoticeAction::Show(shown)] = actions.as_slice() else {
            panic!("one show expected");
        };
        assert_eq!(shown.body.chars().count(), MAX_MESSAGE + 1); // 200 characters and the cut mark
        assert!(shown.body.ends_with('…'));
    }
}
