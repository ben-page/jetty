//! The notification policy: which attention changes and program notifications become desktop notifications.
//!
//! Pure: the helper feeds it every `OverviewView` and program notification with the current time, and acts on the
//! returned [`NotifyAction`]s. Bodies are escaped only when the notification service renders markup, which the helper
//! sets with [`NotifyPolicy::set_markup`] from the service's capabilities.

use crate::model::Expiry;
use jetty_config::{NotificationSettings, NotifyWhen};
use jetty_protocol::{
    AttentionView, NotificationView, OccasionView, OverviewTerminal, OverviewView, StatusView,
    TerminalId, UrgencyView,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A program notification and the Needs-you it causes are one event when they land within this long.
const PROGRAM_WINDOW: Duration = Duration::from_secs(2);
/// The longest summary, in characters.
const MAX_SUMMARY: usize = 100;
/// The longest status message or program body, in characters.
pub(crate) const MAX_MESSAGE: usize = 200;
/// The longest workspace name, in characters.
const MAX_WORKSPACE: usize = 100;

/// What the helper should do with the notification service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyAction {
    /// Show a notification; the helper reports the service's id back with [`NotifyPolicy::shown`].
    Show {
        /// The terminal it is about.
        term: TerminalId,
        /// The summary (plain text).
        summary: String,
        /// The body (escaped when the service renders markup).
        body: String,
        /// The freedesktop urgency: 0 low, 1 normal, 2 critical.
        urgency: u8,
        /// When it goes away by itself: a Needs you never does (Jetty withdraws it when the user looks, so it waits
        /// for a user who was away, without critical urgency's breaking through Do Not Disturb).
        expiry: Expiry,
    },
    /// Close the notification the service numbered this.
    Close(u32),
}

/// Decides which notifications to show and withdraw.
#[derive(Debug, Default)]
pub struct NotifyPolicy {
    /// Whether a view has been seen; the first only primes `status`.
    primed: bool,
    /// Each terminal's status in the last view.
    status: HashMap<TerminalId, StatusView>,
    /// Each terminal's `looking` in the last view; a terminal first seen looking is not an edge.
    looking: HashMap<TerminalId, bool>,
    /// Notifications on screen, by the service's id.
    on_screen: HashMap<u32, TerminalId>,
    /// When a program notification last showed for a terminal.
    last_program: HashMap<TerminalId, Instant>,
    /// Shows decided but not yet reported back ([`NotifyPolicy::shown`] or [`NotifyPolicy::show_failed`]), per
    /// terminal.
    in_flight: HashMap<TerminalId, u32>,
    /// How many of a terminal's in-flight shows were withdrawn before they arrived (the oldest ones: the service
    /// reports in order).
    doomed: HashMap<TerminalId, u32>,
    paused_until: Option<Instant>,
    markup: bool,
}

/// Every terminal of a view with the name of its workspace.
fn terminals(view: &OverviewView) -> impl Iterator<Item = (&OverviewTerminal, &str)> {
    view.workspaces.iter().flat_map(|w| {
        let tabs = w.tabs.iter().flat_map(|t| t.terminals.iter());
        tabs.chain(w.scratch_terminal.iter())
            .map(|t| (t, w.name.as_str()))
    })
}

pub(crate) fn label(status: StatusView) -> &'static str {
    match status {
        StatusView::NeedsYou => "Needs you",
        StatusView::Failed => "Failed",
        StatusView::Done => "Done",
        StatusView::GoneQuiet => "Gone quiet",
        StatusView::Working => "Working",
        StatusView::NewOutput => "New output",
        _ => "",
    }
}

fn status_enabled(status: StatusView, s: &NotificationSettings) -> bool {
    match status {
        StatusView::NeedsYou => s.needs_you,
        StatusView::Failed => s.failed,
        StatusView::Done => s.done,
        StatusView::GoneQuiet => s.gone_quiet,
        StatusView::Working => s.working,
        StatusView::NewOutput => s.new_output,
        _ => false,
    }
}

impl NotifyPolicy {
    /// A policy that has seen nothing and is not paused.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether the notification service renders markup (its capabilities list `body-markup`); bodies are
    /// escaped only then. Default false.
    pub fn set_markup(&mut self, markup: bool) {
        self.markup = markup;
    }

    /// Whether bodies are escaped for a notification service that renders markup ([`NotifyPolicy::set_markup`]).
    pub fn markup(&self) -> bool {
        self.markup
    }

