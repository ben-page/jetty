//! The banner's rules: what it says and which buttons it offers for each
//! state of the link, as a pure decision ([`banner`]) the view draws. An
//! older server offers "Restart Now…" and "Later" (see [`ClientApp::later`]).

use jetty_protocol::PROTO_VERSION;
use std::cmp::Ordering;

use super::{ClientApp, Link};
use crate::conn::ConnState;

/// The link as the banner sees it, so [`banner`] needs no socket.
pub(super) enum LinkStatus<'a> {
    Connecting,
    Failed(&'a str),
    Conn(ConnState),
}

impl<'a> LinkStatus<'a> {
    pub(super) fn of(link: &'a Link) -> Self {
        match link {
            Link::Connecting(_) => Self::Connecting,
            Link::Failed(e) => Self::Failed(e),
            Link::Live(c) => Self::Conn(c.state()),
        }
    }
}

/// The banner's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BannerAction {
    /// No button.
    None,
    /// "Restart": connect again, starting the server if needed.
    Reconnect,
    /// "Restart Now…" (stop the older server and start this version's, once
    /// confirmed) and "Later". Later closes the window when the server
    /// refused it (`closes_window`), and otherwise hides the banner.
    RestartNowOrLater { closes_window: bool },
}

/// What the banner shows for `link`, given the negotiated protocol version
/// (`None` before `Welcome`) and whether the user chose Later on a connected
/// window.
pub(super) fn banner(
    link: &LinkStatus,
    negotiated: Option<u32>,
    later: bool,
) -> Option<(String, BannerAction)> {
    match link {
        LinkStatus::Connecting | LinkStatus::Conn(ConnState::Connecting) => {
            Some(("Connecting to the Jetty server…".into(), BannerAction::None))
        }
        LinkStatus::Failed(text) => Some(((*text).to_owned(), BannerAction::Reconnect)),
        LinkStatus::Conn(ConnState::ServerGone) => {
            Some(("The Jetty server stopped.".into(), BannerAction::Reconnect))
        }
        LinkStatus::Conn(ConnState::Incompatible {
            server_version,
            server_proto,
        }) => Some(incompatible_banner(server_version, *server_proto)),
        // Unreachable while one protocol version is supported: the window
        // works, and the server is older than this build.
        LinkStatus::Conn(ConnState::Ready) => match negotiated {
            Some(n) if n < PROTO_VERSION && !later => Some((
                format!(
                    "The Jetty server is from an older version (protocol {n}). Restart it to \
                     finish the update; every terminal ends."
                ),
                BannerAction::RestartNowOrLater {
                    closes_window: false,
                },
            )),
            _ => None,
        },
        LinkStatus::Conn(ConnState::Closed | ConnState::HandedOff) => None,
    }
}

/// The banner for a server speaking protocol `server_proto`: an older one
/// can be restarted from here or left for later; for a newer one this window
/// must go.
fn incompatible_banner(server_version: &str, server_proto: u32) -> (String, BannerAction) {
    let ours = env!("CARGO_PKG_VERSION");
    match server_proto.cmp(&PROTO_VERSION) {
        Ordering::Less => {
            let (server, window) = builds(server_version, server_proto);
            (
                format!(
                    "Jetty was updated: the running server ({server}) is older than this window \
                     ({window}). Restart it now (every terminal ends) or later (this window \
                     closes; your other windows keep working)."
                ),
                BannerAction::RestartNowOrLater {
                    closes_window: true,
                },
            )
        }
        Ordering::Greater => {
            let (server, window) = builds(server_version, server_proto);
            (
                format!(
                    "This window ({window}) is older than the running server ({server}). Close \
                     it and start Jetty again."
                ),
                BannerAction::None,
            )
        }
        // A server of this protocol does not refuse this window; never offer
        // to stop it.
        Ordering::Equal => (
            format!(
                "The running Jetty server (version {server_version}, protocol {server_proto}) \
                 refused this window (version {ours}, protocol {PROTO_VERSION})."
            ),
            BannerAction::None,
        ),
    }
}

/// How the banner names the server's build and this window's, for a server
/// of version `server_version` speaking another protocol: by version, unless
/// the versions are the same (the version is not bumped for every protocol
/// change), and then by protocol, so the two never read alike.
fn builds(server_version: &str, server_proto: u32) -> (String, String) {
    let ours = env!("CARGO_PKG_VERSION");
    if server_version == ours {
        (
            format!("protocol {server_proto}"),
            format!("protocol {PROTO_VERSION}"),
        )
    } else {
        (
            format!("version {server_version}"),
            format!("version {ours}"),
        )
    }
}

impl ClientApp {
    /// The banner for this window's link.
    pub(super) fn current_banner(&self) -> Option<(String, BannerAction)> {
        let negotiated = match &self.link {
            Link::Live(c) => c.proto(),
            _ => None,
        };
        banner(&LinkStatus::of(&self.link), negotiated, self.restart_later)
    }

