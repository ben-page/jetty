//! Moving tabs between windows by dragging (pure, tested): where a dragged
//! tab was released, whether this window claims a tab another window
//! dropped, where a claimed tab goes in the tab bar, and where the tabs are
//! drawn while a dragged tab's slot is open ([`flow`]).
//!
//! Wayland gives no global pointer position, so a window cannot tell which
//! other window a tab was dropped on. Instead the source window reports a
//! release outside itself (`DropTabOutside`), the server offers the tab to
//! the other windows (`TabDropOffered`), and the window the pointer has just
//! entered claims it (`ClaimDroppedTab`). [`DropOffers`] decides "just
//! entered": the pointer crossed into the window with no button held, at
//! most [`ENTER_SLACK`] before the offer arrived or within [`OFFER_TTL`]
//! after it.

use std::time::{Duration, Instant};

use egui::{Pos2, Rect};
use jetty_protocol::TabId;

/// How long an offered tab can be claimed after the offer arrives.
pub const OFFER_TTL: Duration = Duration::from_millis(250);
/// How long before an offer the pointer may have entered the window for the
/// offer to be claimed (the enter usually beats the offer's round trip
/// through the server).
pub const ENTER_SLACK: Duration = Duration::from_millis(500);

/// What releasing a dragged tab means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// Released on the tab bar: a move within the bar (the tab bar does it,
    /// by [`insert_index`]).
    Reorder,
    /// Released outside the window: offer the tab to the other windows.
    Outside,
    /// Released inside the window, off the tab bar: nothing happens.
    Cancel,
}

/// Classifies a tab drag's release at `pos` (`None` when the pointer has
/// left the window, which counts as outside), given the window's and the tab
/// bar's rects.
#[must_use]
pub fn classify_release(pos: Option<Pos2>, window: Rect, tab_bar: Rect) -> Release {
    match pos {
        Some(p) if tab_bar.contains(p) => Release::Reorder,
        Some(p) if window.contains(p) => Release::Cancel,
        _ => Release::Outside,
    }
}

/// Tabs other windows dropped, and when the pointer entered this window:
/// together they decide whether this window claims a dropped tab.
#[derive(Debug, Default)]
pub struct DropOffers {
    /// The offered tab and when the offer arrived.
    offer: Option<(TabId, Instant)>,
    /// When the pointer last entered the window with no button held.
    entered_at: Option<Instant>,
    /// Whether the pointer was inside the window at the last call to
    /// [`DropOffers::on_pointer`].
    was_inside: bool,
}

impl DropOffers {
    /// Another window dropped `tab` outside itself; it replaces any earlier
    /// offer.
    pub fn on_offer(&mut self, tab: TabId, now: Instant) {
        self.offer = Some((tab, now));
    }

    /// Follows the pointer: records when it crosses from outside the window
    /// to inside with no button held. A button pressed inside forgets that
    /// crossing (the user has moved on to something else).
    pub fn on_pointer(&mut self, inside: bool, buttons_down: bool, now: Instant) {
        if buttons_down {
            self.entered_at = None;
        } else if inside && !self.was_inside {
            // At debug level, for measuring the delay from another window's
            // release to this enter (see ENTER_SLACK).
            tracing::debug!("pointer entered the window");
            self.entered_at = Some(now);
        }
        self.was_inside = inside;
    }

    /// The offered tab, if the pointer entered at most [`ENTER_SLACK`]
    /// before the offer or since, and the offer is under [`OFFER_TTL`] old.
    /// Returns a tab once; an expired offer is forgotten.
    pub fn claim(&mut self, now: Instant) -> Option<TabId> {
        let (tab, offered_at) = self.offer?;
        if now.saturating_duration_since(offered_at) > OFFER_TTL {
            self.offer = None;
            return None;
        }
        let entered = self.entered_at?;
        if entered + ENTER_SLACK < offered_at {
            return None;
        }
        self.offer = None;
        self.entered_at = None;
        Some(tab)
    }
}

