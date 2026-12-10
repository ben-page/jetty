//! The tray helper (`jetty-tray`): a headless client that attaches to the server as the tray and turns the
//! Overview into desktop notifications and a tray icon, and desktop events back into server messages.
//!
//! The decisions are pure (no I/O; time arrives as `Instant` arguments): which desktop notifications to show
//! (`policy`), what the tray menu lists (`menu`) and what the badge looks like (`badge`). Around them:
//! the server connection ([`connect_tray`]), the service loop ([`TrayService`]) and its ports (`Notifier`,
//! `TrayIcon`, [`Launcher`], [`ConfigWriter`]), all in the tray's own types (`TrayModel`, `Notification`
//! and the events), with their implementations on Jetty's own D-Bus client (`dbus.rs`, the one place that
//! converts to `jetty-dbus` types), the desktop-services check, the record of hints given and the record of the
//! notifications on screen (`shown`), which the next helper closes.
//!
//! A desktop notification carries only the terminal's title, its status label, the program's own message (an OSC
//! 7501 `msg` or a forwarded OSC 9/99/777 text) and the workspace name ([`notification_text`]). That text comes from
//! terminal output and may be hostile: control characters are stripped, each part is capped, and markup is escaped
//! when the service renders it. Nothing else from the terminal reaches a notification.
//!
//! The server never depends on this crate (nor on `jetty-dbus`); only the `apps/tray` binary does.

mod badge;
mod conn;
mod dbus;
mod hints;
mod launch;
mod menu;
mod model;
mod policy;
mod ports;
mod service;
mod services_check;
mod settings_notice;
mod shown;

pub use conn::{ReadEnd, connect_tray};
pub use dbus::SniTray;
pub use hints::{FileHints, Hints};
pub use launch::{Launch, Launcher};
pub use menu::{MenuState, tray_model};
pub use model::{NotificationEvent, TrayEvent};
pub use ports::{ConfigWriter, HintStore, NotificationClient, ShownStore, Starter};
pub use service::{Ended, Inputs, TrayService};
pub use services_check::{ServiceCheck, check_services};
pub use settings_notice::SettingsError;
pub use shown::{FileShown, MaybeRecording, ProcessKey, RecordingNotifier, ShownRecord};

/// Everything that can go wrong in the helper.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TrayError {
    /// A socket or file operation failed, or a thread could not start.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// A D-Bus call failed.
    #[error("D-Bus: {0}")]
    Dbus(#[from] jetty_dbus::DbusError),
    /// The settings file could not be changed.
    #[error("settings: {0}")]
    Config(#[from] jetty_config::ConfigError),
    /// The server socket belongs to another user.
    #[error("the server socket belongs to another user")]
    UntrustedPeer,
    /// The server speaks another protocol version.
    #[error("the server (version {server_version}, protocol {server_proto}) is incompatible")]
    Incompatible {
        /// The server's version string.
        server_version: String,
        /// The server's protocol version.
        server_proto: u32,
    },
    /// The server did not complete the handshake.
    #[error("handshake with the server failed: {0}")]
    Handshake(&'static str),
}

#[cfg(test)]
mod fixtures {
    use jetty_protocol::{
        AttentionView, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace, StatusView,
        TabId, TerminalId, WindowId, WorkspaceId,
    };

    pub fn tid(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// A terminal titled `t<n>` in `status`, not looked at, attention normal.
    pub fn term(n: u64, status: StatusView) -> OverviewTerminal {
        let mut t = OverviewTerminal::default();
        t.view.id = tid(n);
        t.view.status = status;
        t.title = format!("t{n}");
        t
    }

    pub fn tab(terms: Vec<OverviewTerminal>) -> OverviewTab {
        let mut t = OverviewTab::default();
        t.id = TabId::from(1);
        t.title = "tab".into();
        t.terminals = terms;
        t
    }

    pub fn ws(
        id: u64,
        name: &str,
        window: Option<u64>,
        terms: Vec<OverviewTerminal>,
    ) -> OverviewWorkspace {
        let mut w = OverviewWorkspace::default();
        w.id = WorkspaceId::from(id);
        w.name = name.into();
        w.window = window.map(WindowId::from);
        w.tabs = vec![tab(terms)];
        w
    }

    pub fn view(workspaces: Vec<OverviewWorkspace>) -> OverviewView {
        let mut v = OverviewView::default();
        v.workspaces = workspaces;
        v
    }

    /// One workspace `w` with the given terminals.
    pub fn one(terms: Vec<OverviewTerminal>) -> OverviewView {
        view(vec![ws(1, "w", Some(1), terms)])
    }

    pub fn with(
        mut t: OverviewTerminal,
        f: impl FnOnce(&mut OverviewTerminal),
    ) -> OverviewTerminal {
        f(&mut t);
        t
    }

    pub fn muted() -> impl FnOnce(&mut OverviewTerminal) {
        |t| t.attention = AttentionView::Muted
    }
}