    /// Takes a new view: the notifications its status changes call for, and the closes for terminals that are
    /// looked at (unless `when = Always`) or gone. The first view only primes.
    pub fn on_view(
        &mut self,
        view: &OverviewView,
        s: &NotificationSettings,
        now: Instant,
    ) -> Vec<NotifyAction> {
        let mut out = Vec::new();
        let first = !self.primed;
        self.primed = true;
        let was = std::mem::take(&mut self.status);
        let paused = self.paused(now);
        let was_looking = std::mem::take(&mut self.looking);
        let mut present = HashMap::new();
        let mut looked_at = Vec::new();
        let mut new_shows = Vec::new();
        for (t, ws) in terminals(view) {
            let id = t.view.id;
            let status = t.view.status;
            present.insert(id, t.looking);
            self.looking.insert(id, t.looking);
            if t.looking && was_looking.get(&id) == Some(&false) {
                looked_at.push(id);
            }
            self.status.insert(id, status);
            if first || was.get(&id).copied().unwrap_or_default() == status {
                continue;
            }
            let wanted = match t.attention {
                AttentionView::Muted => false,
                AttentionView::Watched => status != StatusView::Idle,
                _ => status_enabled(status, s),
            };
            let seen = t.looking && s.when == NotifyWhen::Unfocused;
            // One event, one notification: the program notification covers a single Needs-you.
            let same_event = status == StatusView::NeedsYou
                && self
                    .last_program
                    .remove(&id)
                    .is_some_and(|at| now.saturating_duration_since(at) < PROGRAM_WINDOW);
            if wanted && s.enabled && !paused && !seen && !same_event {
                let (summary, body) = notification_text(
                    &t.title,
                    label(status),
                    t.view.status_msg.as_deref(),
                    ws,
                    self.markup,
                );
                new_shows.push(id);
                out.push(NotifyAction::Show {
                    term: id,
                    summary,
                    body,
                    urgency: 1,
                    expiry: if status == StatusView::NeedsYou {
                        Expiry::Never
                    } else {
                        Expiry::ServiceDefault
                    },
                });
            }
        }
        // Withdraw what the user has just looked at (looking going false to true, whatever `when` or the program's
        // occasion) and what has no terminal. A notification shown while looking stays until the user looks away
        // and back.
        let mut closing: Vec<u32> = self
            .on_screen
            .iter()
            .filter(|(_, term)| !present.contains_key(term) || looked_at.contains(term))
            .map(|(id, _)| *id)
            .collect();
        closing.sort_unstable();
        for id in closing {
            self.on_screen.remove(&id);
            out.insert(0, NotifyAction::Close(id));
        }
        // Shows still on their way for a withdrawn terminal are closed when they arrive; this view's own shows
        // were decided after the withdrawal.
        for (term, n) in &self.in_flight {
            if !present.contains_key(term) || looked_at.contains(term) {
                self.doomed.insert(*term, *n);
            }
        }
        for term in new_shows {
            *self.in_flight.entry(term).or_default() += 1;
        }
        self.last_program.retain(|t, _| present.contains_key(t));
        out
    }

    /// Takes a notification a program raised (OSC 9, 99 or 777). It needs `program` and `enabled`, an unmuted terminal
    /// in `view`, and that the terminal is not looked at, unless `when = Always` or the program asked for
    /// `Occasion::Always`.
    pub fn on_program(
        &mut self,
        n: &NotificationView,
        view: &OverviewView,
        s: &NotificationSettings,
        now: Instant,
    ) -> Vec<NotifyAction> {
        let Some((t, ws)) = terminals(view).find(|(t, _)| t.view.id == n.term) else {
            return Vec::new();
        };
        let always = n.occasion == Some(OccasionView::Always) || s.when == NotifyWhen::Always;
        if !s.enabled
            || !s.program
            || t.attention == AttentionView::Muted
            || self.paused(now)
            || (t.looking && !always)
        {
            return Vec::new();
        }
        let own = n.title.as_deref().unwrap_or_default();
        let title = if clean(own, MAX_SUMMARY).is_empty() {
            &t.title
        } else {
            own
        };
        let (summary, body) = notification_text(title, "", Some(&n.body), ws, self.markup);
        let urgency = match n.urgency {
            Some(UrgencyView::Low) => 0,
            Some(UrgencyView::Critical) => 2,
            _ => 1,
        };
        self.last_program.insert(n.term, now);
        *self.in_flight.entry(n.term).or_default() += 1;
        vec![NotifyAction::Show {
            term: n.term,
            summary,
            body,
            urgency,
            expiry: Expiry::ServiceDefault,
        }]
    }

