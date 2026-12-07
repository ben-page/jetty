//! Status markers on tabs, and which terminals the window marks seen.
//!
//! Both are pure: the tab bar draws a [`Marker`] with the painter, and the
//! app sends the messages [`seen_to_send`] returns.

use std::collections::HashMap;
use std::hash::BuildHasher;

use egui::Color32;
use jetty_protocol::{ClientMsg, StatusView, TerminalId, TerminalView};

/// How a status is drawn on a tab: a dot, a ring or a small dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    /// The colour.
    pub color: Color32,
    /// `true` for a filled circle, `false` for a ring.
    pub filled: bool,
    /// Whether the dot is drawn small (New output).
    pub small: bool,
    /// The status in words (tooltip and accessibility label).
    pub label: &'static str,
}

/// The marker for a status; `None` draws nothing (Idle, or a status this
/// client does not know).
#[must_use]
pub fn marker(s: StatusView) -> Option<Marker> {
    let (color, filled, small, label) = match s {
        StatusView::NeedsYou => (
            Color32::from_rgb(0xe5, 0xa5, 0x0a),
            true,
            false,
            "Needs you",
        ),
        StatusView::Failed => (Color32::from_rgb(0xcc, 0x66, 0x66), true, false, "Failed"),
        StatusView::Done => (Color32::from_rgb(0xb5, 0xbd, 0x68), true, false, "Done"),
        StatusView::GoneQuiet => (
            Color32::from_rgb(0xc5, 0xa4, 0x6a),
            false,
            false,
            "Gone quiet",
        ),
        StatusView::Working => (Color32::from_rgb(0x81, 0xa2, 0xbe), false, false, "Working"),
        StatusView::NewOutput => (
            Color32::from_rgb(0x8a, 0x8a, 0x8a),
            true,
            true,
            "New output",
        ),
        _ => return None,
    };
    Some(Marker {
        color,
        filled,
        small,
        label,
    })
}

/// Whether looking at a terminal in this status clears it.
fn clears_on_sight(s: StatusView) -> bool {
    matches!(
        s,
        StatusView::Done | StatusView::Failed | StatusView::NewOutput
    )
}