/// Where a tab dropped at `pos` goes among tabs drawn at `tab_rects` (in
/// index order): before a tab when `pos` is on its left half, after it when
/// on its right half, and after a row's last tab when past it. `None` when
/// `pos` is on no row of tabs (the server then appends).
#[must_use]
pub fn insert_index(tab_rects: &[Rect], pos: Pos2) -> Option<usize> {
    let mut row_end = None;
    for (i, r) in tab_rects.iter().enumerate() {
        if !r.y_range().contains(pos.y) {
            continue;
        }
        let gap = gap_beside(i, *r, pos);
        if gap == i {
            return Some(i);
        }
        row_end = Some(gap);
    }
    row_end
}

/// The gap beside tab `index`, drawn at `tab`, that a drop at `pos` hits:
/// `index` (before it) on its left half, `index + 1` (after it) otherwise.
/// [`insert_index`] places a drop by it.
#[must_use]
pub fn gap_beside(index: usize, tab: Rect, pos: Pos2) -> usize {
    if pos.x < tab.center().x {
        index
    } else {
        index + 1
    }
}

/// The slot a dragged tab opens in the tab bar while over it: the tab at
/// index `dragged` leaves its place and an empty slot its width opens at
/// gap `gap` (counted before the tab leaves the list, as [`insert_index`]
/// counts). In either gap beside the tab, the slot is where the tab was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The dragged tab's index.
    pub dragged: usize,
    /// The gap the slot opens at.
    pub gap: usize,
}

/// Where an item of the tab bar is drawn: its row, and its offset from the
/// row's start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// The row, counted from the first.
    pub row: usize,
    /// The offset from the row's start, in points.
    pub x: f32,
}

/// Lays out tabs of `widths` (each with its gap) as the tab bar draws them:
/// with `wrap`, rows filled greedily left to right to at most `available`
/// (a tab wider than that gets a row of its own), as
/// [`crate::tabs::tab_rows_into`] splits them; without, one row. At most
/// `max_rows` rows: the last row takes whatever is left.
///
/// With a [`Slot`], the dragged tab leaves its place, the others close up
/// and the slot opens at its gap; the dragged tab's place is the slot's.
/// `places` is cleared and refilled, one per tab, and keeps its capacity.
pub fn flow(
    widths: &[f32],
    slot: Option<Slot>,
    available: f32,
    wrap: bool,
    max_rows: usize,
    places: &mut Vec<Place>,
) {
    places.clear();
    places.resize(widths.len(), Place::default());
    let mut cursor = Place::default();
    let mut row_used = false;
    let mut put = |i: usize, places: &mut Vec<Place>| {
        let w = widths[i];
        if wrap && row_used && cursor.x + w > available && cursor.row + 1 < max_rows {
            cursor = Place {
                row: cursor.row + 1,
                x: 0.0,
            };
        }
        places[i] = cursor;
        cursor.x += w;
        row_used = true;
    };
    for i in 0..widths.len() {
        match slot {
            Some(s) if i == s.dragged => {
                if s.gap == i {
                    put(i, places);
                }
                continue;
            }
            Some(s) if i == s.gap => put(s.dragged, places),
            _ => {}
        }
        put(i, places);
    }
    if let Some(s) = slot
        && s.gap >= widths.len()
        && s.dragged < widths.len()
    {
        put(s.dragged, places);
    }
}

#[cfg(test)]
mod tests {
    use egui::{pos2, vec2};
    use jetty_config::TabStyle;

    use super::*;

    /// The rows and offsets `flow` gives.
    fn flowed(widths: &[f32], slot: Option<Slot>, available: f32, max_rows: usize) -> Vec<Place> {
        let mut places = Vec::new();
        flow(widths, slot, available, true, max_rows, &mut places);
        places
    }

    fn at(row: usize, x: f32) -> Place {
        Place { row, x }
    }

    #[test]
    fn flow_without_a_slot_splits_rows_as_the_tab_bar_does() {
        for (widths, available) in [
            (vec![50.0, 50.0, 50.0], 120.0),
            (vec![60.0, 60.0], 120.0),
            (vec![50.0, 300.0, 50.0], 120.0),
            (vec![30.0, 70.0, 20.0, 90.0, 10.0, 40.0], 100.0),
        ] {
            let (mut order, mut rows) = (Vec::new(), Vec::new());
            crate::tabs::tab_rows_into(&widths, available, TabStyle::Wrap, &mut order, &mut rows);
            let places = flowed(&widths, None, available, usize::MAX);
            for (r, row) in rows.iter().enumerate() {
                let mut x = 0.0;
                for &i in &order[row.clone()] {
                    assert_eq!(places[i], at(r, x), "{widths:?} tab {i}");
                    x += widths[i];
                }
            }
        }
    }

