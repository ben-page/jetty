//! Wayland activation: raise a client window, and hand the right to raise to another window.
//!
//! winit 0.30 on Wayland cannot raise an existing window: `focus_window` does nothing, and
//! `request_activation_token` sends no input serial, so compositors with focus stealing prevention ignore the
//! token. This capability of the [`WaylandSession`] turns the latest input serial on our surface (learned by the
//! seats, [`super::seat`]) into an `xdg_activation_v1` token for another window to use, or uses a token to
//! activate our surface. A compositor without `xdg_activation_v1` leaves the session without this capability
//! ([`WaylandSession::can_activate`]).

use raw_window_handle::HasDisplayHandle;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{
    self, XdgActivationTokenV1,
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use super::{State, WaylandSession};
use crate::PlatformError;

/// The longest activation token, in bytes, that [`WaylandSession`] passes on or accepts: the wire protocol's cap
/// (`jetty_protocol::MAX_ACTIVATION_TOKEN`, checked by `jetty_protocol::valid_activation_token`). jetty-platform
/// does not depend on jetty-protocol (standards §1.2), so the rule is repeated here; a jetty-ui test pins the two
/// together.
pub const MAX_ACTIVATION_TOKEN: usize = 256;

impl WaylandSession {
    /// Whether the compositor offers `xdg_activation_v1`, so tokens and activation work. Without it
    /// [`request_token`](Self::request_token) does nothing, [`poll_token`](Self::poll_token) is `None` and
    /// [`activate`](Self::activate) fails.
    #[must_use]
    pub fn can_activate(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.state.activation.is_some())
    }

    /// Starts a token request for our surface with the latest input serial and its seat.
    ///
    /// Without an input serial on our surface the request goes out without one; the compositor then decides
    /// whether the token may raise anything. A request still in flight is replaced. If the request cannot be sent
    /// (the connection is dead), [`poll_token`](Self::poll_token) stays `None`. Does nothing when `display` is not
    /// the adopted display, or when the compositor offers no `xdg_activation_v1`
    /// ([`can_activate`](Self::can_activate)).
    pub fn request_token(&mut self, display: &impl HasDisplayHandle) {
        let Some(_live) = self.proof(display) else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let state = &mut session.state;
        let Some(activation) = state.activation.as_ref() else {
            return;
        };
        if let Some(old) = state.pending.take() {
            old.destroy();
        }
        let token = activation.get_activation_token(&session.qh, ());
        if let Some((serial, seat)) = state.tracker.latest()
            && let Some(seat) = state.seats.iter().find(|s| s.name == seat)
        {
            token.set_serial(serial, &seat.proxy);
        }
        token.set_surface(&state.surface);
        token.commit();
        state.pending = Some(token);
        let _ = session.flush("flush");
    }

    /// The token once the compositor answers; None while pending, and when `display` is not the adopted display
    /// (the token is kept for a call with the right one). A token the compositor sent that breaks the activation
    /// token rule is dropped, so this never returns one.
    pub fn poll_token(&mut self, display: &impl HasDisplayHandle) -> Option<String> {
        let _live = self.proof(display)?;
        self.session.as_mut()?.state.token.take()
    }

    /// Activates our surface with a token another client obtained.
    ///
    /// # Errors
    /// [`PlatformError::InvalidActivationToken`] (before any Wayland request) when the token is empty, longer than
    /// 256 bytes or not printable, non-space ASCII; [`PlatformError::Wayland`] when `display` is not the adopted
    /// display, the compositor offers no `xdg_activation_v1`, the surface is gone or the connection failed.
    pub fn activate(
        &mut self,
        display: &impl HasDisplayHandle,
        token: &str,
    ) -> Result<(), PlatformError> {
        check_token(token)?;
        let not_live = || PlatformError::Wayland {
            context: "activate",
            message: "the display handle is not this window's Wayland display".to_owned(),
        };
        let _live = self.proof(display).ok_or_else(not_live)?;
        let session = self.session.as_mut().ok_or_else(not_live)?;
        let state = &session.state;
        let Some(activation) = state.activation.as_ref() else {
            return Err(PlatformError::Wayland {
                context: "activate",
                message: "the compositor offers no xdg_activation_v1".to_owned(),
            });
        };
        if !state.surface.is_alive() {
            return Err(PlatformError::Wayland {
                context: "activate",
                message: "the window's surface is gone".to_owned(),
            });
        }
        activation.activate(token.to_owned(), &state.surface);
        session.flush("activate")
    }
}

/// The activation token rule: non-empty, at most [`MAX_ACTIVATION_TOKEN`] bytes, every byte printable, non-space
/// ASCII (`0x21..=0x7e`). The protocol allows an absent token, never an empty one we would send.
fn check_token(token: &str) -> Result<(), PlatformError> {
    let valid = !token.is_empty()
        && token.len() <= MAX_ACTIVATION_TOKEN
        && token.bytes().all(|b| b.is_ascii_graphic());
    if valid {
        Ok(())
    } else {
        Err(PlatformError::InvalidActivationToken)
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
    /// `xdg_activation_v1` has no events.
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for State {
    /// The compositor's answer to [`WaylandSession::request_token`]; answers to a replaced request are dropped.
    fn event(
        state: &mut Self,
        token: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let xdg_activation_token_v1::Event::Done { token: value } = event else {
            return;
        };
        if state.pending.as_ref() == Some(token) {
            state.pending = None;
            token.destroy();
            // Tokens are checked before any use: one that breaks the rule is dropped, never handed on.
            state.token = check_token(&value).is_ok().then_some(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_token_applies_the_protocol_rule() {
        let longest = "a".repeat(256);
        for good in ["x", "kwin-12345_abc.DEF~!", longest.as_str()] {
            assert!(check_token(good).is_ok(), "{good:?} is a valid token");
        }
        let too_long = "a".repeat(257);
        for bad in [
            "",
            " ",
            "has space",
            "tab\there",
            "new\nline",
            "nul\0",
            "\u{7f}",
            "caf\u{e9}",
            too_long.as_str(),
        ] {
            assert!(
                matches!(check_token(bad), Err(PlatformError::InvalidActivationToken)),
                "{bad:?} is refused"
            );
        }
    }
}
