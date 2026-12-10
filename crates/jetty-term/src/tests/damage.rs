//! Damage, sync updates and scroll damage.

use std::time::{Duration, Instant};

use super::{feed, screen_text, small_with_lines, term};
use crate::DamageKind;

#[test]
fn feed_text_damages_row_0() {
    let mut t = term();
    let mut rows = Vec::new();
    // Drain the initial full damage.
    t.take_damage(Instant::now(), &mut rows);
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::None);
    assert_eq!(rows, Vec::<u16>::new());

    feed(&mut t, "hello");
    assert_eq!(
        t.take_damage(Instant::now(), &mut rows),
        DamageKind::Partial
    );
    assert_eq!(rows, vec![0]);
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::None);
}

#[test]
fn cursor_and_mode_changes_reach_clients_without_rows() {
    // A change that touches no cell (cursor visibility or shape, a mode) still reaches clients,
    // as an update with no rows.
    for seq in [
        "\x1b[?25l",
        "\x1b[5 q",
        "\x1b[?1000h",
        "\x1b[?2004h",
        "\x1b[?1h",
    ] {
        let mut t = term();
        feed(&mut t, "ab\r\ncd");
        let mut rows = Vec::new();
        t.take_damage(Instant::now(), &mut rows);
        assert_eq!(
            t.take_damage(Instant::now(), &mut rows),
            DamageKind::None,
            "{seq:?}"
        );
        feed(&mut t, seq);
        assert_eq!(
            t.take_damage(Instant::now(), &mut rows),
            DamageKind::Partial,
            "{seq:?}"
        );
        assert_eq!(rows, Vec::<u16>::new(), "{seq:?}");
    }
    // Still held while a synchronized update is pending.
    let mut t = term();
    let mut rows = Vec::new();
    t.take_damage(Instant::now(), &mut rows);
    feed(&mut t, "\x1b[?2026h\x1b[?25l");
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::None);
}

#[test]
fn resize_and_scroll_force_full_damage() {
    let mut t = term();
    let mut rows = vec![99];
    t.take_damage(Instant::now(), &mut rows);
    t.resize(30, 6);
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3, 4, 5]);
    for _ in 0..20 {
        feed(&mut t, "x\r\n");
    }
    t.take_damage(Instant::now(), &mut rows);
    t.scroll(3);
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
    assert_eq!(rows.len(), 6);
}

#[test]
fn no_sync_deadline_normally() {
    let mut t = term();
    assert!(t.sync_deadline().is_none());
    feed(&mut t, "hello");
    assert!(t.sync_deadline().is_none());
    // A resize starts no update, before or after one has ended.
    let mut rows = Vec::new();
    t.resize(30, 6);
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
    feed(&mut t, "\x1b[?2026hx\x1b[?2026l");
    t.resize(20, 5);
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
}

#[test]
fn sync_update_holds_damage_until_flushed() {
    // The screen holds a synchronized update's bytes at once. Clients keep the previous frame
    // because `take_damage` reports nothing while the update is pending, viewport scrolls and
    // resizes included, and reports what accumulated once it ends.
    let mut t = term();
    for i in 0..30 {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    let mut rows = Vec::new();
    t.take_damage(Instant::now(), &mut rows);
    feed(&mut t, "\x1b[?2026hsecret");
    assert!(t.sync_deadline().is_some());
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::None);
    t.scroll(3);
    assert_eq!(
        t.take_damage(Instant::now(), &mut rows),
        DamageKind::None,
        "after a scroll"
    );
    let deadline = t.sync_deadline();
    t.resize(30, 6);
    assert_eq!(
        t.take_damage(Instant::now(), &mut rows),
        DamageKind::None,
        "after a resize"
    );
    assert_eq!(rows, Vec::<u16>::new());
    assert_eq!(
        t.sync_deadline(),
        deadline,
        "a resize keeps the update and its deadline"
    );

    t.flush_sync();
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3, 4, 5]);
    t.scroll_to_bottom();
    assert!(screen_text(&t, 30, 6).contains("secret"));

    // An update given up with only text written reports the rows it wrote (ruled by corpus case
    // synchronized_update_reports_damage_when_it_ends).
    t.take_damage(Instant::now(), &mut rows);
    feed(&mut t, "\x1b[?2026hmore");
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::None);
    t.flush_sync();
    assert_eq!(
        t.take_damage(Instant::now(), &mut rows),
        DamageKind::Partial
    );
    assert_eq!(rows, vec![5]);
}

#[test]
fn scroll_during_sync_update_holds_damage() {
    let mut t = small_with_lines(30);
    let mut rows = Vec::new();
    t.take_damage(Instant::now(), &mut rows);
    feed(&mut t, "\x1b[?2026hhalf");
    t.scroll(3);
    assert_eq!(
        t.take_damage(Instant::now(), &mut rows),
        DamageKind::None,
        "held while pending"
    );
    assert_eq!(rows, Vec::<u16>::new());
    t.flush_sync();
    assert_eq!(t.take_damage(Instant::now(), &mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3]);
}

#[test]
fn steady_output_past_the_deadline_is_shown() {
    // A program that begins an update and then writes without pause: the host never sees the
    // output stop and never calls `flush_sync`, yet the screen is shown once the deadline passes.
    let mut t = term();
    let mut rows = Vec::new();
    t.take_damage(Instant::now(), &mut rows);
    feed(&mut t, "\x1b[?2026hframe");
    let deadline = t.sync_deadline().expect("an update is held");
    let start = deadline
        .checked_sub(Duration::from_millis(500))
        .expect("a representable time");
    let mut ev = Vec::new();
    for step in 0..10u32 {
        let now = start + Duration::from_millis(100) * step;
        t.feed(b"y", now, &mut ev);
        let kind = t.take_damage(now, &mut rows);
        if now < deadline {
            assert_eq!(
                kind,
                DamageKind::None,
                "held before the deadline, step {step}"
            );
        } else {
            assert_eq!(
                kind,
                DamageKind::Partial,
                "shown at the deadline, step {step}"
            );
            assert_eq!(rows, vec![0]);
            return;
        }
    }
    panic!("the output was never shown");
}
