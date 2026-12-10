//! Pairing XDG activation tokens with the user actions they belong to.
//!
//! A desktop hands an activation token over in a message of its own, next to the action it was made for: a
//! notification server emits `ActivationToken(id, token)` and then `ActionInvoked(id, key)`; a tray host calls
//! `ProvideXdgActivationToken(token)` and then `Activate` or a menu `Event`. Some hosts never send one. A
//! [`Pairing`] joins the two: a token waits up to `keep` for its action, and an action waits up to `grace` for its
//! token, then goes on without one. It is pure: time comes in as arguments, so the windows are tested without
//! sleeping.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest activation token accepted, in bytes; the same cap as Jetty's wire protocol
/// (`jetty_protocol::MAX_ACTIVATION_TOKEN`, which this crate cannot depend on).
pub(crate) const MAX_ACTIVATION_TOKEN: usize = 256;
/// The most tokens held while they wait for their actions; past that the oldest is dropped.
const MAX_TOKENS: usize = 16;

/// Where time comes from: `Instant::now` in production, a hand-driven clock in tests.
pub(crate) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The system clock.
pub(crate) fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

/// Whether `token` may be passed on: 1 to [`MAX_ACTIVATION_TOKEN`] bytes of printable, non-space ASCII. This
/// crate's own rule (it refuses the empty token). D-Bus input is untrusted; a token that breaks it is dropped.
pub(crate) fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_ACTIVATION_TOKEN
        && token.bytes().all(|b| b.is_ascii_graphic())
}

/// An action and the token paired with it (`None`: none came in time).
pub(crate) type Paired<E> = (E, Option<String>);

/// Joins tokens to actions by key `K` (a notification id; `()` for a tray item); `E` is the action.
///
/// At most one action waits for its token. A new action, or [`Pairing::forget`] of its key, sends the waiting
/// one on without a token first, so actions come out in the order they went in.
pub(crate) struct Pairing<K, E> {
    /// How long a token waits for its action (`None`: until its key is forgotten or the token is pushed out).
    keep: Option<Duration>,
    /// How long an action waits for its token; zero sends it on at once.
    grace: Duration,
    tokens: VecDeque<(K, String, Instant)>,
    /// The action waiting for its token, and the last instant a token may still join it.
    waiting: Option<(K, E, Instant)>,
}

impl<K: PartialEq, E> Pairing<K, E> {
    pub(crate) fn new(keep: Option<Duration>, grace: Duration) -> Self {
        Self {
            keep,
            grace,
            tokens: VecDeque::new(),
            waiting: None,
        }
    }

    /// A token for `key` at `now`. It joins the waiting action of the same key (returned), or waits for one,
    /// replacing an older token of that key. An invalid token is dropped.
    pub(crate) fn token(&mut self, key: K, token: &str, now: Instant) -> Option<Paired<E>> {
        if !valid_token(token) {
            tracing::debug!(len = token.len(), "dropping an invalid activation token");
            return None;
        }
        if self
            .waiting
            .as_ref()
            .is_some_and(|(k, _, last)| *k == key && now <= *last)
        {
            return self
                .waiting
                .take()
                .map(|(_, action, _)| (action, Some(token.to_owned())));
        }
        self.tokens.retain(|(k, _, _)| *k != key);
        self.tokens.push_back((key, token.to_owned(), now));
        if self.tokens.len() > MAX_TOKENS {
            self.tokens.pop_front();
        }
        None
    }

    /// An action for `key` at `now`. Returns what is ready, in order: the action that was waiting (without a
    /// token), then this one with its token, or without one when `grace` is zero. Otherwise this one waits.
    pub(crate) fn action(&mut self, key: K, action: E, now: Instant) -> Vec<Paired<E>> {
        let mut ready: Vec<Paired<E>> = self
            .waiting
            .take()
            .map(|(_, waiting, _)| (waiting, None))
            .into_iter()
            .collect();
        if let Some(keep) = self.keep {
            self.tokens
                .retain(|(_, _, at)| now.saturating_duration_since(*at) <= keep);
        }
        if let Some(at) = self.tokens.iter().position(|(k, _, _)| *k == key) {
            let token = self.tokens.remove(at).map(|(_, token, _)| token);
            ready.push((action, token));
        } else if self.grace.is_zero() {
            ready.push((action, None));
        } else {
            self.waiting = Some((key, action, now + self.grace));
        }
        ready
    }

    /// Drops `key`'s token, and sends its waiting action on without one.
    pub(crate) fn forget(&mut self, key: &K) -> Option<Paired<E>> {
        self.tokens.retain(|(k, _, _)| k != key);
        if self.waiting.as_ref().is_some_and(|(k, _, _)| k == key) {
            return self.waiting.take().map(|(_, action, _)| (action, None));
        }
        None
    }

    /// The waiting action, without a token, once its grace has passed at `now`.
    pub(crate) fn expire(&mut self, now: Instant) -> Option<Paired<E>> {
        if self
            .waiting
            .as_ref()
            .is_some_and(|(_, _, last)| now > *last)
        {
            return self.waiting.take().map(|(_, action, _)| (action, None));
        }
        None
    }

    /// When [`Pairing::expire`] will next have something: just after the waiting action's grace ends (the grace
    /// includes its last instant, so a token arriving exactly then still joins).
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.waiting
            .as_ref()
            .map(|(_, _, last)| *last + Duration::from_millis(1))
    }
}

/// A clock tests move by hand.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ManualClock {
    start: Instant,
    offset: Arc<std::sync::Mutex<Duration>>,
}