    #[test]
    fn a_slot_takes_the_dragged_tabs_width_at_its_gap() {
        let w = [10.0, 20.0, 30.0, 40.0];
        // Tab 3 to gap 1: the slot is first after tab 0, tabs 1 and 2 shift.
        let s = Some(Slot { dragged: 3, gap: 1 });
        assert_eq!(
            flowed(&w, s, 1000.0, 1),
            vec![at(0, 0.0), at(0, 50.0), at(0, 70.0), at(0, 10.0)]
        );
        // Tab 0 to gap 3 (before tab 3): tabs 1 and 2 close up.
        let s = Some(Slot { dragged: 0, gap: 3 });
        assert_eq!(
            flowed(&w, s, 1000.0, 1),
            vec![at(0, 50.0), at(0, 0.0), at(0, 20.0), at(0, 60.0)]
        );
        // To the end.
        let s = Some(Slot { dragged: 1, gap: 4 });
        assert_eq!(
            flowed(&w, s, 1000.0, 1),
            vec![at(0, 0.0), at(0, 80.0), at(0, 10.0), at(0, 40.0)]
        );
    }

    #[test]
    fn a_slot_beside_its_tab_changes_nothing() {
        let w = [10.0, 20.0, 30.0, 40.0];
        let rest = flowed(&w, None, 55.0, usize::MAX);
        for gap in [2, 3] {
            let s = Some(Slot { dragged: 2, gap });
            assert_eq!(flowed(&w, s, 55.0, usize::MAX), rest, "gap {gap}");
        }
    }

    #[test]
    fn a_slot_reflows_the_rows_up_to_the_row_limit() {
        // Rows [0 1] [2 3] in 100; tab 2 to gap 0 pushes tab 1 down.
        let w = [50.0, 50.0, 50.0, 50.0];
        let s = Some(Slot { dragged: 2, gap: 0 });
        assert_eq!(
            flowed(&w, s, 100.0, usize::MAX),
            vec![at(0, 50.0), at(1, 0.0), at(0, 0.0), at(1, 50.0)]
        );
        // A reflow that would need a third row keeps two: the last row
        // takes the rest.
        let w = [70.0, 50.0, 50.0, 70.0];
        assert_eq!(flowed(&w, None, 120.0, usize::MAX).last().unwrap().row, 1);
        // Tab 3 to gap 1: 70 | 70 50 | 50.
        let s = Some(Slot { dragged: 3, gap: 1 });
        assert_eq!(
            flowed(&w, s, 120.0, usize::MAX).iter().map(|p| p.row).max(),
            Some(2),
            "unlimited, the reflow takes three rows"
        );
        assert_eq!(
            flowed(&w, s, 120.0, 2),
            vec![at(0, 0.0), at(1, 70.0), at(1, 120.0), at(1, 0.0)]
        );
    }

