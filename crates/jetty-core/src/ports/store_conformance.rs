//! The contract every store port implementation must meet: [`SessionStore`], [`ConsentStore`],
//! [`ClientStateStore`] and [`LayoutStore`].
//!
//! These are test helpers: they panic (assert) on a violation, which is their purpose. They exist under
//! `cfg(test)` and the `conformance` feature, for adapter crates' own tests. The contract is the rustdoc on
//! the traits; each suite checks its thread-free, storage-independent clauses:
//!
//! - a new store loads empty (or the default) without error;
//! - two loads in a row agree;
//! - after `save`, a [`Retention::Keeps`] store loads exactly what was saved, in order, and a
//!   [`Retention::Discards`] store (a null object) loads what it loaded before;
//! - a second `save` replaces the first;
//! - saving nothing empties the store.
//!
//! A discarding store may start non-empty (a fake preloaded for a test), so the first clause is checked for
//! keeping stores only.

#![allow(
    clippy::expect_used,
    reason = "a test helper: it panics on a contract violation, by design"
)]

use crate::time::UnixSeconds;
use std::fmt::Debug;

use super::{ClientStateStore, ConsentState, ConsentStore, LayoutStore, SessionStore, StoreError};
use crate::agent::{AdapterId, AgentSessionId};
use crate::client_state::{
    ClientState, DEFAULT_SCRATCH_HEIGHT, MAX_SCRATCH_HEIGHT, MIN_SCRATCH_HEIGHT,
};
use crate::context::RepoId;
use crate::ids::SessionId;
use crate::layout::SplitDir;
use crate::saved::{SavedAgent, SavedLayout, SavedPane, SavedTab, SavedTerminal, SavedWorkspace};
use crate::session::{AgentSessionRef, RECENTLY_CLOSED_CAP, SessionRecord};

/// What a store does with what it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retention {
    /// It stores what `save` is given and loads it back.
    Keeps,
    /// It drops what `save` is given (a null object): `load` never changes. A new one loads empty.
    Discards,
    /// As [`Retention::Discards`], but it starts with content of its own (a fake preloaded for a test), so
    /// the first load is not required to be empty.
    DiscardsPreloaded,
}

/// The suites' shared engine: `empty` is what a store with nothing in it loads, `samples` are values to save
/// in turn (a long one before a shorter one, so that a store that appends is caught).
fn check<T: Clone + Debug + PartialEq>(
    load: &dyn Fn() -> Result<T, StoreError>,
    save: &dyn Fn(&T) -> Result<(), StoreError>,
    empty: &T,
    samples: &[T],
    retention: Retention,
) {
    let first = load().unwrap_or_else(|e| panic!("a new store must load without error: {e}"));
    if retention != Retention::DiscardsPreloaded {
        assert_eq!(&first, empty, "a new store must load empty");
    }
    assert_eq!(
        load().expect("second load"),
        first,
        "two loads in a row must agree"
    );

    for (n, sample) in samples.iter().enumerate() {
        save(sample).unwrap_or_else(|e| panic!("save must succeed: {e}"));
        for _ in 0..2 {
            let got = load().unwrap_or_else(|e| panic!("load after save must succeed: {e}"));
            match (retention, n) {
                (Retention::Keeps, 0) => assert_eq!(
                    &got, sample,
                    "a keeping store must load exactly what was saved, in order"
                ),
                (Retention::Keeps, _) => assert_eq!(
                    &got, sample,
                    "a second save must replace the first, not add to it"
                ),
                _ => assert_eq!(
                    &got, &first,
                    "a discarding store must not change what it loads when it saves"
                ),
            }
        }
    }

    save(empty).unwrap_or_else(|e| panic!("saving nothing must succeed: {e}"));
    let after = load().unwrap_or_else(|e| panic!("load after saving nothing must succeed: {e}"));
    if retention == Retention::Keeps {
        assert_eq!(&after, empty, "saving nothing must empty a keeping store");
    } else {
        assert_eq!(
            &after, &first,
            "a discarding store must load what it loaded before, after saving nothing"
        );
    }
}

