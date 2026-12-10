//! Synchronized updates: mode 2026, the iTerm2 DCS forms, the deadline and held damage.

use std::time::{Duration, Instant};

use jetty_vt::{DamageReport, DecMode, Size, Terminal};

use crate::support::{feed, feed_at, take, take_at, terminal};

const SECOND: Duration = Duration::from_secs(1);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A terminal with one drawn row and its damage taken, holding an update that began at `t0` and drew on row 0.
fn held_at(t0: Instant) -> Terminal {
    let mut t = terminal(10, 3);
    feed_at(&mut t, b"ab", t0);
    take_at(&mut t, t0);
    feed_at(&mut t, b"\x1b[?2026hX", t0);
    assert_eq!(take_at(&mut t, t0), (DamageReport::default(), vec![]));
    t
}

fn sync_output(t: &jetty_vt::Terminal) -> bool {
    t.modes().dec(DecMode::SyncOutput)
}

#[test]
fn bsu_sets_a_deadline_one_second_ahead() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1b[?2026h", t0);
    assert_eq!(t.sync_deadline(), Some(t0 + SECOND));
}

#[test]
fn esu_clears_the_deadline() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1b[?2026h", t0);
    assert_eq!(t.sync_deadline(), Some(t0 + SECOND));
    feed_at(&mut t, b"\x1b[?2026l", t0);
    assert_eq!(t.sync_deadline(), None);
    assert!(!sync_output(&t));
}

#[test]
fn a_second_bsu_rearms_from_its_own_time() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1b[?2026h", t0);
    let later = t0 + Duration::from_millis(300);
    feed_at(&mut t, b"\x1b[?2026h", later);
    assert_eq!(t.sync_deadline(), Some(later + SECOND));
}

#[test]
fn damage_is_held_until_the_update_ends() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"ab", t0);
    take_at(&mut t, t0);
    feed_at(&mut t, b"\x1b[?2026hX", t0);
    assert_eq!(take_at(&mut t, t0), (DamageReport::default(), vec![]));
    feed_at(&mut t, b"\x1b[?2026l", t0);
    let (report, rows) = take_at(&mut t, t0);
    assert!(!report.full);
    assert!(report.cursor_or_modes);
    assert_eq!(rows, [0]);
}

#[test]
fn flush_sync_releases_damage_and_keeps_the_mode() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"ab", t0);
    take_at(&mut t, t0);
    feed_at(&mut t, b"\x1b[?2026hX", t0);
    assert_eq!(take_at(&mut t, t0), (DamageReport::default(), vec![]));
    t.flush_sync();
    assert_eq!(t.sync_deadline(), None);
    assert!(sync_output(&t));
    assert_eq!(take_at(&mut t, t0).1, [0]);
    feed_at(&mut t, b"\x1b[?2026l", t0);
    let (report, rows) = take_at(&mut t, t0);
    assert!(!report.full);
    assert_eq!(rows, Vec::<u16>::new());
}

#[test]
fn resize_keeps_a_pending_update_and_its_deadline() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"ab", t0);
    take_at(&mut t, t0);
    feed_at(&mut t, b"\x1b[?2026h", t0);
    t.resize(Size::new(8, 3));
    assert_eq!(t.sync_deadline(), Some(t0 + SECOND));
    assert_eq!(take_at(&mut t, t0), (DamageReport::default(), vec![]));
    feed_at(&mut t, b"\x1b[?2026l", t0);
    let (report, rows) = take_at(&mut t, t0);
    assert!(report.full);
    assert_eq!(rows, [0, 1, 2]);
}

#[test]
fn dcs_begin_and_end_share_the_mode() {
    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1bP=1s\x1b\\", t0);
    assert_eq!(t.sync_deadline(), Some(t0 + SECOND));
    assert!(sync_output(&t));
    feed_at(&mut t, b"\x1b[?2026l", t0);
    assert_eq!(t.sync_deadline(), None);
    assert!(!sync_output(&t));
    feed_at(&mut t, b"\x1b[?2026h\x1bP=2s\x1b\\", t0);
    assert_eq!(t.sync_deadline(), None);
    assert!(!sync_output(&t));
}

#[test]
fn dcs_aborted_or_with_another_parameter_does_nothing() {
    for bytes in [&b"\x1bP=1s\x18"[..], b"\x1bP=3s\x1b\\", b"\x1bP1s\x1b\\"] {
        let mut t = terminal(10, 3);
        feed(&mut t, bytes);
        assert_eq!(t.sync_deadline(), None);
        assert!(!sync_output(&t));
    }
}

#[test]
fn esu_without_bsu_is_ignored() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    take(&mut t);
    assert_eq!(feed(&mut t, b"\x1b[?2026lX"), []);
    assert_eq!(take(&mut t).1, [0]);
}

