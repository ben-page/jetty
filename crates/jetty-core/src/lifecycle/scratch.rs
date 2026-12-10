//! The scratch terminal: one drop-down terminal per workspace.

use super::{Effect, Model};
use crate::ids::WorkspaceId;
use crate::layout::Layout;
use crate::model::{Launch, Scratch, Tab};

impl Model {
    /// No scratch yet: starts one, shown. Its folder is the one the active tab's focused terminal's shell reported,
    /// else `live_cwd` (the folder the OS reports for that terminal now, passed by the adapter), else the one last
    /// observed for it. Otherwise flips `shown`. Unknown `ws`: no effects.
    pub fn toggle_scratch(&mut self, ws: WorkspaceId, live_cwd: Option<String>) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get_mut(&ws) else {
                return Vec::new();
            };
            if let Some(scratch) = &mut wk.scratch {
                scratch.shown = !scratch.shown;
                return vec![Effect::WorkspaceChanged(ws)];
            }
            let cwd = match wk.tabs.get(wk.active_tab).map(|tab| tab.focused) {
                Some(focused) => self.inherited_cwd(focused, live_cwd),
                None => live_cwd,
            };
            let launch = Launch::default();
            let id = self.spawn_info(cwd.clone(), &launch);
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.scratch = Some(Scratch {
                    terminal: id,
                    shown: true,
                });
            }
            vec![
                Effect::SpawnTerminal { id, cwd, launch },
                Effect::WorkspaceChanged(ws),
            ]
        })
    }

    /// Turns the scratch terminal into a new last tab (active, focused) and clears `scratch`; the next toggle starts
    /// a fresh one. No scratch: no effects.
    pub fn promote_scratch(&mut self, ws: WorkspaceId) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get(&ws) else {
                return Vec::new();
            };
            let Some(scratch) = wk.scratch else {
                return Vec::new();
            };
            let tab = Tab {
                id: self.ids.next(),
                layout: Layout::leaf(scratch.terminal),
                focused: scratch.terminal,
                custom_title: None,
            };
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.scratch = None;
                wk.tabs.push(tab);
                wk.active_tab = wk.tabs.len() - 1;
            }
            vec![Effect::WorkspaceChanged(ws)]
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::{TerminalId, WorkspaceId};
    use crate::layout::Layout;
    use crate::lifecycle::test_support::{first_terminal, run_command, spawned, w};
    use crate::lifecycle::{Effect, Model};
    use crate::model::{Launch, Scratch};
    use crate::time::UnixSeconds;

    const NONE: [Effect; 0] = [];

    fn one_window() -> (Model, WorkspaceId, TerminalId) {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        (m, ws, t)
    }

    fn scratch_of(m: &Model, ws: WorkspaceId) -> Option<Scratch> {
        m.workspace(ws).unwrap().scratch
    }

    #[test]
    fn first_toggle_starts_a_shown_scratch_in_the_focused_terminals_folder() {
        let (mut m, ws, t) = one_window();
        m.set_cwd(t, "/w".into());
        let fx = m.toggle_scratch(ws, Some("/fallback".into()));
        let s = scratch_of(&m, ws).unwrap();
        assert!(s.shown);
        assert_eq!(
            fx,
            vec![
                Effect::SpawnTerminal {
                    id: s.terminal,
                    cwd: Some("/w".into()),
                    launch: Launch::default()
                },
                Effect::WorkspaceChanged(ws)
            ]
        );
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 1);
        assert_eq!(m.terminal(s.terminal).unwrap().cwd.path(), Some("/w"));
    }

    #[test]
    fn first_toggle_uses_the_fallback_only_without_a_known_folder() {
        let (mut m, ws, _) = one_window();
        let fx = m.toggle_scratch(ws, Some("/proc-says".into()));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/proc-says"
        ));
        let (mut m, ws, t) = one_window();
        m.set_cwd(t, "/srv".into());
        let fx = m.toggle_scratch(ws, Some("/proc-says".into()));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/srv"
        ));
    }

    #[test]
    fn first_toggle_prefers_reported_then_live_then_observed_folder() {
        let first_cwd = |m: &mut Model, ws, live: Option<&str>| match &m
            .toggle_scratch(ws, live.map(str::to_owned))[0]
        {
            Effect::SpawnTerminal { cwd, .. } => cwd.clone(),
            other => panic!("unexpected {other:?}"),
        };
        let started_in = |cwd: &str| {
            let mut m = Model::new(vec![]);
            let (ws, _) = m.attach_window(w(1)).unwrap();
            let t = spawned(&m.new_tab(ws, Some(cwd.into())))[0];
            (m, ws, t)
        };
        let (mut m, ws, t) = started_in("/spawn");
        m.set_cwd(t, "/reported".into());
        assert_eq!(
            first_cwd(&mut m, ws, Some("/live")).as_deref(),
            Some("/reported")
        );
        let (mut m, ws, _) = started_in("/spawn");
        assert_eq!(
            first_cwd(&mut m, ws, Some("/live")).as_deref(),
            Some("/live")
        );
        let (mut m, ws, _) = started_in("/spawn");
        assert_eq!(first_cwd(&mut m, ws, None).as_deref(), Some("/spawn"));
    }

    #[test]
    fn later_toggles_flip_visibility_without_spawning() {
        let (mut m, ws, _) = one_window();
        m.toggle_scratch(ws, None);
        let fx = m.toggle_scratch(ws, None);
        assert!(!scratch_of(&m, ws).unwrap().shown);
        assert_eq!(spawned(&fx), vec![]);
        assert_eq!(fx, vec![Effect::WorkspaceChanged(ws)]);
        let fx = m.toggle_scratch(ws, None);
        assert!(scratch_of(&m, ws).unwrap().shown);
        assert_eq!(spawned(&fx), vec![]);
    }

    #[test]
    fn the_scratch_keeps_its_own_folder() {
        let (mut m, ws, t) = one_window();
        m.set_cwd(t, "/w".into());
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        m.set_cwd(t, "/other".into());
        m.toggle_scratch(ws, None);
        m.toggle_scratch(ws, None);
        assert_eq!(m.terminal(s).unwrap().cwd.path(), Some("/w"));
    }

    #[test]
    fn detach_hides_the_scratch_and_keeps_it_running() {
        let (mut m, ws, _) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        m.detach_window(w(1), UnixSeconds(5));
        assert!(m.terminal(s).is_some());
        let (got, fx) = m.attach_window(w(2)).unwrap();
        assert_eq!(got, ws);
        assert!(!fx.iter().any(|e| matches!(e, Effect::KillTerminal(_))));
        assert_eq!(
            scratch_of(&m, ws),
            Some(Scratch {
                terminal: s,
                shown: false
            })
        );
    }

    #[test]
    fn promote_scratch_makes_it_the_active_last_tab() {
        let (mut m, ws, _) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        let fx = m.promote_scratch(ws);
        assert_eq!(fx, vec![Effect::WorkspaceChanged(ws)]);
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.scratch, None);
        assert_eq!(wk.tabs.len(), 2);
        assert_eq!(wk.active_tab, 1);
        assert_eq!(wk.tabs[1].layout, Layout::leaf(s));
        assert_eq!(wk.tabs[1].focused, s);
        let fx = m.toggle_scratch(ws, None);
        assert_ne!(spawned(&fx), vec![s]);
        assert_eq!(spawned(&fx).len(), 1);
    }

    #[test]
    fn promote_without_a_scratch_is_a_noop() {
        let (mut m, ws, _) = one_window();
        assert_eq!(m.promote_scratch(ws), NONE);
    }

    #[test]
    fn toggle_unknown_workspace_is_a_noop() {
        let (mut m, ws, _) = one_window();
        m.quit_all(UnixSeconds(1));
        assert_eq!(m.toggle_scratch(ws, None), NONE);
    }

    #[test]
    fn scratch_exit_clears_it_and_next_toggle_starts_fresh() {
        let (mut m, ws, _) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        let fx = m.terminal_exited(s, UnixSeconds(9));
        assert_eq!(scratch_of(&m, ws), None);
        assert_eq!(m.recently_closed().len(), 1);
        assert!(fx.contains(&Effect::WorkspaceChanged(ws)));
        assert!(!fx.iter().any(|e| matches!(e, Effect::CloseWindow(_))));
        let fx = m.toggle_scratch(ws, None);
        assert_eq!(spawned(&fx).len(), 1);
        assert_ne!(spawned(&fx)[0], s);
    }

    #[test]
    fn closing_last_tab_ends_the_scratch_too() {
        let (mut m, ws, t) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        m.toggle_scratch(ws, None);
        let fx = m.close_terminal(t, UnixSeconds(9));
        assert!(fx.contains(&Effect::KillTerminal(s)));
        assert!(fx.contains(&Effect::CloseWindow(w(1))));
        assert_eq!(
            fx.iter()
                .filter(|e| **e == Effect::PersistRecentlyClosed)
                .count(),
            1
        );
        assert_eq!(m.recently_closed().len(), 2);
        assert!(m.workspace(ws).is_none());
        assert!(m.terminal(s).is_none());
        assert!(m.terminal(t).is_none());
        assert!(m.should_exit(0));
    }

    #[test]
    fn workspace_terminals_lists_tabs_then_scratch() {
        let (mut m, ws, t) = one_window();
        m.new_tab(ws, None);
        m.toggle_scratch(ws, None);
        let wk = m.workspace(ws).unwrap();
        let second = wk.tabs[1].layout.terminals()[0];
        let s = wk.scratch.unwrap().terminal;
        assert_eq!(wk.terminals(), vec![t, second, s]);
    }

    #[test]
    fn scratch_records_its_running_command_and_reopens_as_a_tab() {
        let (mut m, ws, _) = one_window();
        let fx = m.toggle_scratch(ws, None);
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { launch, .. } if *launch == Launch::default()
        ));
        let s = scratch_of(&m, ws).unwrap().terminal;
        run_command(&mut m, s, "tail -f log");
        m.close_terminal(s, UnixSeconds(5));
        let rec = &m.recently_closed()[0];
        assert_eq!(rec.last_command.as_deref(), Some("tail -f log"));
        let sid = rec.id;
        let fx = m.reopen_closed(ws, sid, true, None);
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.tabs.len(), 2);
        assert_eq!(wk.scratch, None);
        let new = spawned(&fx)[0];
        assert!(fx.contains(&Effect::TypeAtFirstPrompt {
            id: new,
            text: "tail -f log".into()
        }));
    }

    #[test]
    fn quit_all_ends_and_records_the_scratch_terminal() {
        let (mut m, ws, t) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        run_command(&mut m, s, "tail -f log");
        let fx = m.quit_all(UnixSeconds(9));
        assert!(fx.contains(&Effect::KillTerminal(s)));
        assert!(fx.contains(&Effect::KillTerminal(t)));
        assert_eq!(m.recently_closed().len(), 2);
        assert!(
            m.recently_closed()
                .iter()
                .any(|r| r.last_command.as_deref() == Some("tail -f log"))
        );
        assert!(m.terminal(s).is_none());
    }

    #[test]
    fn retiring_a_workspace_records_its_scratch_command() {
        let (mut m, ws, t) = one_window();
        m.toggle_scratch(ws, None);
        let s = scratch_of(&m, ws).unwrap().terminal;
        run_command(&mut m, s, "npm run dev");
        m.close_terminal(t, UnixSeconds(9));
        assert!(
            m.recently_closed()
                .iter()
                .any(|r| r.last_command.as_deref() == Some("npm run dev"))
        );
    }
}