    /// "Later": closes a window the server refused, with no `Detach` (the
    /// server never attached it); on a connected window, hides the banner.
    pub(super) fn later(&mut self, closes_window: bool) {
        if closes_window {
            self.detached = true;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.restart_later = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: u32 = PROTO_VERSION;

    fn incompatible(server_proto: u32) -> LinkStatus<'static> {
        LinkStatus::Conn(ConnState::Incompatible {
            server_version: "0.0.9".into(),
            server_proto,
        })
    }

    #[test]
    fn older_server_offers_restart_now_and_later() {
        let (text, action) = banner(&incompatible(P - 1), None, false).expect("banner");
        assert_eq!(
            action,
            BannerAction::RestartNowOrLater {
                closes_window: true
            }
        );
        assert_eq!(
            text,
            format!(
                "Jetty was updated: the running server (version 0.0.9) is older than this \
                 window (version {}). Restart it now (every terminal ends) or later (this window \
                 closes; your other windows keep working).",
                env!("CARGO_PKG_VERSION"),
            )
        );
    }

    #[test]
    fn newer_server_offers_no_button() {
        let (text, action) = banner(&incompatible(P + 1), None, false).expect("banner");
        assert_eq!(action, BannerAction::None);
        assert_eq!(
            text,
            format!(
                "This window (version {}) is older than the running server (version 0.0.9). \
                 Close it and start Jetty again.",
                env!("CARGO_PKG_VERSION"),
            )
        );
    }

    #[test]
    fn a_server_of_this_version_is_told_apart_by_its_protocol() {
        let ours = env!("CARGO_PKG_VERSION");
        let same = |server_proto| {
            LinkStatus::Conn(ConnState::Incompatible {
                server_version: ours.into(),
                server_proto,
            })
        };
        let (older, _) = banner(&same(P - 1), None, false).expect("banner");
        assert_eq!(
            older,
            format!(
                "Jetty was updated: the running server (protocol {}) is older than this window \
                 (protocol {P}). Restart it now (every terminal ends) or later (this window \
                 closes; your other windows keep working).",
                P - 1
            )
        );
        let (newer, _) = banner(&same(P + 1), None, false).expect("banner");
        assert_eq!(
            newer,
            format!(
                "This window (protocol {P}) is older than the running server (protocol {}). \
                 Close it and start Jetty again.",
                P + 1
            )
        );
        assert!(!older.contains(ours) && !newer.contains(ours));
    }

    #[test]
    fn connected_on_an_older_protocol_offers_later_that_hides() {
        let ready = || LinkStatus::Conn(ConnState::Ready);
        let (text, action) = banner(&ready(), Some(P - 1), false).expect("banner");
        assert_eq!(
            action,
            BannerAction::RestartNowOrLater {
                closes_window: false
            }
        );
        assert_eq!(
            text,
            format!(
                "The Jetty server is from an older version (protocol {}). Restart it to finish \
                 the update; every terminal ends.",
                P - 1
            )
        );
        assert_eq!(banner(&ready(), Some(P - 1), true), None);
    }

    #[test]
    fn connected_on_this_protocol_shows_nothing() {
        let ready = LinkStatus::Conn(ConnState::Ready);
        assert_eq!(banner(&ready, Some(P), false), None);
        assert_eq!(banner(&ready, None, false), None);
    }

    #[test]
    fn the_other_states_keep_their_actions() {
        assert_eq!(
            banner(&LinkStatus::Conn(ConnState::ServerGone), None, false).map(|b| b.1),
            Some(BannerAction::Reconnect)
        );
        assert_eq!(
            banner(&LinkStatus::Failed("x"), None, false),
            Some(("x".to_owned(), BannerAction::Reconnect))
        );
        assert_eq!(
            banner(&LinkStatus::Connecting, None, false).map(|b| b.1),
            Some(BannerAction::None)
        );
        assert_eq!(
            banner(&LinkStatus::Conn(ConnState::Closed), None, false),
            None
        );
    }

    #[test]
    fn later_closes_a_refused_window() {
        let mut app = ClientApp::for_test();
        let out = app.frame_in(
            super::super::test_support::AREA,
            1.0,
            Vec::new(),
            |app, _| {
                app.later(true);
            },
        );
        let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            commands.contains(&egui::ViewportCommand::Close),
            "{commands:?}"
        );
        assert_eq!(app.take_sent(), Vec::new(), "no Detach");
        assert!(app.detached, "on_exit sends no Detach either");
    }

    #[test]
    fn later_on_a_connected_window_hides_the_banner() {
        let mut app = ClientApp::for_test();
        app.later(false);
        assert!(app.restart_later);
        assert_eq!(app.take_sent(), Vec::new());
    }
}