/// A record with every optional field set, text a store might mangle, and the largest time.
fn full_record(id: u64) -> SessionRecord {
    SessionRecord {
        id: SessionId::from(id),
        cwd: Some("/home/user/my project/\u{e9}t\u{e9}".to_owned()),
        title: "\"quoted\" \\ back\\slash \u{2713} \u{1F680} title".to_owned(),
        closed_at_unix: UnixSeconds(u64::MAX),
        last_command: Some("cargo test --workspace -- --nocapture".to_owned()),
        agent: Some(AgentSessionRef {
            adapter: AdapterId::new("claude-code").expect("adapter id"),
            session: AgentSessionId::new("0f3c-ab 12~").expect("valid session id"),
        }),
        profile: Some("work".to_owned()),
    }
}

/// A record with no optional field, an empty title and the smallest time.
fn bare_record(id: u64) -> SessionRecord {
    SessionRecord {
        id: SessionId::from(id),
        cwd: None,
        title: String::new(),
        closed_at_unix: UnixSeconds(0),
        last_command: None,
        agent: None,
        profile: None,
    }
}

/// `n` records whose ids and times do not ascend, so a store that sorts is caught.
fn scattered(n: usize) -> Vec<SessionRecord> {
    (0..n)
        .map(|i| {
            let id = (i as u64 * 37) % 101 + 1;
            let mut r = if i % 3 == 0 {
                full_record(id)
            } else {
                bare_record(id)
            };
            r.closed_at_unix = UnixSeconds((i as u64 * 7919) % 1009);
            r.title = format!("terminal {i}");
            r
        })
        .collect()
}

/// Asserts that the stores `new` makes meet the [`SessionStore`] contract. `new` makes a store with nothing
/// in it each time it is called; a caller that needs a folder keeps it alive in the closure.
///
/// # Panics
/// On any contract violation.
pub fn session_store_conformance<S: SessionStore>(
    mut new: impl FnMut() -> S,
    retention: Retention,
) {
    let store = new();
    let samples = vec![
        scattered(RECENTLY_CLOSED_CAP),
        vec![full_record(9), bare_record(2)],
        vec![bare_record(5)],
        vec![bare_record(7), full_record(3), bare_record(5)],
    ];
    check(
        &|| store.load(),
        &|v| store.save(v),
        &Vec::new(),
        &samples,
        retention,
    );
}

/// Asserts that the stores `new` makes meet the [`ConsentStore`] contract. See [`session_store_conformance`].
///
/// # Panics
/// On any contract violation.
pub fn consent_store_conformance<S: ConsentStore>(
    mut new: impl FnMut() -> S,
    retention: Retention,
) {
    let store = new();
    let id = |s: &str| AdapterId::new(s).expect("valid adapter id");
    let samples = vec![
        vec![
            (id("zeta"), ConsentState::Never),
            (
                AdapterId::new("claude-code").expect("adapter id"),
                ConsentState::Added,
            ),
            (id("codex"), ConsentState::Never),
            (AdapterId::generic(), ConsentState::Added),
            (id(&"a".repeat(64)), ConsentState::Added),
        ],
        vec![(id("codex"), ConsentState::Added)],
        vec![(id("codex"), ConsentState::Never)],
    ];
    check(
        &|| store.load(),
        &|v| store.save(v),
        &Vec::new(),
        &samples,
        retention,
    );
}

/// Asserts that the stores `new` makes meet the [`ClientStateStore`] contract. A new store loads the default.
/// See [`session_store_conformance`].
///
/// # Panics
/// On any contract violation.
pub fn client_state_store_conformance<S: ClientStateStore>(
    mut new: impl FnMut() -> S,
    retention: Retention,
) {
    let store = new();
    let at = |h: f32| ClientState::default().with_scratch_height(h);
    let samples = vec![
        at(MAX_SCRATCH_HEIGHT),
        at(MIN_SCRATCH_HEIGHT),
        at(0.5),
        at(DEFAULT_SCRATCH_HEIGHT - 0.123_456_79),
    ];
    check(
        &|| store.load(),
        &|v| store.save(v),
        &ClientState::default(),
        &samples,
        retention,
    );
}

/// A terminal with every field set, text a store might mangle.
fn full_terminal() -> SavedTerminal {
    SavedTerminal {
        cwd: Some("/home/user/my project/\u{e9}t\u{e9}".to_owned()),
        title: "\"quoted\" \\ back\\slash \u{2713} \u{1F680} title".to_owned(),
        profile: Some("work".to_owned()),
        command: vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "echo 'hi'; exec sh".to_owned(),
        ],
        agent: Some(SavedAgent {
            adapter: AdapterId::new("claude-code").expect("adapter id"),
            session: Some(AgentSessionId::new("0f3c-ab 12~").expect("valid session id")),
        }),
        running: Some("cargo test --workspace -- --nocapture".to_owned()),
        held: Some("make watch".to_owned()),
    }
}