    /// Records the service's `id` for a notification shown for `term`.
    ///
    /// Returns false when the terminal's notifications were withdrawn (looked at, ended, cleared) while this one
    /// was on its way: the caller closes it at once, and it is not tracked. Shows are reported in the order they
    /// were decided.
    pub fn shown(&mut self, term: TerminalId, id: u32) -> bool {
        self.settle(term);
        if let Some(d) = self.doomed.get_mut(&term) {
            *d -= 1;
            if *d == 0 {
                self.doomed.remove(&term);
            }
            return false;
        }
        self.on_screen.insert(id, term);
        true
    }

    /// Reports that a show for `term` was never made (the service failed or dropped it), in the order shows were
    /// decided.
    pub fn show_failed(&mut self, term: TerminalId) {
        self.settle(term);
        if let Some(d) = self.doomed.get_mut(&term) {
            *d -= 1;
            if *d == 0 {
                self.doomed.remove(&term);
            }
        }
    }

    /// One in-flight show of `term` is settled.
    fn settle(&mut self, term: TerminalId) {
        if let Some(n) = self.in_flight.get_mut(&term) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.in_flight.remove(&term);
            }
        }
    }

    /// Forgets a notification the service closed or the user dismissed.
    pub fn closed(&mut self, id: u32) {
        self.on_screen.remove(&id);
    }

    /// The terminal the notification `id` is about, if it is on screen.
    pub fn term_of(&self, id: u32) -> Option<TerminalId> {
        self.on_screen.get(&id).copied()
    }

    /// Closes every notification on screen; those still on their way are closed when they arrive
    /// ([`NotifyPolicy::shown`] returns false for them).
    pub fn clear_all(&mut self) -> Vec<NotifyAction> {
        self.doomed.clone_from(&self.in_flight);
        let mut ids: Vec<u32> = self.on_screen.drain().map(|(id, _)| id).collect();
        ids.sort_unstable();
        ids.into_iter().map(NotifyAction::Close).collect()
    }

    /// Forgets every notification on screen without closing it, and returns their ids, sorted: the server that
    /// issued them has been replaced, and they mean nothing to the one that replaced it (the caller may still
    /// close them at the server that issued them). Shows in flight are unaffected (they report their ids, from
    /// whichever server answered, when the worker has them).
    pub fn forget_on_screen(&mut self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.on_screen.drain().map(|(id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

    /// Forgets every show still in flight: the service that would have reported them is gone. What was on
    /// screen is the caller's to close ([`NotifyPolicy::clear_all`]).
    pub fn abandon_in_flight(&mut self) {
        self.in_flight.clear();
        self.doomed.clear();
    }

    /// Pauses notifications until `until`; `None` resumes. Events during a pause are dropped, not queued.
    pub fn pause_until(&mut self, until: Option<Instant>) {
        self.paused_until = until;
    }

    /// Whether notifications are paused at `now`.
    pub fn paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|u| now < u)
    }
}

