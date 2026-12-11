//! A launch's handoff in single window mode (ADR-0031): running `jetty`,
//! `jetty --new-workspace` or `jetty --attach-workspace` while a window is
//! open attaches with `AttachTo::Handoff`. The window used most recently
//! ([`last_focused_window`](Router::last_focused_window)) carries out the
//! request and is raised with the launch's activation token; the launch is
//! answered `HandedOff` and its connection closes, so it exits without a
//! window. With no window open, `attach` maps the request to a normal attach
//! instead.

use jetty_core::{WindowId, WorkspaceId};
use jetty_protocol::{AttachTo, HandoffRequest, ServerMsg};

use super::Router;
use crate::client::ClientLink;

impl Router {
    /// Carries out launch `link`'s `request` in window `target`, then raises
    /// it with `activation_token` and answers the launch `HandedOff`:
    /// - `Raise` only raises, except that an empty window first gets a
    ///   workspace as a default attach would (the most recently detached
    ///   one, else a new one whose tab runs the launch's profile);
    /// - `NewWorkspace` switches `target` to a new workspace whose tab runs
    ///   the launch's profile (an empty window attaches it);
    /// - `Workspace` switches `target` to that workspace when it is detached;
    ///   one already shown in a window has that window raised instead, and an
    ///   unknown one changes nothing but the raise.
    pub(super) fn hand_off(
        &mut self,
        mut target: WindowId,
        request: HandoffRequest,
        activation_token: Option<String>,
        link: ClientLink,
    ) {
        match request {
            HandoffRequest::NewWorkspace { cwd_from } => {
                let to = AttachTo::NewWorkspace {
                    cwd_from,
                    name: None,
                };
                self.show_here(target, &to, link.launch.as_deref());
            }
            HandoffRequest::Workspace(id) => {
                let ws = WorkspaceId::from(id);
                match self.model.workspace(ws).and_then(|wk| wk.shown_in) {
                    Some(shown) => target = shown,
                    None => self.show_here(target, &AttachTo::Workspace(id), None),
                }
            }
            // A plain launch leaves the user a terminal: an empty window
            // attaches as `AttachTo::Default` would.
            HandoffRequest::Raise if !self.clients.contains_key(&target) => {
                self.attach_empty_window(target, &AttachTo::Default, link.launch.as_deref());
            }
            // `Raise`, and a request from a newer protocol: only the raise.
            _ => {}
        }
        // The view goes out (coalesced) before the `Raise` queued here.
        self.send(target, ServerMsg::Raise { activation_token });
        tracing::info!(
            window = target.get(),
            launch = link.window.get(),
            ?request,
            "launch handed off"
        );
        self.close_link_with(link.window, link, ServerMsg::HandedOff);
    }
}
