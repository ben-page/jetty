//! The one owner of the window's open dialog: [`DialogSlot`] holds it, and
//! only this module opens or closes it.
//!
//! [`ClientApp::open_dialog`] refuses while a dialog is open: nothing opens,
//! nothing is replaced (a consent request waits in the `ConsentQueue`
//! instead). Every way a dialog goes runs its duty once:
//! [`ClientApp::close_dialog`], for a dialog left without an answer (Cancel,
//! Escape, the window closing), puts back the settings a settings dialog
//! previewed (unless its Save is pending: the reply applies what it sent)
//! and answers a consent dialog Not now on a live connection;
//! [`ClientApp::close_answered_dialog`], for a dialog whose own choice was
//! carried out (Save, a confirmation's OK, Rename, a re-run pick, a palette
//! entry, a consent answer), runs none;
//! [`ClientApp::drop_dialog_on_reconnect`] restores the settings (on the same
//! terms) but answers nothing, since the new server never asked.
//!
//! A dialog the user did not open (the consent dialog, which only the
//! server's request opens, and a restored terminal's held-command dialog)
//! comes up while the user is typing for a terminal,
//! so it arms before it takes an answer ([`ClientApp::arm_dialog`]): it
//! takes no key or pointer answer, Escape included, until [`ARMING_TIME`]
//! after it is first drawn and until every key and pointer button down at
//! that moment is released. A key or button held then stops holding it off
//! when egui reports it released, when the window loses focus, or
//! [`HELD_BOUND`] after it was first drawn, whichever comes first;
//! [`ARMING_TIME`] always applies. The frame that arms it still takes no
//! answer. Until then its buttons are drawn disabled and no widget keeps
//! egui's keyboard focus. A dialog the user opened is armed at once.
//!
//! A dialog that asks before doing something has no Enter default: Enter
//! and Space press only a focused button. Its first Tab (or Shift+Tab)
//! focuses its safe button (Cancel, Not now, Just Reopen), never the
//! leftmost, confirming one, so the habit Tab then Enter cannot confirm;
//! later Tabs move on in reading order ([`ClientApp::dialog_keyboard_start`]).
//! A newly opened dialog takes egui's keyboard focus from whatever held it
//! (the terminal area keeps Tab for itself).

use std::time::Duration;

use egui::{Event, InputState, Key, NUM_POINTER_BUTTONS, PointerButton};

use super::{ClientApp, Dialog};
use crate::ConnState;

/// How long a dialog the user did not open takes no answer after it is
/// first drawn, in seconds of egui's clock.
const ARMING_TIME: f64 = 0.5;

/// The longest a key or button held when the dialog is first drawn holds
/// off its arming, in seconds of egui's clock. egui tracks a key by its
/// logical key, so a key pressed as `1` and released under Shift as `!` can
/// read as down until the window loses focus; without this bound such a
/// dialog would not arm until then.
const HELD_BOUND: f64 = 2.0;

/// Every pointer button egui tracks, in [`Arming::Waiting`]'s order.
const BUTTONS: [PointerButton; NUM_POINTER_BUTTONS] = [
    PointerButton::Primary,
    PointerButton::Secondary,
    PointerButton::Middle,
    PointerButton::Extra1,
    PointerButton::Extra2,
];

/// Whether `e` presses Tab or Shift+Tab, egui's focus keys.
fn is_tab(e: &Event) -> bool {
    matches!(
        e,
        Event::Key { key: Key::Tab, pressed: true, modifiers, .. }
            if !modifiers.any() || modifiers.shift_only()
    )
}

/// Where egui's memory counts the dialogs opened so far.
fn opening_id() -> egui::Id {
    egui::Id::unique("jetty-dialog-opening")
}

/// Which opening the open dialog is: 1 for the first dialog this window
/// opened, one more for each after it. A per-opening salt (a fresh scroll
/// area, a focus given once) comes from it.
pub(super) fn opening(ctx: &egui::Context) -> u64 {
    ctx.data(|d| d.get_temp::<u64>(opening_id()).unwrap_or(0))
}

