//! Synchronized updates: mode 2026, the iTerm2 DCS forms, the deadline and held damage.

use std::time::{Duration, Instant};

use jetty_vt::{DamageReport, DecMode, Size};

use crate::support::{feed, feed_at, take, terminal};

const SECOND: Duration = Duration::from_secs(1);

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
    feed(&mut t, b"ab");
    take(&mut t);
    feed(&mut t, b"\x1b[?2026hX");
    assert_eq!(take(&mut t), (DamageReport::default(), vec![]));
    feed(&mut t, b"\x1b[?2026l");
    let (report, rows) = take(&mut t);
    assert!(!report.full);
    assert!(report.cursor_or_modes);
    assert_eq!(rows, [0]);
}

#[test]
fn flush_sync_releases_damage_and_keeps_the_mode() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    take(&mut t);
    feed(&mut t, b"\x1b[?2026hX");
    assert_eq!(take(&mut t), (DamageReport::default(), vec![]));
    t.flush_sync();
    assert_eq!(t.sync_deadline(), None);
    assert!(sync_output(&t));
    assert_eq!(take(&mut t).1, [0]);
    feed(&mut t, b"\x1b[?2026l");
    let (report, rows) = take(&mut t);
    assert!(!report.full);
    assert_eq!(rows, Vec::<u16>::new());
}

#[test]
fn resize_keeps_a_pending_update_and_its_deadline() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    take(&mut t);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1b[?2026h", t0);
    t.resize(Size::new(8, 3));
    assert_eq!(t.sync_deadline(), Some(t0 + SECOND));
    assert_eq!(take(&mut t), (DamageReport::default(), vec![]));
    feed(&mut t, b"\x1b[?2026l");
    let (report, rows) = take(&mut t);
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
