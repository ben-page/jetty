//! The one owner of the window's open dialog: [`DialogSlot`] holds it, and
//! only this module opens or closes it.
//!
//! [`ClientApp::open_dialog`] refuses while a dialog is open: nothing opens,
//! nothing is replaced (a consent request waits in the `ConsentQueue`
//! instead). Every way a dialog goes runs its duty once:
//! [`ClientApp::close_dialog`], for a dialog left without an answer (Cancel,
//! Escape, the window closing), puts back the settings a settings dialog
//! previewed and answers a consent dialog Not now on a live connection;
//! [`ClientApp::close_answered_dialog`], for a dialog whose own choice was
//! carried out (Save, a consent answer), runs none;
//! [`ClientApp::drop_dialog_on_reconnect`] restores the settings but answers
//! nothing, since the new server never asked.

use super::{ClientApp, Dialog};
use crate::ConnState;

/// The open dialog, if any. Code outside this module reads it and may edit
/// the open dialog's own state (its text field, its draft), but never opens,
/// replaces or closes it: that goes through [`ClientApp::open_dialog`] and
/// the closers below.
pub(super) struct DialogSlot(Option<Dialog>);

impl DialogSlot {
    /// No dialog open: for the app's constructors only.
    pub(super) fn empty() -> Self {
        Self(None)
    }

    /// Whether a dialog is open.
    pub(super) fn is_open(&self) -> bool {
        self.0.is_some()
    }

    /// The open dialog.
    pub(super) fn as_ref(&self) -> Option<&Dialog> {
        self.0.as_ref()
    }

    /// The open dialog, to edit its own state while it is drawn. Not for
    /// replacing it: `*d = …` would skip the refusal and the closing duty.
    pub(super) fn as_mut(&mut self) -> Option<&mut Dialog> {
        self.0.as_mut()
    }
}

impl ClientApp {
    /// Opens `d` unless a dialog is open; returns whether it opened. A
    /// refused opener changes nothing and sends nothing.
    pub(super) fn open_dialog(&mut self, d: Dialog) -> bool {
        if self.dialog.is_open() {
            return false;
        }
        self.dialog.0 = Some(d);
        true
    }

    /// Closes the open dialog left without an answer, running its duty: a
    /// settings dialog puts back the settings it previewed; a consent
    /// dialog answers Not now on a live connection.
    pub(super) fn close_dialog(&mut self) {
        match self.dialog.as_ref() {
            Some(Dialog::Settings(_)) => self.restore_settings(),
            Some(Dialog::Consent(c)) if self.conn_state() == Some(ConnState::Ready) => {
                self.send(crate::consent::close_reply(&c.view.adapter));
            }
            _ => {}
        }
        self.dialog.0 = None;
        self.repaint_for_waiting_consent();
    }

    /// Closes the open dialog after its own choice was carried out (Save,
    /// a consent answer): no duty runs.
    pub(super) fn close_answered_dialog(&mut self) {
        self.dialog.0 = None;
        self.repaint_for_waiting_consent();
    }

    /// Drops the open dialog on a reconnect: a settings dialog puts back
    /// the settings it previewed; a consent dialog answers nothing (the new
    /// server never asked, and the old one is gone).
    pub(super) fn drop_dialog_on_reconnect(&mut self) {
        if matches!(self.dialog.as_ref(), Some(Dialog::Settings(_))) {
            self.restore_settings();
        }
        self.dialog.0 = None;
    }

    /// The next consent dialog opens next frame, not on next input.
    fn repaint_for_waiting_consent(&self) {
        if self.consent_queue.is_waiting() {
            self.ctx.request_repaint();
        }
    }
}
