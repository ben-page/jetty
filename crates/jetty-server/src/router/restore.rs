//! Saved workspace layouts (ADR-0032): restored at start as detached workspaces with fresh shells, saved as they
//! change, kept through a restart, cleared by Quit and End Everything; and a restored terminal's held command, run
//! or dismissed when its window answers the re-run prompt.

use std::time::Instant;

use jetty_core::{CommandPhase, Effect, TerminalId, WindowId};
use jetty_protocol::ServerMsg;

use super::panics::contained;
use super::{Router, now_unix};

impl Router {
    /// Restores the layouts loaded at start, once.
    pub(super) fn restore_layouts(&mut self) {
        let Some(saved) = self.to_restore.take() else {
            return;
        };
        if saved.workspaces.is_empty() {
            return;
        }
        let count = saved.workspaces.len();
        let (model, agents) = (&mut self.model, &self.agents);
        let resume = |a: &_, s: &_| agents.resume_command(a, s);
        // A file that makes the restore panic must not make every later start panic: it is replaced by an empty one.
        let Some(fx) = contained("restoring the saved layouts", || {
            model.restore(saved, &resume, now_unix())
        }) else {
            self.persist.save_layout(self.layouts.clear());
            return;
        };
        tracing::info!(workspaces = count, "restored the saved workspace layouts");
        self.apply(fx);
    }

    /// Sends the layouts to the persist thread when a save is due and they changed.
    pub(super) fn save_layouts_if_due(&mut self) {
        if let Some(l) = self
            .layouts
            .due(Instant::now(), || self.model.saved_layout())
        {
            self.persist.save_layout(l);
        }
    }

    /// `SIGTERM` (a reboot, a logout, a newer client restarting the server): notes every terminal's folder, saves the
    /// layouts (unless a terminal already ended on its own, see `LayoutSaver::freeze`), and ends every terminal
    /// without recording it in Recently closed: the next server restores them.
    pub(super) fn end_for_restart(&mut self) -> Vec<Effect> {
        // Before anything is closed, as for Quit and End Everything (see `exit`).
        self.stop_listening();
        let ts: Vec<TerminalId> = self.terms.keys().copied().collect();
        self.observe_cwds(&ts);
        if let Some(l) = self.layouts.freeze(|| self.model.saved_layout()) {
            self.persist.save_layout(l);
        }
        self.model.end_for_restart()
    }

    /// The user's Quit and End Everything: [`end_everything`](Self::end_everything), and the saved layouts are
    /// cleared at once, so nothing is restored.
    pub(super) fn quit_all_clearing(&mut self) -> Vec<Effect> {
        let fx = self.end_everything(now_unix());
        self.persist.save_layout(self.layouts.clear());
        fx
    }

    /// Window `w` answered terminal `t`'s re-run prompt: with `run`, its held command is typed at the shell's prompt;
    /// without, it is dropped. A terminal running a program keeps
    /// its command held and the window is told why. Only a terminal of `w`'s workspace.
    pub(super) fn answer_held(&mut self, w: WindowId, t: TerminalId, run: bool) {
        if self.owned(w, t).is_none() {
            return;
        }
        let Some(ws) = self.model.workspace_of(t) else {
            return;
        };
        let busy = self.status.foreground_is_shell(t) == Some(false)
            || self
                .model
                .terminal(t)
                .is_some_and(|i| i.command.phase() == CommandPhase::Running);
        if run && busy {
            self.send(
                w,
                ServerMsg::Notice {
                    text: "A program is running in that terminal; its held command waits."
                        .to_owned(),
                },
            );
            return;
        }
        let Some(text) = self.model.take_held(t) else {
            return;
        };
        // Typed at once, in the terminal's paste mode: the window asks only once the shell is shown, and a shell
        // without integration reports no prompt to wait for.
        if run {
            self.guarded(w, t, "run held command", |h| {
                let bracketed = h.state().lock().modes().bracketed_paste;
                h.write(jetty_core::rerun_input(&text, bracketed));
            });
        }
        self.apply(vec![Effect::WorkspaceChanged(ws)]);
    }
}
