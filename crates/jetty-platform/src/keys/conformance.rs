//! The contract suite for [`KeyTap`], for the adapters' own tests. Compiled under `cfg(test)` and the `conformance`
//! feature.

use crate::keys::{KeyAction, KeyMods, KeyRecord, KeyTap, KeypadKey, MAX_KEY_RECORDS};

/// Checks `primed` against the [`KeyTap`] contract. `primed` holds exactly `expected` and nothing else.
///
/// # Panics
///
/// When the tap appends out of order, clears or reorders what `out` held, returns anything again on a second
/// `drain`, appends more than [`MAX_KEY_RECORDS`] or changes `mods_now` by draining.
pub fn key_tap_conformance<T: KeyTap>(mut primed: T, expected: &[KeyRecord]) {
    assert!(
        expected.len() <= MAX_KEY_RECORDS,
        "the expected records exceed MAX_KEY_RECORDS"
    );
    let before = primed.mods_now();

    // A record no test would expect, to prove `drain` appends rather than clears.
    let marker = KeyRecord {
        key: KeypadKey::Begin,
        action: KeyAction::Release,
        code: u32::MAX,
        mods: KeyMods::EMPTY,
    };
    let mut out = vec![marker];
    primed.drain(&mut out);
    assert_eq!(
        out.first(),
        Some(&marker),
        "drain must append to `out`, never clear it"
    );
    assert_eq!(
        &out[1..],
        expected,
        "drain must append the records in arrival order, each once"
    );
    assert!(
        out.len() - 1 <= MAX_KEY_RECORDS,
        "drain must append at most MAX_KEY_RECORDS"
    );
    assert_eq!(primed.mods_now(), before, "drain must not change mods_now");

    primed.drain(&mut out);
    assert_eq!(
        out.len(),
        expected.len() + 1,
        "a second drain with nothing new must append nothing"
    );
    assert_eq!(
        primed.mods_now(),
        before,
        "a second drain must not change mods_now"
    );
}