/// Bidi controls (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) and zero-width characters (U+200B to
/// U+200D, U+2060, U+FEFF): invisible, and able to make text read as something else.
fn is_spoofing(c: char) -> bool {
    matches!(
        c,
        '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Makes `s` safe to show: control and spoofing characters dropped (line breaks and tabs become spaces), at most `max` characters
/// with `…` marking a cut.
pub(crate) fn clean(s: &str, max: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| !c.is_control() && !is_spoofing(c))
        .take(max + 1)
        .collect();
    if out.chars().count() > max {
        out = out.chars().take(max).collect();
        out.push('…');
    }
    out
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The summary and body of a notification. The summary is `title` as plain text; the body is `label`, the message
/// when there is one, then the workspace name `ws`, one per line (an empty `label` is left out). Terminal output
/// may be hostile: control characters are stripped and lengths capped, and `&`, `<` and `>` in the body are
/// escaped only when `markup` says the service renders it.
pub fn notification_text(
    title: &str,
    label: &str,
    msg: Option<&str>,
    ws: &str,
    markup: bool,
) -> (String, String) {
    let mut summary = clean(title, MAX_SUMMARY);
    if summary.is_empty() {
        "Jetty".clone_into(&mut summary);
    }
    let mut lines = Vec::new();
    if !label.is_empty() {
        lines.push(label.to_owned());
    }
    if let Some(m) = msg.map(|m| clean(m, MAX_MESSAGE)).filter(|m| !m.is_empty()) {
        lines.push(m);
    }
    lines.push(clean(ws, MAX_WORKSPACE));
    let body = lines.join("\n");
    (summary, if markup { escape(&body) } else { body })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::assert_is_empty,
        clippy::many_single_char_names,
        clippy::similar_names,
        clippy::items_after_statements
    )]
    use super::*;
    use crate::fixtures::{muted, one, term, tid, with};
    use jetty_protocol::{
        AttentionView, NotificationView, OccasionView, OverviewTerminal, StatusView, UrgencyView,
    };
    use std::time::Duration;

    fn settings() -> NotificationSettings {
        NotificationSettings::default()
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    fn shows(a: &[NotifyAction]) -> Vec<&NotifyAction> {
        a.iter()
            .filter(|x| matches!(x, NotifyAction::Show { .. }))
            .collect()
    }

    fn primed(status: StatusView) -> (NotifyPolicy, Instant) {
        let t0 = Instant::now();
        let mut p = NotifyPolicy::new();
        assert!(
            p.on_view(&one(vec![term(1, status)]), &settings(), t0)
                .is_empty()
        );
        (p, t0)
    }

    fn program(term: u64, title: Option<&str>, body: &str) -> NotificationView {
        let mut n = NotificationView::default();
        n.term = tid(term);
        n.title = title.map(Into::into);
        n.body = body.into();
        n
    }

    #[test]
    fn first_view_primes_without_notifying() {
        let mut p = NotifyPolicy::new();
        let a = p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            Instant::now(),
        );
        assert!(a.is_empty());
    }

    #[test]
    fn transition_into_an_enabled_state_notifies() {
        let (mut p, t0) = primed(StatusView::Working);
        let a = p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 10),
        );
        assert_eq!(a.len(), 1);
        let NotifyAction::Show {
            term: id,
            summary,
            body,
            urgency,
            expiry,
        } = &a[0]
        else {
            panic!("{a:?}")
        };
        assert_eq!(*id, tid(1));
        assert_eq!(summary, "t1");
        assert!(body.starts_with("Needs you"), "{body}");
        // Normal urgency, never expiring: it waits until the user looks.
        assert_eq!(*urgency, 1);
        assert_eq!(*expiry, Expiry::Never);
        // Done with `done = false` shows nothing.
        let mut s = settings();
        s.done = false;
        assert!(
            p.on_view(&one(vec![term(1, StatusView::Done)]), &s, at(t0, 20))
                .is_empty()
        );
    }

    #[test]
    fn events_stack() {
        let (mut p, t0) = primed(StatusView::Working);
        let a = p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        assert_eq!(shows(&a).len(), 1);
        p.shown(tid(1), 10);
        assert!(
            p.on_view(
                &one(vec![term(1, StatusView::Working)]),
                &settings(),
                at(t0, 2)
            )
            .is_empty()
        );
        let a = p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 3),
        );
        assert_eq!(shows(&a).len(), 1);
        p.shown(tid(1), 11);
        assert_eq!(p.term_of(10), Some(tid(1)));
        assert_eq!(p.term_of(11), Some(tid(1)));
        p.closed(10);
        assert_eq!(p.term_of(10), None);
    }

    #[test]
    fn looking_suppresses_and_never_fires_later() {
        let (mut p, t0) = primed(StatusView::Working);
        let looked = with(term(1, StatusView::NeedsYou), |t| t.looking = true);
        assert!(
            p.on_view(&one(vec![looked]), &settings(), at(t0, 1))
                .is_empty()
        );
        // Looking stops; the state is unchanged, so nothing fires.
        assert!(
            p.on_view(
                &one(vec![term(1, StatusView::NeedsYou)]),
                &settings(),
                at(t0, 2)
            )
            .is_empty()
        );
        // `when = Always` ignores looking.
        let mut s = settings();
        s.when = NotifyWhen::Always;
        let looked = with(term(1, StatusView::Failed), |t| t.looking = true);
        assert_eq!(
            shows(&p.on_view(&one(vec![looked]), &s, at(t0, 3))).len(),
            1
        );
    }

    #[test]
    fn looking_withdraws_all_of_a_terminals_notifications() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        p.shown(tid(1), 5);
        p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 2),
        );
        p.shown(tid(1), 6);
        let looked = with(term(1, StatusView::Failed), |t| t.looking = true);
        let mut a = p.on_view(&one(vec![looked]), &settings(), at(t0, 3));
        a.sort_by_key(|x| format!("{x:?}"));
        assert_eq!(a, vec![NotifyAction::Close(5), NotifyAction::Close(6)]);
    }

    #[test]
    fn ended_terminal_withdraws_all() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        p.shown(tid(1), 5);
        let a = p.on_view(
            &one(vec![term(2, StatusView::Idle)]),
            &settings(),
            at(t0, 2),
        );
        assert_eq!(a, vec![NotifyAction::Close(5)]);
    }

    #[test]
    fn muted_never_notifies_watched_always_does() {
        let (mut p, t0) = primed(StatusView::Idle);
        let m = with(term(1, StatusView::NeedsYou), muted());
        assert!(p.on_view(&one(vec![m]), &settings(), at(t0, 1)).is_empty());
        let w = with(term(1, StatusView::NewOutput), |t| {
            t.attention = AttentionView::Watched;
        });
        let a = p.on_view(&one(vec![w]), &settings(), at(t0, 2));
        let NotifyAction::Show { body, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert!(body.starts_with("New output"), "{body}");
        // Normal with the switch off stays quiet.
        let n = term(1, StatusView::Working);
        assert!(p.on_view(&one(vec![n]), &settings(), at(t0, 3)).is_empty());
    }

    #[test]
    fn only_needs_you_never_expires() {
        let (mut p, t0) = primed(StatusView::Working);
        let a = p.on_view(
            &one(vec![term(1, StatusView::Done)]),
            &settings(),
            at(t0, 10),
        );
        assert!(
            matches!(
                &a[..],
                [NotifyAction::Show {
                    expiry: Expiry::ServiceDefault,
                    urgency: 1,
                    ..
                }]
            ),
            "{a:?}"
        );
        let v = one(vec![term(1, StatusView::Done)]);
        let a = p.on_program(&program(1, None, "x"), &v, &settings(), at(t0, 20));
        assert!(
            matches!(
                &a[..],
                [NotifyAction::Show {
                    expiry: Expiry::ServiceDefault,
                    ..
                }]
            ),
            "{a:?}"
        );
    }

    #[test]
    fn program_notification_shows_with_its_title() {
        let (mut p, t0) = primed(StatusView::Working);
        let v = one(vec![term(1, StatusView::Working)]);
        let a = p.on_program(&program(1, Some("Build"), "ok"), &v, &settings(), t0);
        let NotifyAction::Show {
            summary,
            body,
            urgency,
            ..
        } = &a[0]
        else {
            panic!("{a:?}")
        };
        assert_eq!(summary, "Build");
        assert_eq!(body, "ok\nw");
        assert_eq!(*urgency, 1);
        let a = p.on_program(&program(1, None, "x"), &v, &settings(), t0);
        let NotifyAction::Show { summary, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(summary, "t1");
    }

    #[test]
    fn program_respects_mute_looking_and_setting() {
        let (mut p, t0) = primed(StatusView::Idle);
        let n = program(1, Some("a"), "b");
        let m = one(vec![with(term(1, StatusView::Idle), muted())]);
        assert!(p.on_program(&n, &m, &settings(), t0).is_empty());
        let l = one(vec![with(term(1, StatusView::Idle), |t| t.looking = true)]);
        assert!(p.on_program(&n, &l, &settings(), t0).is_empty());
        let mut s = settings();
        s.when = NotifyWhen::Always;
        assert_eq!(p.on_program(&n, &l, &s, t0).len(), 1);
        let plain = one(vec![term(1, StatusView::Idle)]);
        let mut s = settings();
        s.program = false;
        assert!(p.on_program(&n, &plain, &s, t0).is_empty());
        // Unknown terminal: nothing to attribute it to.
        assert!(
            p.on_program(&program(9, None, "x"), &plain, &settings(), t0)
                .is_empty()
        );
    }

    #[test]
    fn program_always_overrides_looking() {
        let (mut p, t0) = primed(StatusView::Idle);
        let l = one(vec![with(term(1, StatusView::Idle), |t| t.looking = true)]);
        let mut n = program(1, Some("a"), "b");
        n.occasion = Some(OccasionView::Always);
        assert_eq!(p.on_program(&n, &l, &settings(), t0).len(), 1);
        for o in [OccasionView::Unfocused, OccasionView::Invisible] {
            n.occasion = Some(o);
            assert!(p.on_program(&n, &l, &settings(), t0).is_empty());
        }
        // Still never for a muted terminal.
        n.occasion = Some(OccasionView::Always);
        let m = one(vec![with(term(1, StatusView::Idle), muted())]);
        assert!(p.on_program(&n, &m, &settings(), t0).is_empty());
    }

    #[test]
    fn program_urgency_maps() {
        let (mut p, t0) = primed(StatusView::Idle);
        let v = one(vec![term(1, StatusView::Idle)]);
        let mut got = Vec::new();
        for u in [
            Some(UrgencyView::Low),
            Some(UrgencyView::Normal),
            None,
            Some(UrgencyView::Critical),
        ] {
            let mut n = program(1, Some("a"), "b");
            n.urgency = u;
            let a = p.on_program(&n, &v, &settings(), t0);
            let NotifyAction::Show { urgency, .. } = &a[0] else {
                panic!("{a:?}")
            };
            got.push(*urgency);
        }
        assert_eq!(got, [0, 1, 1, 2]);
    }

    #[test]
    fn program_then_needs_you_is_one_notification() {
        for (gap, expect) in [(1000, 1), (3000, 2)] {
            let (mut p, t0) = primed(StatusView::Working);
            let v = one(vec![term(1, StatusView::Working)]);
            let mut n = program(1, Some("a"), "b");
            n.occasion = None;
            let mut total = shows(&p.on_program(&n, &v, &settings(), t0)).len();
            let a = p.on_view(
                &one(vec![term(1, StatusView::NeedsYou)]),
                &settings(),
                at(t0, gap),
            );
            total += shows(&a).len();
            assert_eq!(total, expect, "gap {gap}");
        }
    }

    #[test]
    fn pause_drops_events_and_resume_restores() {
        let (mut p, t0) = primed(StatusView::Idle);
        p.pause_until(Some(at(t0, 1000)));
        assert!(p.paused(at(t0, 500)));
        assert!(!p.paused(at(t0, 1000)));
        let a = p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 500),
        );
        assert!(a.is_empty());
        let v = one(vec![term(1, StatusView::NeedsYou)]);
        assert!(
            p.on_program(&program(1, None, "x"), &v, &settings(), at(t0, 500))
                .is_empty()
        );
        // The consumed event is not replayed on resume.
        p.pause_until(None);
        assert!(!p.paused(at(t0, 500)));
        assert!(p.on_view(&v, &settings(), at(t0, 600)).is_empty());
        let a = p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 700),
        );
        assert_eq!(shows(&a).len(), 1);
    }

    #[test]
    fn clear_all_closes_everything() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        p.shown(tid(1), 3);
        p.shown(tid(2), 4);
        let mut a = p.clear_all();
        a.sort_by_key(|x| format!("{x:?}"));
        assert_eq!(a, vec![NotifyAction::Close(3), NotifyAction::Close(4)]);
        assert!(p.clear_all().is_empty());
    }

    #[test]
    fn disabled_notifies_nothing() {
        let (mut p, t0) = primed(StatusView::Working);
        let mut s = settings();
        s.enabled = false;
        assert!(
            p.on_view(&one(vec![term(1, StatusView::NeedsYou)]), &s, at(t0, 1))
                .is_empty()
        );
        let v = one(vec![term(1, StatusView::NeedsYou)]);
        assert!(
            p.on_program(&program(1, Some("a"), "b"), &v, &s, at(t0, 1))
                .is_empty()
        );
    }

    #[test]
    fn text_is_plain_capped_and_escaped() {
        let (s, b) = notification_text(
            "a<b>&\x1b[31m",
            "Needs you",
            Some("a<b>&\x1b[31m"),
            "ws",
            true,
        );
        assert_eq!(s, "a<b>&[31m", "the summary is plain text");
        assert_eq!(b, "Needs you\na&lt;b&gt;&amp;[31m\nws");
        let (s, b) = notification_text(
            "a<b>&\x1b[31m",
            "Needs you",
            Some("a<b>&\x1b[31m"),
            "ws",
            false,
        );
        assert_eq!(s, "a<b>&[31m");
        assert_eq!(b, "Needs you\na<b>&[31m\nws");
        let long = "x".repeat(5000);
        let (_, b) = notification_text("t", "Done", Some(&long), "ws", true);
        let msg = b.lines().nth(1).unwrap_or_default();
        assert_eq!(msg.chars().count(), 201);
        assert!(msg.ends_with('…'));
        assert_eq!(b.lines().last(), Some("ws"));
        let (_, b) = notification_text("t", "Done", None, "ws", true);
        assert_eq!(b, "Done\nws");
    }

    #[test]
    fn spoofing_characters_never_reach_a_label_or_a_body() {
        let all = "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\
                   \u{200b}\u{200c}\u{200d}\u{2060}\u{feff}";
        assert_eq!(clean(all, 60), "");
        assert_eq!(clean("a\u{2028}b\u{2029}c", 60), "a b c");
        let spaced: String = "x"
            .chars()
            .cycle()
            .take(60)
            .flat_map(|c| [c, '\u{202e}', '\u{200b}'])
            .collect();
        assert_eq!(
            clean(&spaced, 60),
            "x".repeat(60),
            "controls do not count toward the cap"
        );
        let (s, b) = notification_text(all, "Needs you", Some(all), &format!("w{all}s"), false);
        assert_eq!(s, "Jetty", "an empty summary falls back");
        assert_eq!(b, "Needs you\nws");
        // A program's own title of only such characters falls back to the terminal's title.
        let (mut p, t0) = primed(StatusView::Working);
        let v = one(vec![term(1, StatusView::Working)]);
        let a = p.on_program(&program(1, Some(all), "ok"), &v, &settings(), t0);
        let NotifyAction::Show { summary, body, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert!(!summary.is_empty(), "the fallback title is used");
        assert!(!summary.contains('\u{202e}') && !body.contains('\u{200b}'));
        let a = p.on_program(
            &program(1, Some("Bu\u{202e}ild"), "o\u{200d}k"),
            &v,
            &settings(),
            t0,
        );
        let NotifyAction::Show { summary, body, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(summary, "Build");
        assert!(body.starts_with("ok"), "{body}");
    }

    #[test]
    fn look_edge_withdraws_even_when_always() {
        let (mut p, t0) = primed(StatusView::Working);
        let mut s = settings();
        s.when = NotifyWhen::Always;
        p.on_view(&one(vec![term(1, StatusView::NeedsYou)]), &s, at(t0, 1));
        p.shown(tid(1), 5);
        let looked = with(term(1, StatusView::NeedsYou), |t| t.looking = true);
        assert_eq!(
            p.on_view(&one(vec![looked.clone()]), &s, at(t0, 2)),
            vec![NotifyAction::Close(5)]
        );
        assert!(p.on_view(&one(vec![looked]), &s, at(t0, 3)).is_empty());
    }

    #[test]
    fn always_occasion_survives_until_the_user_looks_again() {
        let (mut p, t0) = primed(StatusView::Idle);
        let looked = one(vec![with(term(1, StatusView::Idle), |t| t.looking = true)]);
        // Looking before the notification arrives: no edge later while it stays looked at.
        p.on_view(&looked, &settings(), at(t0, 1));
        let mut n = program(1, Some("a"), "b");
        n.occasion = Some(OccasionView::Always);
        assert_eq!(p.on_program(&n, &looked, &settings(), at(t0, 2)).len(), 1);
        p.shown(tid(1), 8);
        assert!(p.on_view(&looked, &settings(), at(t0, 3)).is_empty());
        assert_eq!(p.term_of(8), Some(tid(1)));
        // Look away, then back: withdrawn.
        assert!(
            p.on_view(
                &one(vec![term(1, StatusView::Idle)]),
                &settings(),
                at(t0, 4)
            )
            .is_empty()
        );
        assert_eq!(
            p.on_view(&looked, &settings(), at(t0, 5)),
            vec![NotifyAction::Close(8)]
        );
    }

    #[test]
    fn summary_falls_back_to_terminal_title_then_jetty() {
        let (mut p, t0) = primed(StatusView::Idle);
        let v = one(vec![term(1, StatusView::Idle)]);
        let a = p.on_program(&program(1, Some("\x1b\x07"), "b"), &v, &settings(), t0);
        let NotifyAction::Show { summary, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(summary, "t1");
        let v = one(vec![with(term(1, StatusView::Idle), |t| t.title.clear())]);
        let a = p.on_program(&program(1, None, "b"), &v, &settings(), t0);
        let NotifyAction::Show { summary, .. } = &a[0] else {
            panic!("{a:?}")
        };
        assert_eq!(summary, "Jetty");
        assert_eq!(notification_text("", "Done", None, "w", false).0, "Jetty");
    }

    #[test]
    fn program_suppresses_one_needs_you_only() {
        let (mut p, t0) = primed(StatusView::Working);
        let v = view_two(StatusView::Working);
        assert_eq!(
            p.on_program(&program(1, Some("a"), "b"), &v, &settings(), t0)
                .len(),
            1
        );
        // Another terminal's Needs-you is not covered.
        let a = p.on_view(
            &view_two_status(StatusView::Working, StatusView::NeedsYou),
            &settings(),
            at(t0, 400),
        );
        assert_eq!(shows(&a).len(), 1);
        // This terminal's first Needs-you is; the next is not.
        let a = p.on_view(
            &view_two_status(StatusView::NeedsYou, StatusView::NeedsYou),
            &settings(),
            at(t0, 500),
        );
        assert!(shows(&a).is_empty());
        p.on_view(
            &view_two_status(StatusView::Working, StatusView::NeedsYou),
            &settings(),
            at(t0, 1000),
        );
        let a = p.on_view(
            &view_two_status(StatusView::NeedsYou, StatusView::NeedsYou),
            &settings(),
            at(t0, 1500),
        );
        assert_eq!(shows(&a).len(), 1);
    }

    fn view_two_status(a: StatusView, b: StatusView) -> OverviewView {
        one(vec![term(1, a), term(2, b)])
    }

    fn view_two(a: StatusView) -> OverviewView {
        view_two_status(a, StatusView::Working)
    }

    fn looking() -> impl FnOnce(&mut OverviewTerminal) {
        |t| t.looking = true
    }

    #[test]
    fn withdrawn_while_in_flight_is_closed_on_arrival() {
        // Looked at while the notification was on its way.
        let (mut p, t0) = primed(StatusView::Working);
        let a = p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        assert_eq!(shows(&a).len(), 1);
        let seen = one(vec![with(term(1, StatusView::NeedsYou), looking())]);
        assert!(
            p.on_view(&seen, &settings(), at(t0, 2)).is_empty(),
            "nothing known to close yet"
        );
        assert!(!p.shown(tid(1), 5), "it arrives withdrawn");
        assert_eq!(p.term_of(5), None);

        // Ended while the notification was on its way.
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        p.on_view(&one(vec![]), &settings(), at(t0, 2));
        assert!(!p.shown(tid(1), 6));

        // Cleared while on its way.
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        assert!(p.clear_all().is_empty());
        assert!(!p.shown(tid(1), 7));
    }

    #[test]
    fn a_show_decided_after_the_withdrawal_is_kept() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        let seen = one(vec![with(term(1, StatusView::NeedsYou), looking())]);
        p.on_view(&seen, &settings(), at(t0, 2));
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 3),
        );
        let a = p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 4),
        );
        assert_eq!(shows(&a).len(), 1);
        // The service reports in the order it showed them.
        assert!(!p.shown(tid(1), 1), "the first was withdrawn");
        assert!(p.shown(tid(1), 2), "the second came after");
        assert_eq!(p.term_of(2), Some(tid(1)));
    }

    #[test]
    fn a_failed_show_dooms_nothing_later() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        p.show_failed(tid(1));
        let seen = one(vec![with(term(1, StatusView::NeedsYou), looking())]);
        p.on_view(&seen, &settings(), at(t0, 2));
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 3),
        );
        p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 4),
        );
        assert!(
            p.shown(tid(1), 9),
            "nothing was in flight at the withdrawal"
        );
    }

    #[test]
    fn a_show_failed_after_clear_all_dooms_nothing_later() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        assert!(p.clear_all().is_empty());
        p.show_failed(tid(1));
        p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 2),
        );
        assert!(p.shown(tid(1), 9), "the cleared show was settled");
    }

    #[test]
    fn abandoned_shows_doom_nothing_later() {
        let (mut p, t0) = primed(StatusView::Working);
        p.on_view(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &settings(),
            at(t0, 1),
        );
        assert!(p.clear_all().is_empty());
        p.abandon_in_flight();
        p.on_view(
            &one(vec![term(1, StatusView::Failed)]),
            &settings(),
            at(t0, 2),
        );
        assert!(p.shown(tid(1), 9));
    }
}