/// The open dialog, if any, and whether it takes answers yet. Code outside
/// this module reads it and may edit the open dialog's own state (its text
/// field, its draft), but never opens, replaces or closes it: that goes
/// through [`ClientApp::open_dialog`] and the closers below.
pub(super) struct DialogSlot {
    dialog: Option<Dialog>,
    arming: Arming,
    /// The opening ([`opening`]) whose keyboard start has run.
    keyboard_opening: u64,
}

/// Whether the open dialog takes answers yet.
enum Arming {
    /// It does: the user opened it, or it has armed.
    Armed,
    /// Opened by the server and not drawn yet.
    NotShown,
    /// Opened by the server and first drawn at `since` (egui's clock, in
    /// seconds); `keys` and `buttons` are what was down then and has not
    /// read as released since.
    Waiting {
        since: f64,
        keys: Vec<Key>,
        buttons: [bool; NUM_POINTER_BUTTONS],
    },
}

/// What the arming check found this frame.
enum Step {
    /// Answers count this frame.
    Armed,
    /// No answer counts this frame; check again in `recheck` even if no
    /// input comes.
    Unarmed { recheck: Duration },
}

impl Arming {
    /// How a newly opened `d` starts: unarmed unless the user opened it.
    fn for_dialog(d: &Dialog) -> Self {
        // Only the server's request opens a consent dialog, and only a restored workspace's view a held command's.
        if matches!(d, Dialog::Consent(_) | Dialog::Held { .. }) {
            Self::NotShown
        } else {
            Self::Armed
        }
    }

    /// Advances by this frame's input `i`. Records what is held on the
    /// first frame (the dialog's one allocation); later frames only drop
    /// what was released.
    fn step(&mut self, i: &InputState) -> Step {
        if matches!(self, Self::NotShown) {
            let mut buttons = [false; NUM_POINTER_BUTTONS];
            for (held, b) in buttons.iter_mut().zip(BUTTONS) {
                *held = i.pointer.button_down(b);
            }
            *self = Self::Waiting {
                since: i.time,
                keys: i.keys_down.iter().copied().collect(),
                buttons,
            };
        }
        let Self::Waiting {
            since,
            keys,
            buttons,
        } = self
        else {
            return Step::Armed;
        };
        let focus_lost = !i.focused
            || i.events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false)));
        if focus_lost {
            // egui forgets the keys down but not the buttons.
            keys.clear();
            *buttons = [false; NUM_POINTER_BUTTONS];
        } else {
            keys.retain(|k| i.key_down(*k));
            for (held, b) in buttons.iter_mut().zip(BUTTONS) {
                *held &= i.pointer.button_down(b);
            }
        }
        let shown_for = i.time - *since;
        let held = !keys.is_empty() || buttons.contains(&true);
        if shown_for >= ARMING_TIME && (!held || shown_for >= HELD_BOUND) {
            *self = Self::Armed;
            // This frame's release, or a repeat in it, must not answer the
            // dialog it arms: answers count from the next frame, drawn now.
            return Step::Unarmed {
                recheck: Duration::ZERO,
            };
        }
        let until = if held { HELD_BOUND } else { ARMING_TIME };
        Step::Unarmed {
            recheck: Duration::from_secs_f64((until - shown_for).max(0.0)),
        }
    }
}

impl DialogSlot {
    /// No dialog open: for the app's constructors only.
    pub(super) fn empty() -> Self {
        Self {
            dialog: None,
            arming: Arming::Armed,
            keyboard_opening: 0,
        }
    }

