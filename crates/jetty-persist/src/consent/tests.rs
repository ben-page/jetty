use super::*;
use jetty_core::agent::AdapterId;
use jetty_core::{ConsentState, ConsentStore, StoreError};
use std::fs;

#[test]
fn the_json_consent_store_meets_the_store_contract() {
    use jetty_core::ports::store_conformance::{Retention, consent_store_conformance};
    let mut dirs = Vec::new();
    consent_store_conformance(
        || {
            let dir = tempfile::tempdir().unwrap();
            let store = JsonConsentStore::new(dir.path());
            dirs.push(dir);
            store
        },
        Retention::Keeps,
    );
}

#[test]
fn consent_store_round_trips_and_quarantines_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonConsentStore::new(dir.path());
    assert_eq!(store.load().unwrap(), Vec::new(), "missing loads empty");

    let items = vec![
        (
            AdapterId::new("claude-code").expect("adapter id"),
            ConsentState::Never,
        ),
        (AdapterId::new("codex").unwrap(), ConsentState::Added),
    ];
    store.save(&items).unwrap();
    assert_eq!(store.load().unwrap(), items);
    let file = dir.path().join("agent-consent.json");
    let v: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"version": 1, "items": [
            {"adapter": "claude-code", "state": "never"},
            {"adapter": "codex", "state": "added"},
        ]})
    );

    // A newer file is not corrupt: reported, and neither moved nor rewritten.
    let newer = r#"{"version": 2, "items": []}"#;
    fs::write(&file, newer).unwrap();
    let loaded = store.load();
    assert!(
        matches!(
            loaded,
            Err(StoreError::Newer {
                found: 2,
                supported: 1,
                ..
            })
        ),
        "load reports it: {loaded:?}"
    );
    assert!(
        matches!(store.save(&items), Err(StoreError::Newer { .. })),
        "save refuses it"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), newer);
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no .corrupt- file"
    );

    // An adapter id core rejects drops that answer; the file is kept.
    let bad_id = r#"{"version": 1, "items": [{"adapter": "Bad Id", "state": "never"}]}"#;
    fs::write(&file, bad_id).unwrap();
    assert_eq!(store.load().unwrap(), Vec::new(), "Bad Id");
    assert_eq!(fs::read_to_string(&file).unwrap(), bad_id, "Bad Id");
    fs::remove_file(&file).unwrap();

    for content in [
        "{ not json",
        r#"{"version": 0, "items": []}"#,
        r#"{"version": 1, "items": [{"adapter": "claude-code", "state": "maybe"}]}"#,
    ] {
        fs::write(&file, content).unwrap();
        assert!(
            matches!(store.load(), Err(StoreError::Corrupt(_))),
            "{content}"
        );
        assert!(!file.exists(), "{content}");
        let kept: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("agent-consent.json.corrupt-")
            })
            .collect();
        assert_eq!(kept.len(), 1, "{content}");
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), content);
        fs::remove_file(&kept[0]).unwrap();
        assert_eq!(store.load().unwrap(), Vec::new());
    }
}

#[test]
fn one_bad_adapter_id_drops_that_answer_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agent-consent.json");
    let content = r#"{"version": 1, "items": [
        {"adapter": "claude-code", "state": "never"},
        {"adapter": "Bad Id", "state": "added"},
        {"adapter": "codex", "state": "added"}
    ]}"#;
    fs::write(&file, content).unwrap();
    let store = JsonConsentStore::new(dir.path());
    assert_eq!(
        store.load().unwrap(),
        vec![
            (
                AdapterId::new("claude-code").expect("adapter id"),
                ConsentState::Never
            ),
            (AdapterId::new("codex").unwrap(), ConsentState::Added),
        ]
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        content,
        "load changes nothing"
    );
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no .corrupt- file"
    );
}

#[test]
fn consent_load_removes_stale_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonConsentStore::new(dir.path());
    let stale = dir.path().join("agent-consent.json.1.0.tmp");
    let file = fs::File::create(&stale).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    drop(file);
    store.load().unwrap();
    assert!(!stale.exists());
}
