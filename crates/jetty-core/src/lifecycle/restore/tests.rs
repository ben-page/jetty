use super::*;
use crate::layout::SplitDir;
use crate::lifecycle::test_support::{first_terminal, run_command, spawned, w};
use crate::saved::shell_line;

fn no_resume(_: &AdapterId, _: &AgentSessionId) -> Option<Vec<String>> {
    None
}

/// Workspace `a` (shown in window 1): a tab split right at 0.3 with the right pane split down and focused, a
/// renamed tab, a scratch terminal and the name `api`. Workspace `b`: detached, one tab.
fn sample() -> (Model, WorkspaceId, WorkspaceId) {
    let mut m = Model::new(vec![]);
    let (b, _) = m.attach_window(w(2)).unwrap();
    m.detach_window(w(2), UnixSeconds(2));
    let (a, _) = m
        .attach_window_to_new(w(1), Some("/a".into()), Launch::default())
        .unwrap();
    let t0 = first_terminal(&m, a);
    let fx = m.split(a, t0, SplitDir::Right, None);
    let t1 = spawned(&fx)[0];
    let fx = m.split_with(a, t1, SplitDir::Down, Some("/c".into()), Launch::default());
    let t2 = spawned(&fx)[0];
    let tab = m.workspace(a).unwrap().tabs[0].id;
    m.set_ratio(a, tab, t0, t1, 0.3);
    m.rename_tab(a, tab, Some("servers".into()));
    m.rename_workspace(a, "api".into());
    m.toggle_scratch(a, Some("/s".into()));
    m.focus(a, t2);
    (m, a, b)
}

#[test]
fn saved_layout_lists_detached_workspaces_first_and_keeps_the_tree() {
    let (m, a, b) = sample();
    let saved = m.saved_layout();
    let names: Vec<&str> = saved.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, [m.workspace(b).unwrap().name.as_str(), "api"]);
    let api = &saved.workspaces[1];
    assert!(api.renamed);
    assert_eq!(api.tabs.len(), 1);
    let tab = &api.tabs[0];
    assert_eq!(tab.custom_title.as_deref(), Some("servers"));
    assert_eq!(tab.focused, 2);
    let SavedPane::Split { dir, ratio, .. } = &tab.tree else {
        panic!("a split");
    };
    assert_eq!((*dir, *ratio), (SplitDir::Right, 0.3));
    let cwds: Vec<Option<&str>> = tab
        .tree
        .terminals()
        .iter()
        .map(|t| t.cwd.as_deref())
        .collect();
    assert_eq!(cwds, [Some("/a"), Some("/a"), Some("/c")]);
    assert_eq!(
        api.scratch.as_ref().and_then(|s| s.cwd.as_deref()),
        Some("/s")
    );
    assert!(m.workspace(a).unwrap().shown_in.is_some());
}

#[test]
fn restore_brings_the_workspaces_back_detached_with_fresh_shells() {
    let (m, _, _) = sample();
    let saved = m.saved_layout();
    let mut r = Model::new(vec![]);
    let fx = r.restore(saved.clone(), &no_resume, UnixSeconds(50));

    assert_eq!(r.detached().len(), 2);
    let ids: Vec<WorkspaceId> = r.detached().to_vec();
    for id in &ids {
        let wk = r.workspace(*id).unwrap();
        assert_eq!(wk.shown_in, None);
        assert_eq!(wk.detached_at, Some(UnixSeconds(50)));
    }
    // Every terminal (three panes, the scratch, the other workspace's tab) starts as the shell; nothing is typed.
    let spawns: Vec<&Effect> = fx
        .iter()
        .filter(|e| matches!(e, Effect::SpawnTerminal { .. }))
        .collect();
    assert_eq!(spawns.len(), 5);
    for e in &spawns {
        let Effect::SpawnTerminal { launch, .. } = e else {
            unreachable!()
        };
        assert!(launch.command.is_empty(), "{launch:?}");
    }
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
    );
    // The restored model saves the same layout again (ids aside).
    let again = r.saved_layout();
    assert_eq!(again, saved);
    let api = r.workspace(ids[1]).unwrap();
    assert_eq!(api.name, "api");
    assert!(api.scratch.is_some_and(|s| !s.shown));
    let tab = &api.tabs[0];
    assert_eq!(tab.focused, tab.layout.terminals()[2]);
    assert_eq!(
        r.terminal(tab.focused).unwrap().cwd.path(),
        Some("/c"),
        "the shell starts in its saved folder"
    );
}

#[test]
fn a_plain_launch_reattaches_the_most_recently_used_restored_workspace() {
    let (m, _, _) = sample();
    let mut r = Model::new(vec![]);
    r.restore(m.saved_layout(), &no_resume, UnixSeconds(50));
    let (ws, fx) = r.attach_window(w(9)).unwrap();
    assert_eq!(r.workspace(ws).unwrap().name, "api");
    assert!(spawned(&fx).is_empty(), "no new terminal: it reattached");
}