    /// Whether a dialog is open.
    pub(super) fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// The open dialog.
    pub(super) fn as_ref(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    /// The open dialog, to edit its own state while it is drawn. Not for
    /// replacing it: `*d = …` would skip the refusal and the closing duty.
    pub(super) fn as_mut(&mut self) -> Option<&mut Dialog> {
        self.dialog.as_mut()
    }

    /// Empties the slot.
    fn clear(&mut self) {
        self.dialog = None;
        self.arming = Arming::Armed;
    }
}

impl ClientApp {
    /// Opens `d` unless a dialog is open; returns whether it opened. A
    /// refused opener changes nothing and sends nothing. A dialog the user
    /// did not open starts unarmed (see the module docs).
    pub(super) fn open_dialog(&mut self, d: Dialog) -> bool {
        if self.dialog.is_open() {
            return false;
        }
        self.dialog.arming = Arming::for_dialog(&d);
        self.dialog.dialog = Some(d);
        self.ctx
            .data_mut(|data| *data.get_temp_mut_or_default::<u64>(opening_id()) += 1);
        true
    }

    /// Whether the open dialog takes answers this frame; called once a
    /// frame before it is drawn. While it does not, no widget keeps egui's
    /// keyboard focus: the focus the dialog opened over is taken here (egui
    /// would leave it for the dialog's first frame), and the dialog's
    /// disabled buttons take none. A repaint is asked for when it may arm.
    pub(super) fn arm_dialog(&mut self) -> bool {
        let step = self.ctx.input(|i| self.dialog.arming.step(i));
        match step {
            Step::Armed => true,
            Step::Unarmed { recheck } => {
                self.ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                self.ctx.request_repaint_after(recheck);
                false
            }
        }
    }

    /// Where the keyboard starts in the open dialog; called once a frame,
    /// after [`Self::arm_dialog`], with its answer `armed`. On a dialog's
    /// first frame whatever held egui's keyboard focus lets go. While no
    /// widget has the focus, an armed dialog's first Tab or Shift+Tab is held
    /// back from egui's focus order: returns `true`, and the dialog's safe
    /// button takes the focus as it is drawn.
    pub(super) fn dialog_keyboard_start(&mut self, armed: bool) -> bool {
        let now = opening(&self.ctx);
        if self.dialog.keyboard_opening != now {
            self.dialog.keyboard_opening = now;
            self.ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        let tab = self.ctx.input(|i| i.events.iter().any(is_tab));
        if armed && tab && self.ctx.memory(egui::Memory::focused).is_none() {
            self.ctx
                .memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            return true;
        }
        false
    }

    /// Closes the open dialog left without an answer, running its duty: a
    /// settings dialog puts back the settings it previewed, unless its Save
    /// is pending (its draft is what was sent, and the answer applies it or
    /// the file as read after a failure, `apply_file_reads`); a consent
    /// dialog answers Not now on a live connection.
    pub(super) fn close_dialog(&mut self) {
        #[cfg(test)]
        {
            self.recorded.unanswered_closes += 1;
        }
        match self.dialog.as_ref() {
            Some(Dialog::Settings(d)) if !d.saving => self.restore_settings(),
            Some(Dialog::Consent(c)) if self.conn_state() == Some(ConnState::Ready) => {
                self.send(crate::consent::close_reply(&c.view.adapter));
            }
            _ => {}
        }
        self.dialog.clear();
        self.repaint_for_waiting_consent();
    }

    /// Closes the open dialog after its own choice was carried out (Save, a
    /// confirmation's OK, Rename, a re-run pick, a palette entry, a consent
    /// answer): no duty runs.
    pub(super) fn close_answered_dialog(&mut self) {
        self.dialog.clear();
        self.repaint_for_waiting_consent();
    }

    /// Drops the open dialog on a reconnect: a settings dialog puts back
    /// the settings it previewed, unless its Save is pending (as
    /// [`Self::close_dialog`]); a consent dialog answers nothing (the new
    /// server never asked, and the old one is gone).
    pub(super) fn drop_dialog_on_reconnect(&mut self) {
        if matches!(self.dialog.as_ref(), Some(Dialog::Settings(d)) if !d.saving) {
            self.restore_settings();
        }
        self.dialog.clear();
    }

    /// The next consent dialog opens next frame, not on next input.
    fn repaint_for_waiting_consent(&self) {
        if self.consent_queue.is_waiting() {
            self.ctx.request_repaint();
        }
    }
}
