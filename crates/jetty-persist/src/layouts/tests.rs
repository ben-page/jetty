use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_json_layout_store_meets_the_store_contract() {
    use jetty_core::conformance::{Retention, layout_store_conformance};
    let mut dirs = Vec::new();
    layout_store_conformance(
        || {
            let dir = tempfile::tempdir().unwrap();
            let store = JsonLayoutStore::new(dir.path());
            dirs.push(dir);
            store
        },
        Retention::Keeps,
    );
}

fn term(cwd: &str) -> SavedTerminal {
    SavedTerminal {
        cwd: Some(cwd.into()),
        title: format!("t {cwd}"),
        ..SavedTerminal::default()
    }
}

fn sample() -> SavedLayout {
    let agent = SavedTerminal {
        profile: Some("Claude Code here".into()),
        command: vec!["claude".into()],
        agent: Some(SavedAgent {
            adapter: AdapterId::new("claude-code").unwrap(),
            session: Some(AgentSessionId::new("s-1").unwrap()),
        }),
        ..term("/w/agent")
    };
    let busy = SavedTerminal {
        running: Some("npm run dev".into()),
        held: Some("make watch".into()),
        ..term("/w/web")
    };
    SavedLayout {
        workspaces: vec![
            SavedWorkspace {
                name: "brave-otter".into(),
                renamed: false,
                repo: None,
                tabs: vec![SavedTab {
                    tree: SavedPane::Leaf(term("/home")),
                    focused: 0,
                    custom_title: None,
                }],
                active_tab: 0,
                scratch: None,
            },
            SavedWorkspace {
                name: "jetty".into(),
                renamed: true,
                repo: Some(RepoId::new("/w/.git".into())),
                tabs: vec![
                    SavedTab {
                        tree: SavedPane::Split {
                            dir: SplitDir::Right,
                            ratio: 0.3,
                            a: Box::new(SavedPane::Leaf(agent)),
                            b: Box::new(SavedPane::Split {
                                dir: SplitDir::Down,
                                ratio: 0.6,
                                a: Box::new(SavedPane::Leaf(busy)),
                                b: Box::new(SavedPane::Leaf(term("/w"))),
                            }),
                        },
                        focused: 2,
                        custom_title: Some("servers".into()),
                    },
                    SavedTab {
                        tree: SavedPane::Leaf(term("/w/docs")),
                        focused: 0,
                        custom_title: None,
                    },
                ],
                active_tab: 1,
                scratch: Some(term("/tmp")),
            },
        ],
    }
}

#[test]
fn layouts_round_trip_privately() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonLayoutStore::new(dir.path());
    store.save(&sample()).unwrap();
    assert_eq!(store.load().unwrap(), sample());
    let mode = fs::metadata(dir.path().join("layouts.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn an_empty_layout_round_trips_and_a_missing_file_loads_empty() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonLayoutStore::new(dir.path());
    assert_eq!(store.load().unwrap(), SavedLayout::default());
    store.save(&sample()).unwrap();
    store.save(&SavedLayout::default()).unwrap();
    assert_eq!(store.load().unwrap(), SavedLayout::default());
}

#[test]
fn the_file_is_versioned_and_holds_no_screen_contents() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonLayoutStore::new(dir.path());
    store.save(&sample()).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("layouts.json")).unwrap())
            .unwrap();
    assert_eq!(v["version"], 1);
    let tab = &v["workspaces"][1]["tabs"][0];
    assert_eq!(tab["tree"]["split"]["dir"], "right");
    let leaf = &tab["tree"]["split"]["a"]["leaf"];
    let mut keys: Vec<&str> = leaf
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["agent", "command", "cwd", "profile", "title"]);
}

#[test]
fn a_failed_save_leaves_the_previous_layouts_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonLayoutStore::new(dir.path());
    store.save(&sample()).unwrap();
    // The save cannot read the file it replaces (it checks the version on disk first), so it fails: the previous
    // layouts stay, and no temp file is left. (A save failing while it writes leaves its temp file behind it, never
    // a torn `layouts.json`: `atomic` writes beside the file and renames.)
    let file = dir.path().join("layouts.json");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let failed = store.save(&SavedLayout::default());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(failed, Err(StoreError::Io { .. })), "{failed:?}");
    assert_eq!(store.load().unwrap(), sample());
    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["layouts.json"]);
}

#[test]
fn a_corrupt_file_is_moved_aside() {
    for content in [
        "{ not json",
        r#"{"workspaces": []}"#,
        r#"{"version": 1, "workspaces": 3}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("layouts.json");
        fs::write(&file, content).unwrap();
        let store = JsonLayoutStore::new(dir.path());
        assert!(
            matches!(store.load(), Err(StoreError::Corrupt(_))),
            "{content}"
        );
        assert!(!file.exists());
        let kept = fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("layouts.json.corrupt-")
            })
            .count();
        assert_eq!(kept, 1);
        assert_eq!(store.load().unwrap(), SavedLayout::default());
    }
}

#[test]
fn a_newer_file_restores_nothing_and_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("layouts.json");
    let newer = r#"{"version": 2, "workspaces": [], "windows": []}"#;
    fs::write(&file, newer).unwrap();
    let store = JsonLayoutStore::new(dir.path());
    assert!(matches!(
        store.load(),
        Err(StoreError::Newer { found: 2, .. })
    ));
    assert!(matches!(
        store.save(&sample()),
        Err(StoreError::Newer { found: 2, .. })
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), newer);
}

#[test]
fn what_core_or_the_wire_would_refuse_is_dropped_on_load_keeping_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("layouts.json"),
        format!(
            r#"{{"version":1,"workspaces":[{{"name":"w","tabs":[{{"tree":{{"leaf":{{
                "cwd":"/ok","title":"{long}","profile":"a\u0000b","running":"rm\u001b[2J",
                "held":"{toolong}","agent":{{"adapter":"Not Valid","session":"s"}}
            }}}}}}]}}]}}"#,
            long = "t".repeat(300),
            toolong = "a".repeat(jetty_core::MAX_COMMAND_LEN + 1),
        ),
    )
    .unwrap();
    let loaded = JsonLayoutStore::new(dir.path()).load().unwrap();
    let SavedPane::Leaf(t) = &loaded.workspaces[0].tabs[0].tree else {
        panic!("a leaf");
    };
    assert_eq!(t.cwd.as_deref(), Some("/ok"));
    assert_eq!(t.title.chars().count(), MAX_PROFILE_NAME);
    assert_eq!(t.profile, None);
    assert_eq!(t.running, None);
    assert_eq!(t.held, None);
    assert_eq!(t.agent, None);
}

#[test]
fn a_ratio_json_cannot_hold_is_saved_as_an_even_split() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonLayoutStore::new(dir.path());
    let mut layout = sample();
    if let SavedPane::Split { ratio, .. } = &mut layout.workspaces[1].tabs[0].tree {
        *ratio = f32::NAN;
    }
    store.save(&layout).unwrap();
    let SavedPane::Split { ratio, .. } = store.load().unwrap().workspaces[1].tabs[0].tree else {
        panic!("a split");
    };
    assert!((ratio - 0.5).abs() < f32::EPSILON);
}
