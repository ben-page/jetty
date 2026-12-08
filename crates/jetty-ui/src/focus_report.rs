//! Which terminal the keyboard's focus is on, and the reports a change owes.
//!
//! A terminal has focus when its window has focus and it is the keyboard's
//! target. The server relays each change to the program, which asked for focus
//! reports or did not.

use jetty_protocol::TerminalId;

/// The keyboard's focus: whether the window has it, and the terminal it
/// drives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FocusState {
    /// Whether the window has the operating system's keyboard focus.
    pub window: bool,
    /// The terminal that receives typing.
    pub target: Option<TerminalId>,
}

impl FocusState {
    /// The terminal that has focus, if any.
    fn focused(self) -> Option<TerminalId> {
        self.window.then_some(self.target).flatten()
    }
}

/// Pushes `(terminal, focused)` for each terminal whose focus differs between
/// `before` and `after`: the one that lost focus first, then the one that
/// gained it. Nothing is pushed when the focused terminal is the same.
pub fn focus_changes(before: FocusState, after: FocusState, out: &mut Vec<(TerminalId, bool)>) {
    let (was, is) = (before.focused(), after.focused());
    if was == is {
        return;
    }
    out.extend(was.map(|t| (t, false)));
    out.extend(is.map(|t| (t, true)));
}

/// The focus to remember after a frame that observed `after`. While the link
/// is not `live` a report would be dropped, so the state stays at `before`
/// and the change is reported once the link is up.
#[must_use]
pub fn remembered_focus(before: FocusState, after: FocusState, live: bool) -> FocusState {
    if live { after } else { before }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(window: bool, target: Option<u64>) -> FocusState {
        FocusState {
            window,
            target: target.map(TerminalId::from),
        }
    }

    fn changes(before: FocusState, after: FocusState) -> Vec<(TerminalId, bool)> {
        let mut out = Vec::new();
        focus_changes(before, after, &mut out);
        out
    }

    fn none() -> Vec<(TerminalId, bool)> {
        Vec::new()
    }

    fn id(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    #[test]
    fn window_focus_gained_reports_in_for_the_target() {
        assert_eq!(
            changes(state(false, Some(1)), state(true, Some(1))),
            [(id(1), true)]
        );
    }

    #[test]
    fn window_focus_lost_reports_out() {
        assert_eq!(
            changes(state(true, Some(1)), state(false, Some(1))),
            [(id(1), false)]
        );
    }

    #[test]
    fn target_change_while_focused_reports_out_then_in() {
        assert_eq!(
            changes(state(true, Some(1)), state(true, Some(2))),
            [(id(1), false), (id(2), true)]
        );
    }

    #[test]
    fn target_change_while_unfocused_reports_nothing() {
        assert_eq!(
            changes(state(false, Some(1)), state(false, Some(2))),
            none()
        );
    }

    #[test]
    fn target_gone_reports_out() {
        assert_eq!(
            changes(state(true, Some(1)), state(true, None)),
            [(id(1), false)]
        );
    }

    #[test]
    fn no_change_reports_nothing() {
        assert_eq!(changes(state(true, Some(1)), state(true, Some(1))), none());
    }

    #[test]
    fn focus_is_not_remembered_while_the_link_is_down() {
        let (before, after) = (FocusState::default(), state(true, Some(1)));
        assert_eq!(remembered_focus(before, after, false), before);
        assert_eq!(remembered_focus(before, after, true), after);
    }
}
