//! The dialogs the Overview asks for. The window shows each as one of its
//! own modal dialogs (over the overlay, holding the keyboard), so the
//! rename, confirmation and re-run dialogs are the window's existing ones.

use jetty_protocol::{ClientMsg, SessionId, TabId};

/// A dialog the overlay wants shown; the window takes it when no other
/// dialog is open.
#[derive(Clone, Debug, PartialEq)]
pub enum OverviewDialog {
    /// Ask before ending a terminal that is still running something.
    ConfirmEnd {
        /// The question.
        text: String,
        /// Sent when the user agrees.
        then: ClientMsg,
    },
    /// Ask for a tab's new name.
    Rename {
        /// The tab.
        tab: TabId,
        /// Its title now, the text the field starts with.
        title: String,
    },
    /// Reopen a recently closed session: the window's re-run dialog when it
    /// has a last command, else at once.
    Reopen(SessionId),
    /// Quit and End Everything, listing every terminal by workspace (D10).
    QuitAll {
        /// The list (`quit_all_text`).
        text: String,
    },
}