#[test]
fn output_after_the_deadline_ends_the_hold() {
    let t0 = Instant::now();
    let mut t = held_at(t0);
    feed_at(&mut t, b"Y", t0 + SECOND);
    assert_eq!(
        t.sync_deadline(),
        None,
        "a feed at the deadline ends the hold"
    );
    assert!(
        sync_output(&t),
        "an expiry keeps the mode, as flush_sync does"
    );
    let (report, rows) = take_at(&mut t, t0 + SECOND);
    assert!(!report.full);
    assert!(report.cursor_or_modes);
    assert_eq!(rows, [0]);
}

#[test]
fn take_damage_after_the_deadline_reports_without_a_feed() {
    let t0 = Instant::now();
    let mut t = held_at(t0);
    assert_eq!(
        take_at(&mut t, t0 + ms(999)),
        (DamageReport::default(), vec![]),
        "still held just before the deadline"
    );
    let (report, rows) = take_at(&mut t, t0 + SECOND);
    assert!(report.cursor_or_modes);
    assert_eq!(rows, [0]);
    assert_eq!(t.sync_deadline(), None);
    assert!(sync_output(&t));
}

#[test]
fn rearming_cannot_hold_past_the_cap() {
    let t0 = Instant::now();
    let mut t = held_at(t0);
    feed_at(&mut t, b"\x1b[?2026h", t0 + ms(900));
    assert_eq!(t.sync_deadline(), Some(t0 + ms(1900)));
    feed_at(&mut t, b"\x1b[?2026h", t0 + ms(1800));
    assert_eq!(
        t.sync_deadline(),
        Some(t0 + 2 * SECOND),
        "the deadline never passes the cap"
    );
    assert_eq!(take_at(&mut t, t0 + ms(1999)).1, Vec::<u16>::new());
    assert_eq!(take_at(&mut t, t0 + 2 * SECOND).1, [0]);
}

#[test]
fn an_expired_hold_shows_a_frame_before_a_new_update_holds() {
    let t0 = Instant::now();
    let mut t = held_at(t0);
    let late = t0 + SECOND + ms(500);
    feed_at(&mut t, b"\x1b[?2026hZ", late);
    assert_eq!(
        t.sync_deadline(),
        Some(late + SECOND),
        "the new update holds"
    );
    let (report, rows) = take_at(&mut t, late);
    assert!(report.cursor_or_modes);
    assert_eq!(rows, [0], "the expired hold owes one frame");
    feed_at(&mut t, b"Q", late);
    assert_eq!(
        take_at(&mut t, late),
        (DamageReport::default(), vec![]),
        "after that frame the new update holds"
    );
}

#[test]
fn end_then_begin_in_every_feed_cannot_hold_past_the_cap() {
    let t0 = Instant::now();
    let mut t = held_at(t0);
    let mut shown_at = None;
    for step in 1..=40 {
        let now = t0 + ms(100) * step;
        feed_at(&mut t, b"\x1b[?2026lY\x1b[?2026h", now);
        if !take_at(&mut t, now).1.is_empty() {
            shown_at = Some(now);
            break;
        }
    }
    assert_eq!(shown_at, Some(t0 + 2 * SECOND));
}

#[test]
fn a_time_before_the_begin_keeps_the_hold() {
    let t0 = Instant::now();
    let begin = t0 + SECOND;
    let mut t = held_at(begin);
    feed_at(&mut t, b"Y", t0);
    assert_eq!(take_at(&mut t, t0), (DamageReport::default(), vec![]));
    assert_eq!(t.sync_deadline(), Some(begin + SECOND));
}

#[test]
fn sync_releases_counts_releases_before_the_end() {
    let t0 = Instant::now();
    let mut t = terminal(10, 3);
    feed_at(&mut t, b"\x1b[?2026hX\x1b[?2026l", t0);
    t.flush_sync();
    assert_eq!(
        t.sync_releases(),
        0,
        "an update that ended, and a flush with none pending"
    );
    feed_at(&mut t, b"\x1b[?2026h", t0);
    t.flush_sync();
    assert_eq!(t.sync_releases(), 1, "a flush releases a pending update");
    feed_at(&mut t, b"\x1b[?2026h", t0);
    feed_at(&mut t, b"Y", t0 + SECOND);
    assert_eq!(t.sync_releases(), 2, "a feed at the deadline releases it");
    feed_at(&mut t, b"\x1b[?2026h", t0 + SECOND);
    let _ = take_at(&mut t, t0 + 2 * SECOND);
    assert_eq!(t.sync_releases(), 3, "so does a take at the deadline");
}