/// A workspace named `name` with `tabs` single-terminal tabs, the first a split of a full and a bare terminal.
fn saved_workspace(name: &str, tabs: usize) -> SavedWorkspace {
    let leaf = |t| SavedPane::Leaf(t);
    let split = SavedPane::Split {
        dir: SplitDir::Down,
        ratio: 0.25,
        a: Box::new(leaf(full_terminal())),
        b: Box::new(leaf(SavedTerminal::default())),
    };
    let mut all = vec![SavedTab {
        tree: split,
        focused: 1,
        custom_title: Some("servers".to_owned()),
    }];
    all.extend((1..tabs).map(|i| SavedTab {
        tree: leaf(SavedTerminal {
            title: format!("terminal {i}"),
            ..SavedTerminal::default()
        }),
        focused: 0,
        custom_title: None,
    }));
    SavedWorkspace {
        name: name.to_owned(),
        renamed: tabs.is_multiple_of(2),
        repo: Some(RepoId::new("/w/.git".to_owned())),
        active_tab: tabs - 1,
        tabs: all,
        scratch: Some(full_terminal()),
    }
}

/// Asserts that the stores `new` makes meet the [`LayoutStore`] contract. A new store loads an empty layout.
/// See [`session_store_conformance`].
///
/// # Panics
/// On any contract violation.
pub fn layout_store_conformance<S: LayoutStore>(mut new: impl FnMut() -> S, retention: Retention) {
    let store = new();
    let layout = |ws: Vec<SavedWorkspace>| SavedLayout { workspaces: ws };
    let samples = vec![
        layout(vec![
            saved_workspace("zeta", 5),
            saved_workspace("alpha", 2),
            saved_workspace("mid", 1),
        ]),
        layout(vec![saved_workspace("alpha", 1)]),
        layout(vec![
            saved_workspace("beta", 3),
            saved_workspace("alpha", 1),
        ]),
    ];
    check(
        &|| store.load(),
        &|v| store.save(v),
        &SavedLayout::default(),
        &samples,
        retention,
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// How a deliberately wrong store misbehaves.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        None,
        Appends,
        Reorders,
        FailsFirstLoad,
        StartsFull,
        Preloaded,
        LoadsDrift,
        IgnoresEmptySave,
        DiscardsButChanges,
    }

    struct Bad {
        fault: Fault,
        items: Mutex<Vec<SessionRecord>>,
        loads: Mutex<u32>,
    }

    impl Bad {
        fn new(fault: Fault) -> Self {
            let items = if matches!(fault, Fault::StartsFull | Fault::Preloaded) {
                vec![bare_record(1)]
            } else {
                Vec::new()
            };
            Self {
                fault,
                items: Mutex::new(items),
                loads: Mutex::new(0),
            }
        }
    }

    impl SessionStore for Bad {
        fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
            let mut loads = self.loads.lock().unwrap();
            *loads += 1;
            match self.fault {
                Fault::FailsFirstLoad if *loads == 1 => {
                    Err(StoreError::Corrupt("first load".to_owned()))
                }
                Fault::LoadsDrift if *loads == 2 => Ok(vec![bare_record(1)]),
                _ => Ok(self.items.lock().unwrap().clone()),
            }
        }

        fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError> {
            let mut held = self.items.lock().unwrap();
            match self.fault {
                Fault::Appends => held.extend_from_slice(items),
                Fault::Reorders => {
                    held.clear();
                    held.extend(items.iter().rev().cloned());
                }
                Fault::IgnoresEmptySave if items.is_empty() => {}
                Fault::Preloaded => {}
                Fault::DiscardsButChanges => *held = vec![bare_record(8)],
                _ => *held = items.to_vec(),
            }
            Ok(())
        }
    }

    fn run(fault: Fault, retention: Retention) {
        session_store_conformance(|| Bad::new(fault), retention);
    }

    #[test]
    fn a_correct_keeping_store_passes() {
        run(Fault::None, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "a second save must replace")]
    fn a_store_that_appends_is_caught() {
        run(Fault::Appends, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "must load exactly what was saved, in order")]
    fn a_store_that_reorders_is_caught() {
        run(Fault::Reorders, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "a new store must load without error")]
    fn a_store_that_fails_its_first_load_is_caught() {
        run(Fault::FailsFirstLoad, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "a new store must load empty")]
    fn a_keeping_store_that_starts_full_is_caught() {
        run(Fault::StartsFull, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "two loads in a row must agree")]
    fn loads_that_disagree_are_caught() {
        run(Fault::LoadsDrift, Retention::Keeps);
    }

    #[test]
    #[should_panic(expected = "saving nothing must empty")]
    fn a_store_that_ignores_saving_nothing_is_caught() {
        run(Fault::IgnoresEmptySave, Retention::Keeps);
    }

    #[test]
    fn a_preloaded_discarding_store_passes() {
        run(Fault::Preloaded, Retention::DiscardsPreloaded);
    }

    #[test]
    #[should_panic(expected = "a new store must load empty")]
    fn a_discarding_store_that_starts_full_is_caught() {
        run(Fault::Preloaded, Retention::Discards);
    }

    #[test]
    #[should_panic(expected = "a discarding store must not change what it loads when it saves")]
    fn a_discarding_store_that_changes_is_caught() {
        run(Fault::DiscardsButChanges, Retention::Discards);
    }

    /// A consent store that appends.
    struct AppendingConsent(Mutex<Vec<(AdapterId, ConsentState)>>);

    impl ConsentStore for AppendingConsent {
        fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
            self.0.lock().unwrap().extend_from_slice(items);
            Ok(())
        }
    }

    #[test]
    #[should_panic(expected = "a second save must replace")]
    fn a_consent_store_that_appends_is_caught() {
        consent_store_conformance(
            || AppendingConsent(Mutex::new(Vec::new())),
            Retention::Keeps,
        );
    }

    /// A consent store that keeps what it is given sorted by adapter id.
    struct SortingConsent(Mutex<Vec<(AdapterId, ConsentState)>>);

    impl ConsentStore for SortingConsent {
        fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
            let mut sorted = items.to_vec();
            sorted.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
            *self.0.lock().unwrap() = sorted;
            Ok(())
        }
    }

    #[test]
    #[should_panic(expected = "must load exactly what was saved, in order")]
    fn a_consent_store_that_reorders_is_caught() {
        consent_store_conformance(|| SortingConsent(Mutex::new(Vec::new())), Retention::Keeps);
    }

    /// A client state store that cannot load when new.
    struct FailingState;

    impl ClientStateStore for FailingState {
        fn load(&self) -> Result<ClientState, StoreError> {
            Err(StoreError::Corrupt("nothing".to_owned()))
        }
        fn save(&self, _: &ClientState) -> Result<(), StoreError> {
            Ok(())
        }
    }

    #[test]
    #[should_panic(expected = "a new store must load without error")]
    fn a_client_state_store_that_fails_its_first_load_is_caught() {
        client_state_store_conformance(|| FailingState, Retention::Keeps);
    }

    /// A client state store that keeps the default whatever it is given.
    struct StuckState;

    impl ClientStateStore for StuckState {
        fn load(&self) -> Result<ClientState, StoreError> {
            Ok(ClientState::default())
        }
        fn save(&self, _: &ClientState) -> Result<(), StoreError> {
            Ok(())
        }
    }

    #[test]
    #[should_panic(expected = "must load exactly what was saved, in order")]
    fn a_keeping_client_state_store_that_forgets_is_caught() {
        client_state_store_conformance(|| StuckState, Retention::Keeps);
    }

    /// A client state store that ignores saving the default state.
    struct IgnoresDefault(Mutex<ClientState>);

    impl ClientStateStore for IgnoresDefault {
        fn load(&self) -> Result<ClientState, StoreError> {
            Ok(*self.0.lock().unwrap())
        }
        fn save(&self, state: &ClientState) -> Result<(), StoreError> {
            if *state != ClientState::default() {
                *self.0.lock().unwrap() = *state;
            }
            Ok(())
        }
    }

    #[test]
    #[should_panic(expected = "saving nothing must empty a keeping store")]
    fn a_client_state_store_that_ignores_saving_the_default_is_caught() {
        client_state_store_conformance(
            || IgnoresDefault(Mutex::new(ClientState::default())),
            Retention::Keeps,
        );
    }

    #[test]
    fn a_discarding_client_state_store_passes() {
        client_state_store_conformance(|| StuckState, Retention::Discards);
    }
}