#[test]
fn commands_and_agents_are_held_not_run() {
    let mut m = Model::new(vec![]);
    let (ws, _) = m.attach_window(w(1)).unwrap();
    let shell = first_terminal(&m, ws);
    run_command(&mut m, shell, "npm run dev");
    let launch = Launch {
        command: vec!["sh".into(), "-c".into(), "top; exec sh".into()],
        profile: Some("Top".into()),
        ..Launch::default()
    };
    m.new_tab_with(ws, Some("/p".into()), launch);
    let mut r = Model::new(vec![]);
    let fx = r.restore(m.saved_layout(), &no_resume, UnixSeconds(5));
    let held: Vec<(Option<String>, Option<String>)> = spawned(&fx)
        .iter()
        .map(|t| {
            let info = r.terminal(*t).unwrap();
            (info.held.clone(), info.profile.clone())
        })
        .collect();
    assert_eq!(
        held,
        [
            (Some("npm run dev".to_owned()), None),
            (
                Some(shell_line(&[
                    "sh".into(),
                    "-c".into(),
                    "top; exec sh".into()
                ])),
                Some("Top".to_owned())
            ),
        ]
    );
    // Taken once.
    let t = spawned(&fx)[0];
    assert_eq!(r.take_held(t).as_deref(), Some("npm run dev"));
    assert_eq!(r.take_held(t), None);
    // A held command survives another save and restore until it is taken.
    let t1 = spawned(&fx)[1];
    let mut again = Model::new(vec![]);
    let fx = again.restore(r.saved_layout(), &no_resume, UnixSeconds(6));
    let infos: Vec<Option<String>> = spawned(&fx)
        .iter()
        .map(|t| again.terminal(*t).unwrap().held.clone())
        .collect();
    assert_eq!(infos[0], None);
    assert_eq!(infos[1], r.terminal(t1).unwrap().held.clone());
}

#[test]
fn an_agent_with_a_session_holds_its_resume_command() {
    use crate::model::AgentInfo;
    let mut m = Model::new(vec![]);
    let (ws, _) = m.attach_window(w(1)).unwrap();
    let t = first_terminal(&m, ws);
    m.set_detected_agent(
        t,
        Some(AgentInfo {
            adapter: AdapterId::new("claude-code").unwrap(),
            name: "Claude Code".into(),
            title: None,
            session: Some(AgentSessionId::new("s-9").unwrap()),
        }),
    );
    let resume = |a: &AdapterId, s: &AgentSessionId| {
        (*a == AdapterId::new("claude-code").unwrap())
            .then(|| vec!["claude".into(), format!("--resume={s}")])
    };
    let mut r = Model::new(vec![]);
    let fx = r.restore(m.saved_layout(), &resume, UnixSeconds(5));
    let info = r.terminal(spawned(&fx)[0]).unwrap();
    assert_eq!(info.held.as_deref(), Some("claude --resume=s-9"));
    assert_eq!(info.detected, None, "a fresh shell, no agent in it yet");
}

fn leaf(cwd: &str) -> SavedPane {
    SavedPane::Leaf(SavedTerminal {
        cwd: Some(cwd.into()),
        ..SavedTerminal::default()
    })
}

fn workspace(name: &str, tabs: Vec<SavedTab>) -> SavedWorkspace {
    SavedWorkspace {
        name: name.into(),
        renamed: false,
        repo: None,
        tabs,
        active_tab: 99,
        scratch: None,
    }
}

fn tab(tree: SavedPane) -> SavedTab {
    SavedTab {
        tree,
        focused: 99,
        custom_title: None,
    }
}

#[test]
fn restore_skips_what_it_cannot_use_and_clamps_the_rest() {
    let mut deep = leaf("/d");
    for _ in 0..=MAX_SPLIT_DEPTH {
        deep = SavedPane::Split {
            dir: SplitDir::Down,
            ratio: 0.5,
            a: Box::new(deep),
            b: Box::new(leaf("/e")),
        };
    }
    let odd = SavedPane::Split {
        dir: SplitDir::Right,
        ratio: f32::NAN,
        a: Box::new(leaf("/x")),
        b: Box::new(SavedPane::Split {
            dir: SplitDir::Down,
            ratio: 7.0,
            a: Box::new(leaf("/y")),
            b: Box::new(leaf("/z")),
        }),
    };
    let saved = SavedLayout {
        workspaces: vec![
            workspace("empty", vec![]),
            workspace("deep", vec![tab(deep)]),
            workspace("same", vec![tab(leaf("/1"))]),
            workspace("same", vec![tab(odd), tab(leaf("/2"))]),
        ],
    };
    let mut r = Model::new(vec![]);
    r.restore(saved, &no_resume, UnixSeconds(5));
    let names: Vec<String> = r
        .detached()
        .iter()
        .map(|id| r.workspace(*id).unwrap().name.clone())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0], "same");
    assert_ne!(names[1], "same", "a taken name gets a generated one");
    let wk = r.workspace(r.detached()[1]).unwrap();
    assert_eq!(wk.active_tab, 1);
    let t = &wk.tabs[0];
    assert_eq!(t.focused, t.layout.terminals()[2]);
    let Layout::Split { ratio, b, .. } = &t.layout else {
        panic!("a split")
    };
    assert!((ratio - 0.5).abs() < f32::EPSILON);
    let Layout::Split { ratio, .. } = b.as_ref() else {
        panic!("a split")
    };
    assert!((ratio - 0.95).abs() < f32::EPSILON);
}

#[test]
fn end_for_restart_records_nothing_and_ends_everything() {
    let (mut m, a, _) = sample();
    let ts = m.workspace(a).unwrap().terminals();
    let fx = m.end_for_restart();
    for t in ts {
        assert!(fx.contains(&Effect::KillTerminal(t)));
    }
    assert!(fx.contains(&Effect::CloseWindow(w(1))));
    assert!(fx.contains(&Effect::ServerMayExit));
    assert!(!fx.contains(&Effect::PersistRecentlyClosed));
    assert_eq!(m.recently_closed(), []);
    assert_eq!(m.saved_layout(), SavedLayout::default());
    assert!(m.should_exit(0));
}