/// One `MarkSeen` per visible terminal whose status is Done, Failed or New
/// output, while the window has OS focus, once per distinct status value
/// (`sent` remembers it; a terminal whose status moved on is forgotten, so
/// the same status later is sent again).
pub fn seen_to_send<S: BuildHasher, T: BuildHasher>(
    window_focused: bool,
    visible: &[TerminalId],
    terminals: &HashMap<TerminalId, TerminalView, S>,
    sent: &mut HashMap<TerminalId, StatusView, T>,
) -> Vec<ClientMsg> {
    // A status that moved since it was sent is a new one, seen or not.
    sent.retain(|t, s| terminals.get(t).is_some_and(|v| v.status == *s));
    let mut out = Vec::new();
    if !window_focused {
        return out;
    }
    for &term in visible {
        let Some(status) = terminals.get(&term).map(|t| t.status) else {
            continue;
        };
        if !clears_on_sight(status) {
            sent.remove(&term);
            continue;
        }
        if sent.insert(term, status) != Some(status) {
            out.push(ClientMsg::MarkSeen { term });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    fn none() -> Vec<ClientMsg> {
        Vec::new()
    }

    fn views(list: &[(u64, StatusView)]) -> HashMap<TerminalId, TerminalView> {
        list.iter()
            .map(|&(n, status)| {
                let mut v = TerminalView::default();
                v.id = t(n);
                v.status = status;
                (t(n), v)
            })
            .collect()
    }

    #[test]
    fn marker_table_matches_spec_order() {
        let m = |s| marker(s).expect("a marker");
        assert_eq!(marker(StatusView::Idle), None);
        let needs = m(StatusView::NeedsYou);
        assert_eq!(
            (needs.color, needs.filled, needs.label),
            (Color32::from_rgb(0xe5, 0xa5, 0x0a), true, "Needs you")
        );
        let failed = m(StatusView::Failed);
        assert_eq!(
            (failed.color, failed.filled, failed.label),
            (Color32::from_rgb(0xcc, 0x66, 0x66), true, "Failed")
        );
        let done = m(StatusView::Done);
        assert_eq!(
            (done.color, done.filled, done.label),
            (Color32::from_rgb(0xb5, 0xbd, 0x68), true, "Done")
        );
        let quiet = m(StatusView::GoneQuiet);
        assert_eq!(
            (quiet.color, quiet.filled, quiet.label),
            (Color32::from_rgb(0xc5, 0xa4, 0x6a), false, "Gone quiet")
        );
        let working = m(StatusView::Working);
        assert_eq!(
            (working.color, working.filled, working.label),
            (Color32::from_rgb(0x81, 0xa2, 0xbe), false, "Working")
        );
        let new = m(StatusView::NewOutput);
        assert_eq!(
            (new.color, new.filled, new.small, new.label),
            (
                Color32::from_rgb(0x8a, 0x8a, 0x8a),
                true,
                true,
                "New output"
            )
        );
        assert!(!needs.small && !working.small);
        assert!(!failed.small && !done.small && !quiet.small);
    }

    #[test]
    fn seen_only_when_focused_and_visible() {
        let terms = views(&[(1, StatusView::Done), (2, StatusView::Failed)]);
        let mut sent = HashMap::new();
        assert_eq!(seen_to_send(false, &[t(1)], &terms, &mut sent), none());
        let msgs = seen_to_send(true, &[t(1)], &terms, &mut sent);
        assert_eq!(msgs, vec![ClientMsg::MarkSeen { term: t(1) }]);
        // Terminal 2 is not visible: nothing for it.
        assert!(!sent.contains_key(&t(2)));
    }

    #[test]
    fn seen_sent_once_per_status_change() {
        let mut sent = HashMap::new();
        let done = views(&[(1, StatusView::Done)]);
        assert_eq!(seen_to_send(true, &[t(1)], &done, &mut sent).len(), 1);
        assert_eq!(seen_to_send(true, &[t(1)], &done, &mut sent), none());
        let failed = views(&[(1, StatusView::Failed)]);
        assert_eq!(seen_to_send(true, &[t(1)], &failed, &mut sent).len(), 1);
        // Cleared by the server, then Done again: sent again.
        let idle = views(&[(1, StatusView::Idle)]);
        assert_eq!(seen_to_send(true, &[t(1)], &idle, &mut sent), none());
        assert_eq!(seen_to_send(true, &[t(1)], &failed, &mut sent).len(), 1);
    }

    #[test]
    fn a_status_change_while_hidden_is_sent_again_on_return() {
        let mut sent = HashMap::new();
        let done = views(&[(1, StatusView::Done)]);
        assert_eq!(seen_to_send(true, &[t(1)], &done, &mut sent).len(), 1);
        // The tab is switched away: terminal 1 goes Working, then Done again.
        let working = views(&[(1, StatusView::Working)]);
        assert_eq!(seen_to_send(true, &[t(2)], &working, &mut sent), none());
        assert_eq!(seen_to_send(true, &[t(2)], &done, &mut sent), none());
        // Back on it: the new Done is marked seen.
        assert_eq!(seen_to_send(true, &[t(1)], &done, &mut sent).len(), 1);
    }

    #[test]
    fn needs_you_is_never_auto_seen() {
        let terms = views(&[
            (1, StatusView::NeedsYou),
            (2, StatusView::Working),
            (3, StatusView::GoneQuiet),
        ]);
        let mut sent = HashMap::new();
        assert_eq!(
            seen_to_send(true, &[t(1), t(2), t(3)], &terms, &mut sent),
            none()
        );
    }
}
