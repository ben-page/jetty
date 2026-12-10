//! Command tracking on the model: arming shell integration and applying
//! shell marks, and (in the tests) the last command a closed session keeps
//! for Reopen to run again.

use super::Model;
use crate::command::{CommandEvent, ShellMark};
use crate::ids::TerminalId;

impl Model {
    /// Arms a terminal's command tracking with the integration nonce;
    /// unknown terminals are ignored.
    pub fn arm_shell_integration(&mut self, t: TerminalId, nonce: String) {
        checked!(self, {
            if let Some(info) = self.terminals.get_mut(&t) {
                info.command.arm(nonce);
            }
        });
    }

    /// Applies a shell mark to a terminal's command state, pushing resulting
    /// events onto `out`; unknown terminals are ignored.
    pub fn shell_mark(&mut self, t: TerminalId, mark: ShellMark, out: &mut Vec<CommandEvent>) {
        checked!(self, {
            if let Some(info) = self.terminals.get_mut(&t) {
                info.command.apply(mark, out);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::command::{MarkKind, ShellMark};
    use crate::ids::{TerminalId, WorkspaceId};
    use crate::lifecycle::test_support::{run_command, spawned, w};
    use crate::lifecycle::{Effect, Model};
    use crate::model::Launch;
    use crate::time::UnixSeconds;

    fn mark(kind: MarkKind) -> ShellMark {
        ShellMark {
            kind,
            nonce: Some("n".into()),
        }
    }

    fn two_tabs() -> (Model, WorkspaceId, TerminalId) {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, Some("/proj".into()));
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        (m, ws, t)
    }

    #[test]
    fn closing_a_running_trusted_command_records_it() {
        let (mut m, _, t) = two_tabs();
        run_command(&mut m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        assert_eq!(
            m.recently_closed()[0].last_command.as_deref(),
            Some("tail -f log")
        );
    }

    #[test]
    fn closing_an_idle_shell_records_no_command() {
        let (mut m, _, t) = two_tabs();
        m.arm_shell_integration(t, "n".into());
        let mut out = Vec::new();
        for kind in [
            MarkKind::PromptStart,
            MarkKind::CommandLine("ls".into()),
            MarkKind::CommandStart,
            MarkKind::CommandEnd { exit: Some(0) },
            MarkKind::PromptStart,
        ] {
            m.shell_mark(t, mark(kind), &mut out);
        }
        m.close_terminal(t, UnixSeconds(5));
        assert_eq!(m.recently_closed()[0].last_command, None);
    }

    #[test]
    fn a_shell_that_exits_on_its_own_records_no_command() {
        // The user typed `exit`: the shell reported it as the running
        // command, then ended without Jetty killing it.
        let (mut m, _, t) = two_tabs();
        run_command(&mut m, t, "exit");
        m.terminal_exited(t, UnixSeconds(5));
        let rec = &m.recently_closed()[0];
        assert_eq!(rec.last_command, None);
        assert_eq!(rec.cwd.as_deref(), Some("/proj"), "the session is kept");
    }

    #[test]
    fn quit_all_records_running_commands() {
        let (mut m, _, t) = two_tabs();
        run_command(&mut m, t, "npm run dev");
        m.quit_all(UnixSeconds(9));
        let with: Vec<_> = m
            .recently_closed()
            .iter()
            .filter(|r| r.last_command.as_deref() == Some("npm run dev"))
            .collect();
        assert_eq!(with.len(), 1);
        assert_eq!(m.recently_closed().len(), 2);
    }

    #[test]
    fn reopen_with_rerun_types_the_command_at_first_prompt() {
        let (mut m, ws, t) = two_tabs();
        run_command(&mut m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, true, None);
        let new = spawned(&fx)[0];
        assert!(fx.contains(&Effect::TypeAtFirstPrompt {
            id: new,
            text: "tail -f log".into()
        }));
    }

    #[test]
    fn reopen_without_rerun_or_without_a_command_types_nothing() {
        let (mut m, ws, t) = two_tabs();
        run_command(&mut m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, false, None);
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );

        m.new_tab(ws, None);
        let plain = m
            .workspace(ws)
            .unwrap()
            .tabs
            .last()
            .unwrap()
            .layout
            .terminals()[0];
        m.close_terminal(plain, UnixSeconds(6));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, true, None);
        assert_eq!(spawned(&fx).len(), 1);
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );
    }

    fn profile_launch(command: &[&str]) -> Launch {
        Launch {
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            profile: Some("Claude Code here".into()),
            ..Launch::default()
        }
    }

    #[test]
    fn close_records_the_profile() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let fx = m.new_tab_with(ws, None, profile_launch(&["claude"]));
        m.close_terminal(spawned(&fx)[0], UnixSeconds(5));
        assert_eq!(
            m.recently_closed()[0].profile.as_deref(),
            Some("Claude Code here")
        );
    }

    #[test]
    fn reopen_with_launch_starts_it_in_the_records_folder() {
        let (mut m, ws, t) = two_tabs();
        m.close_terminal(t, UnixSeconds(5));
        let sid = m.recently_closed()[0].id;
        let launch = profile_launch(&["claude"]);
        let fx = m.reopen_closed(ws, sid, false, Some(launch.clone()));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd, launch: l, .. }
                if cwd.as_deref() == Some("/proj") && *l == launch
        ));
        let new = spawned(&fx)[0];
        assert_eq!(
            m.terminal(new).unwrap().profile.as_deref(),
            Some("Claude Code here")
        );
    }

    #[test]
    fn reopen_with_a_command_launch_does_not_rerun() {
        let (mut m, ws, t) = two_tabs();
        run_command(&mut m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, true, Some(profile_launch(&["claude"])));
        assert_eq!(spawned(&fx).len(), 1);
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );

        // A shell launch (empty command) still types it.
        let (mut m, ws, t) = two_tabs();
        run_command(&mut m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, true, Some(profile_launch(&[])));
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );
    }

    #[test]
    fn shell_mark_for_an_unknown_terminal_is_ignored() {
        let mut m = Model::new(vec![]);
        let mut out = Vec::new();
        m.arm_shell_integration(TerminalId::from(99), "n".into());
        m.shell_mark(TerminalId::from(99), mark(MarkKind::PromptStart), &mut out);
        assert_eq!(out, Vec::new());
    }
}
