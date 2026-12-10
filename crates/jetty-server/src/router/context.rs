//! Terminal context in the router: a lookup asked of the context service
//! whenever a terminal's folder changes, and the service's answers stored in
//! the model and sent to the window showing the terminal. With auto
//! workspace per repo on, a first context or a change of repo may make its
//! workspace adopt the repo, a move into another repo is offered to the
//! window, and a probe's answer places the tab that waited for it.
//!
//! The router never waits on the service: every call only sends, and answers
//! come back as [`RouterMsg::Context`] through [`ContextToRouter`].

use crossbeam_channel::Sender;
use jetty_core::{ContextKey, ContextSink, Effect, GitContext, TerminalContext, TerminalId};
use jetty_protocol::ServerMsg;

use super::{Router, RouterMsg};
use crate::view::{wire_name, wire_path};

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

/// Busy polls between looks at the folders of terminals no window shows
/// (4 x 500 ms = 2 s).
const UNSHOWN_EVERY: u8 = 4;

impl Router {
    /// Called every busy poll; every [`UNSHOWN_EVERY`]th call observes the
    /// `/proc` folder of each live terminal that no window shows and whose
    /// shell reports none (one readlink each), so a detached terminal keeps
    /// its context. Shown terminals are observed by the busy poll itself.
    pub(super) fn observe_unshown_cwds(&mut self) {
        self.unshown_polls += 1;
        if self.unshown_polls < UNSHOWN_EVERY {
            return;
        }
        self.unshown_polls = 0;
        let unshown: Vec<TerminalId> = self
            .terms
            .keys()
            .copied()
            .filter(|t| !self.clients.values().any(|c| c.terms.contains(t)))
            .collect();
        self.observe_cwds(&unshown);
    }

    /// Asks the context service for terminal `t`'s context, when its folder
    /// is known. Called when the folder changes; the answer arrives later as
    /// [`RouterMsg::Context`].
    pub(super) fn locate_terminal(&self, t: TerminalId) {
        if let Some(cwd) = self.known_cwd(t) {
            self.context.locate(ContextKey::Terminal(t), cwd);
        }
    }

    /// Terminal `t`'s shell reported its folder (OSC 7). Only a folder on
    /// this machine is taken, so a shell over ssh never hands a remote path
    /// to a local launch, split, context lookup or restore; the last local
    /// folder stays. Returns whether the report was taken.
    pub(super) fn reported_cwd(&mut self, t: TerminalId, host: &str, path: String) -> bool {
        if !jetty_term::is_local_host(host, self.host_name.as_deref()) {
            return false;
        }
        if self.model.set_cwd(t, path) {
            self.locate_terminal(t);
        }
        true
    }

    /// An answer from the context service. A terminal's changed context is
    /// stored and the workspace holding it gets a new view (if a window shows
    /// it). A first context or a change of repo may make that workspace
    /// adopt the repo (when the terminal is its only one), and a move into
    /// another repo is offered to the window showing the terminal (when it
    /// can move out) ([`maybe_adopt`](Self::maybe_adopt),
    /// [`offer_repo`](Self::offer_repo)).
    /// A probe's answer places the tab waiting for it. Answers for closed
    /// terminals and placed tabs change nothing.
    pub(super) fn on_context(&mut self, key: ContextKey, ctx: TerminalContext) {
        match key {
            ContextKey::Terminal(t) => {
                let Some(change) = self.model.set_context(t, ctx) else {
                    return;
                };
                let holder = self
                    .model
                    .workspaces()
                    .find(|wk| wk.terminals().contains(&t))
                    .map(|wk| wk.id);
                let Some(ws) = holder else {
                    return;
                };
                self.apply(vec![Effect::WorkspaceChanged(ws)]);
                if change.first || change.repo_changed {
                    self.maybe_adopt(ws);
                }
                if let Some(git) = change.offer {
                    self.offer_repo(t, &git);
                }
            }
            ContextKey::Probe(id) => {
                if let Some(p) = self.pending_tabs.remove(&id) {
                    self.place_tab(p, Some(ctx));
                }
            }
        }
    }

    /// Offers the window showing terminal `t` a move to `git`'s repo
    /// workspace, when that window has auto workspace per repo on. The repo
    /// name is cut to the wire's cap.
    fn offer_repo(&mut self, t: TerminalId, git: &GitContext) {
        let holder = self
            .clients
            .iter()
            .find(|(_, c)| c.terms.contains(&t))
            .map(|(w, _)| *w);
        let Some(w) = holder.filter(|w| self.auto_on(*w)) else {
            return;
        };
        // A repo id longer than the wire carries gets no offer (its
        // terminal shows no context either).
        let Some(repo) = wire_path(git.repo.as_str()) else {
            return;
        };
        let msg = ServerMsg::RepoOffer {
            term: t.into(),
            repo,
            repo_name: wire_name(&git.repo_name),
        };
        self.send(w, msg);
    }
}

#[cfg(test)]
mod tests {
    use jetty_core::{Cwd, WindowId};
    use jetty_term::TermEvent;

    use crate::router::test_support::router;

    /// Delivers `ev` to the router as the PTY reader does.
    fn feed(r: &mut super::Router, t: jetty_core::TerminalId, ev: TermEvent) {
        r.pending.merge(t, vec![ev]);
        r.term_events(t);
    }

    fn report(host: &str, path: &str) -> TermEvent {
        TermEvent::Cwd {
            host: host.into(),
            path: path.into(),
        }
    }

    /// A folder reported from another host (a shell over ssh) is not a
    /// local folder: launches, splits, the context and restore keep the
    /// last local one.
    #[test]
    fn only_a_local_osc7_folder_is_the_terminals_folder() {
        let mut r = router();
        r.host_name = Some("box".into());
        let (ws, _) = r.model.attach_window(WindowId::from(1)).expect("attach");
        let t = r.model.workspace(ws).expect("workspace").terminals()[0];
        let cwd = |r: &super::Router| r.model.terminal(t).map(|i| i.cwd.clone());

        feed(&mut r, t, report("", "/a"));
        assert_eq!(cwd(&r), Some(Cwd::Reported("/a".into())));
        feed(&mut r, t, report("far", "/remote"));
        assert_eq!(cwd(&r), Some(Cwd::Reported("/a".into())));
        feed(&mut r, t, report("localhost", "/b"));
        assert_eq!(cwd(&r), Some(Cwd::Reported("/b".into())));
        feed(&mut r, t, report("BOX", "/c"));
        assert_eq!(cwd(&r), Some(Cwd::Reported("/c".into())));
    }
}
