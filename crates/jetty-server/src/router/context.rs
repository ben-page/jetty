//! Terminal context in the router: a lookup asked of the context service
//! whenever a terminal's folder changes, and the service's answers stored in
//! the model and sent to the window showing the terminal.
//!
//! The router never waits on the service: every call only sends, and answers
//! come back as [`RouterMsg::Context`] through [`ContextToRouter`].

use crossbeam_channel::Sender;
use jetty_core::{ContextKey, ContextSink, TerminalContext, TerminalId};

use super::{Router, RouterMsg};

/// The context service's sink: forwards every answer into the router's inbox.
pub(super) struct ContextToRouter {
    pub(super) tx: Sender<RouterMsg>,
}

impl ContextSink for ContextToRouter {
    /// Never blocks: the context host's `Drop` joins its thread, so a sink
    /// that waited on the router could deadlock against it. The inbox is
    /// unbounded, so `try_send` fails only once the router is gone, and the
    /// answer is then dropped.
    fn context(&self, key: ContextKey, ctx: TerminalContext) {
        let _ = self.tx.try_send(RouterMsg::Context(key, ctx));
    }
}

impl Router {
    /// Asks the context service for terminal `t`'s context, when its folder
    /// is known. Called when the folder changes; the answer arrives later as
    /// [`RouterMsg::Context`].
    pub(super) fn locate_terminal(&self, t: TerminalId) {
        if let Some(cwd) = self.known_cwd(t) {
            self.context.locate(ContextKey::Terminal(t), cwd);
        }
    }

    /// An answer from the context service. A terminal's changed context is
    /// stored and, if a window shows the workspace holding it, that window
    /// gets a new view. Answers for closed terminals change nothing.
    pub(super) fn on_context(&mut self, key: ContextKey, ctx: TerminalContext) {
        match key {
            ContextKey::Terminal(t) => {
                if self.model.set_context(t, ctx).is_none() {
                    return;
                }
                // Shown workspaces are exactly the attached clients' ones.
                let shown = self.clients.values().map(|c| c.workspace).find(|ws| {
                    self.model
                        .workspace(*ws)
                        .is_some_and(|wk| wk.terminals().contains(&t))
                });
                if let Some(ws) = shown {
                    self.refresh(ws);
                }
            }
            // Probes come with auto placement (a later change); nothing asks
            // for one yet.
            ContextKey::Probe(_) => {}
        }
    }
}