#[cfg(test)]
impl ManualClock {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            offset: Arc::default(),
        }
    }

    /// Moves the clock forward by `by`.
    pub(crate) fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }

    pub(crate) fn clock(&self) -> Clock {
        let this = self.clone();
        Arc::new(move || this.start + *this.offset.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    /// Nothing ready.
    const NOTHING: Vec<Paired<&str>> = Vec::new();

    fn notifications() -> Pairing<u32, &'static str> {
        Pairing::new(None, 50 * MS)
    }

    fn tray() -> Pairing<(), &'static str> {
        Pairing::new(Some(100 * MS), Duration::ZERO)
    }

    #[test]
    fn tokens_are_printable_ascii_and_capped() {
        assert!(valid_token("abc-123_XYZ:/="));
        assert!(valid_token(&"a".repeat(MAX_ACTIVATION_TOKEN)));
        assert!(!valid_token(&"a".repeat(MAX_ACTIVATION_TOKEN + 1)));
        assert!(!valid_token(""));
        assert!(!valid_token("a b"));
        assert!(!valid_token("a\nb"));
        assert!(!valid_token("é"));
    }

    #[test]
    fn a_token_before_its_action_joins_it() {
        let t0 = Instant::now();
        let mut p = notifications();
        assert_eq!(p.token(7, "tok", t0), None);
        // Another id's action does not take it.
        let other = p.action(8, "eight", t0 + 10 * MS);
        assert_eq!(other, NOTHING, "the other action waits for its own token");
        assert_eq!(
            p.action(7, "seven", t0 + 20 * MS),
            vec![("eight", None), ("seven", Some("tok".to_owned()))]
        );
        // Taken once.
        assert_eq!(p.action(7, "again", t0 + 30 * MS), NOTHING);
        assert_eq!(p.expire(t0 + 81 * MS), Some(("again", None)));
    }

    #[test]
    fn a_token_within_the_grace_after_its_action_joins_it() {
        let t0 = Instant::now();
        let mut p = notifications();
        assert_eq!(p.action(7, "click", t0), NOTHING);
        assert_eq!(p.deadline(), Some(t0 + 51 * MS));
        assert_eq!(p.expire(t0 + 50 * MS), None);
        assert_eq!(
            p.token(7, "late", t0 + 50 * MS),
            Some(("click", Some("late".to_owned())))
        );
        assert_eq!(p.deadline(), None);
    }

    #[test]
    fn an_action_without_a_token_goes_on_after_the_grace() {
        let t0 = Instant::now();
        let mut p = notifications();
        assert_eq!(p.action(7, "click", t0), NOTHING);
        assert_eq!(p.expire(t0 + 51 * MS), Some(("click", None)));
        assert_eq!(p.expire(t0 + 60 * MS), None);
        // A token after that waits for the next action of its id.
        assert_eq!(p.token(7, "late", t0 + 60 * MS), None);
        assert_eq!(
            p.action(7, "next", t0 + 70 * MS),
            vec![("next", Some("late".to_owned()))]
        );
    }

    #[test]
    fn forgetting_a_key_drops_its_token_and_sends_its_action_on() {
        let t0 = Instant::now();
        let mut p = notifications();
        p.token(7, "tok", t0);
        assert_eq!(p.forget(&7), None);
        assert_eq!(p.action(7, "click", t0), NOTHING, "the token is gone");
        assert_eq!(p.forget(&8), None);
        assert_eq!(p.forget(&7), Some(("click", None)));
        assert_eq!(p.deadline(), None);
    }

    #[test]
    fn a_tray_token_keeps_for_100_ms_and_an_action_never_waits() {
        let t0 = Instant::now();
        let mut p = tray();
        assert_eq!(p.action((), "bare", t0), vec![("bare", None)]);
        p.token((), "tok", t0);
        assert_eq!(
            p.action((), "activate", t0 + 100 * MS),
            vec![("activate", Some("tok".to_owned()))]
        );
        p.token((), "stale", t0);
        assert_eq!(p.action((), "late", t0 + 101 * MS), vec![("late", None)]);
        // The stale token was dropped, not kept for the next action.
        assert_eq!(p.action((), "next", t0 + 102 * MS), vec![("next", None)]);
        // A newer token replaces an older one.
        p.token((), "old", t0 + 200 * MS);
        p.token((), "new", t0 + 210 * MS);
        assert_eq!(
            p.action((), "menu", t0 + 220 * MS),
            vec![("menu", Some("new".to_owned()))]
        );
        assert_eq!(p.deadline(), None);
    }

    #[test]
    fn invalid_tokens_are_dropped_and_held_tokens_are_capped() {
        let t0 = Instant::now();
        let mut p = notifications();
        assert_eq!(p.action(1, "click", t0), NOTHING);
        assert_eq!(p.token(1, "bad token", t0), None, "dropped, not paired");
        assert_eq!(p.expire(t0 + 51 * MS), Some(("click", None)));
        for id in 0..=u32::try_from(MAX_TOKENS).unwrap() {
            p.token(id, "tok", t0);
        }
        // The oldest (id 0) was pushed out; the newest is held.
        p.action(0, "zero", t0);
        assert_eq!(p.expire(t0 + 51 * MS), Some(("zero", None)));
        let last = u32::try_from(MAX_TOKENS).unwrap();
        assert_eq!(
            p.action(last, "last", t0),
            vec![("last", Some("tok".to_owned()))]
        );
    }
}
