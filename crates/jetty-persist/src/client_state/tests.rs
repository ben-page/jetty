use super::*;
use jetty_core::{ClientState, ClientStateStore, StoreError};
use std::fs;

#[test]
fn the_json_client_state_store_meets_the_store_contract() {
    use jetty_core::conformance::{Retention, client_state_store_conformance};
    let mut dirs = Vec::new();
    client_state_store_conformance(
        || {
            let dir = tempfile::tempdir().unwrap();
            let store = JsonClientStateStore::new(dir.path());
            dirs.push(dir);
            store
        },
        Retention::Keeps,
    );
}

#[test]
fn client_state_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonClientStateStore::new(dir.path());
    let state = ClientState::default().with_scratch_height(0.55);
    store.save(&state).unwrap();
    assert_eq!(store.load().unwrap(), state);
}

#[test]
fn missing_client_state_loads_default() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonClientStateStore::new(dir.path());
    assert_eq!(store.load().unwrap(), ClientState::default());
}

#[test]
fn corrupt_client_state_is_moved_aside() {
    for content in ["{ not json", r#"{"version": 0, "scratch_height": 0.5}"#] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("client-state.json");
        fs::write(&file, content).unwrap();
        let store = JsonClientStateStore::new(dir.path());
        assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));
        assert!(!file.exists());
        let kept: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("client-state.json.corrupt-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            fs::read_to_string(dir.path().join(&kept[0])).unwrap(),
            content
        );
        assert_eq!(store.load().unwrap(), ClientState::default());
    }

    // A newer file is not corrupt: reported, and neither moved nor rewritten.
    let dir = tempfile::tempdir().unwrap();
    let store = JsonClientStateStore::new(dir.path());
    crate::versioned::assert_newer_file_is_left_alone(
        dir.path(),
        "client-state.json",
        r#"{"version": 2, "scratch_height": 0.5}"#,
        || store.load(),
        || store.save(&ClientState::default()),
    );
}

#[test]
fn loaded_height_is_clamped() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("client-state.json"),
        r#"{"version": 1, "scratch_height": 7.0}"#,
    )
    .unwrap();
    let store = JsonClientStateStore::new(dir.path());
    assert!((store.load().unwrap().scratch_height - 0.90).abs() < f32::EPSILON);
}

#[test]
fn load_removes_stale_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonClientStateStore::new(dir.path());
    let stale = dir.path().join("client-state.json.1.0.tmp");
    let file = fs::File::create(&stale).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    drop(file);
    store.load().unwrap();
    assert!(!stale.exists());
}

#[test]
fn the_overview_layout_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonClientStateStore::new(dir.path());
    let state = ClientState {
        overview: jetty_core::OverviewLayout {
            group: jetty_core::OverviewGrouping::Workspace,
            quiet_folded: false,
            closed_folded: true,
        },
        ..ClientState::default()
    };
    store.save(&state).unwrap();
    assert_eq!(store.load().unwrap(), state);
}

#[test]
fn a_file_from_before_the_overview_layout_loads_its_default() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("client-state.json"),
        r#"{"version": 1, "scratch_height": 0.5}"#,
    )
    .unwrap();
    let store = JsonClientStateStore::new(dir.path());
    let loaded = store.load().unwrap();
    assert!((loaded.scratch_height - 0.5).abs() < f32::EPSILON);
    assert_eq!(loaded.overview, jetty_core::OverviewLayout::default());
}