    fn window() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
    }

    fn bar() -> Rect {
        Rect::from_min_size(pos2(0.0, 24.0), vec2(800.0, 28.0))
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn release_outside_the_window_is_a_drag_out() {
        for pos in [pos2(-5.0, 30.0), pos2(400.0, 700.0), pos2(900.0, 10.0)] {
            assert_eq!(
                classify_release(Some(pos), window(), bar()),
                Release::Outside,
                "{pos:?}"
            );
        }
    }

    #[test]
    fn release_on_the_tab_bar_is_a_reorder() {
        assert_eq!(
            classify_release(Some(pos2(100.0, 30.0)), window(), bar()),
            Release::Reorder
        );
    }

    #[test]
    fn release_on_a_bottom_tab_bar_is_a_reorder_and_below_it_is_outside() {
        let bottom = Rect::from_min_size(pos2(0.0, 572.0), vec2(800.0, 28.0));
        assert_eq!(
            classify_release(Some(pos2(100.0, 580.0)), window(), bottom),
            Release::Reorder
        );
        assert_eq!(
            classify_release(Some(pos2(100.0, 610.0)), window(), bottom),
            Release::Outside
        );
        assert_eq!(
            classify_release(Some(pos2(100.0, 30.0)), window(), bottom),
            Release::Cancel
        );
    }

    #[test]
    fn release_inside_off_the_bar_cancels() {
        for pos in [pos2(100.0, 300.0), pos2(100.0, 10.0)] {
            assert_eq!(
                classify_release(Some(pos), window(), bar()),
                Release::Cancel,
                "{pos:?}"
            );
        }
    }

    #[test]
    fn pointer_gone_while_dragging_counts_as_outside() {
        assert_eq!(classify_release(None, window(), bar()), Release::Outside);
    }

    /// Offers with the pointer outside at `t`.
    fn offers(t: Instant) -> DropOffers {
        let mut d = DropOffers::default();
        d.on_pointer(false, false, t);
        d
    }

    #[test]
    fn offer_is_claimed_when_the_pointer_entered_just_before() {
        let t = Instant::now();
        let mut d = offers(t);
        d.on_pointer(true, false, t);
        d.on_offer(TabId::from(4), t + ms(100));
        assert_eq!(d.claim(t + ms(100)), Some(TabId::from(4)));
    }

    #[test]
    fn offer_is_claimed_when_the_pointer_enters_soon_after() {
        let t = Instant::now();
        let mut d = offers(t);
        d.on_offer(TabId::from(4), t);
        assert_eq!(d.claim(t), None, "the pointer has not entered yet");
        d.on_pointer(true, false, t + ms(100));
        assert_eq!(d.claim(t + ms(100)), Some(TabId::from(4)));
    }

    #[test]
    fn stale_enter_does_not_claim() {
        let t = Instant::now();
        let mut d = offers(t);
        d.on_pointer(true, false, t);
        d.on_offer(TabId::from(4), t + ms(900));
        assert_eq!(d.claim(t + ms(900)), None);
    }

    #[test]
    fn pressed_buttons_block_a_claim() {
        let t = Instant::now();
        // Entering with a button held is not a drop.
        let mut d = offers(t);
        d.on_pointer(true, true, t);
        d.on_offer(TabId::from(4), t + ms(50));
        d.on_pointer(true, false, t + ms(60));
        assert_eq!(d.claim(t + ms(60)), None);
        // Nor is entering, then pressing a button inside.
        let mut d = offers(t);
        d.on_pointer(true, false, t);
        d.on_pointer(true, true, t + ms(20));
        d.on_offer(TabId::from(4), t + ms(50));
        assert_eq!(d.claim(t + ms(50)), None);
    }

    #[test]
    fn offer_expires() {
        let t = Instant::now();
        let mut d = offers(t);
        d.on_offer(TabId::from(4), t);
        d.on_pointer(true, false, t + ms(300));
        assert_eq!(d.claim(t + ms(300)), None);
        // And an expired offer stays forgotten.
        assert_eq!(d.claim(t + ms(301)), None);
    }

    #[test]
    fn claims_once() {
        let t = Instant::now();
        let mut d = offers(t);
        d.on_pointer(true, false, t);
        d.on_offer(TabId::from(4), t + ms(10));
        assert_eq!(d.claim(t + ms(10)), Some(TabId::from(4)));
        assert_eq!(d.claim(t + ms(20)), None);
        // A new offer needs a new enter.
        d.on_offer(TabId::from(5), t + ms(30));
        assert_eq!(d.claim(t + ms(30)), None);
    }

    #[test]
    fn insert_index_from_tab_rects() {
        // Four 100 pt tabs with 2 pt gaps on one row at y 24..48.
        let rects: Vec<Rect> = (0..4u8)
            .map(|i| Rect::from_min_size(pos2(f32::from(i) * 102.0, 24.0), vec2(100.0, 24.0)))
            .collect();
        let tab2 = rects[2];
        assert_eq!(
            insert_index(&rects, pos2(tab2.left() + 10.0, 30.0)),
            Some(2)
        );
        assert_eq!(
            insert_index(&rects, pos2(tab2.right() - 10.0, 30.0)),
            Some(3)
        );
        assert_eq!(insert_index(&rects, pos2(tab2.center().x, 200.0)), None);
        // Past the row's last tab: after it.
        assert_eq!(insert_index(&rects, pos2(700.0, 30.0)), Some(4));
        assert_eq!(insert_index(&[], pos2(10.0, 30.0)), None);
    }
}
