//! Ending a whole workspace: every terminal of its tabs, then its scratch terminal.

use super::{Effect, Model};
use crate::ids::WorkspaceId;
use crate::time::UnixSeconds;

impl Model {
    /// Ends workspace `ws`: every terminal of its tabs, then its scratch terminal, each recorded in Recently closed
    /// (their running command kept, as for a close). The workspace is removed; the window showing it, if any, gets
    /// `CloseWindow` (the router first switches a switcher-mode window away). Unknown `ws`: no effects.
    pub fn end_workspace(&mut self, ws: WorkspaceId, now_unix: UnixSeconds) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get(&ws) else {
                return Vec::new();
            };
            // Tabs' terminals in tab order, then the scratch terminal. Removing the last tab retires the workspace, which
            // ends the scratch terminal; it is then gone from the model, so ending it here again is a no-op.
            let ts = wk.terminals();
            self.end_terminals(&ts, now_unix, true)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::layout::SplitDir;
    use crate::lifecycle::test_support::{first_terminal, run_command, two_windows, w};
    use crate::lifecycle::{Effect, Model};
    use crate::time::UnixSeconds;

    fn count(fx: &[Effect], e: &Effect) -> usize {
        fx.iter().filter(|x| *x == e).count()
    }

    #[test]
    fn end_workspace_ends_every_terminal_once() {
        let (mut m, a, _) = two_windows();
        let t0 = first_terminal(&m, a);
        m.split(a, t0, SplitDir::Right, None);
        m.toggle_scratch(a, None);
        let ts = m.workspace(a).unwrap().terminals();
        assert_eq!(ts.len(), 4);
        let before = m.recently_closed().len();
        let fx = m.end_workspace(a, UnixSeconds(9));
        for t in &ts {
            assert_eq!(count(&fx, &Effect::KillTerminal(*t)), 1);
            assert!(m.terminal(*t).is_none());
        }
        assert_eq!(m.recently_closed().len(), before + 4);
        assert_eq!(count(&fx, &Effect::PersistRecentlyClosed), 1);
        assert_eq!(count(&fx, &Effect::CloseWindow(w(1))), 1);
        assert!(m.workspaces().all(|wk| wk.id != a));
        assert!(m.workspace(a).is_none());
    }

    #[test]
    fn end_workspace_leaves_other_workspaces_alone() {
        let (mut m, a, b) = two_windows();
        let tb = first_terminal(&m, b);
        let before = m.workspace(b).unwrap().clone();
        let fx = m.end_workspace(a, UnixSeconds(9));
        assert!(!fx.contains(&Effect::WorkspaceChanged(b)));
        assert!(!fx.contains(&Effect::CloseWindow(w(2))));
        assert_eq!(m.workspace(b).unwrap(), &before);
        assert!(m.terminal(tb).is_some());
    }

    #[test]
    fn end_detached_workspace_closes_no_window() {
        let (mut m, a, _) = two_windows();
        m.detach_window(w(1), UnixSeconds(5));
        assert_eq!(m.detached(), &[a]);
        let fx = m.end_workspace(a, UnixSeconds(9));
        assert!(!fx.iter().any(|e| matches!(e, Effect::CloseWindow(_))));
        assert_eq!(m.detached(), []);
        assert!(m.workspace(a).is_none());
        assert!(fx.iter().any(|e| matches!(e, Effect::KillTerminal(_))));
    }

    #[test]
    fn end_the_last_workspace_lets_the_server_exit() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let fx = m.end_workspace(ws, UnixSeconds(9));
        assert!(fx.contains(&Effect::ServerMayExit));
        assert!(m.should_exit(0));
    }

    #[test]
    fn end_unknown_or_ended_workspace_does_nothing() {
        let (mut m, a, b) = two_windows();
        m.end_workspace(a, UnixSeconds(9));
        assert_eq!(m.end_workspace(a, UnixSeconds(10)), vec![]);
        m.end_workspace(b, UnixSeconds(11));
        assert_eq!(m.end_workspace(b, UnixSeconds(12)), vec![]);
    }

    #[test]
    fn end_workspace_records_running_commands() {
        let (mut m, a, _) = two_windows();
        let t = first_terminal(&m, a);
        run_command(&mut m, t, "npm run dev");
        m.end_workspace(a, UnixSeconds(9));
        let with = m
            .recently_closed()
            .iter()
            .filter(|r| r.last_command.as_deref() == Some("npm run dev"))
            .count();
        assert_eq!(with, 1);
    }
}
