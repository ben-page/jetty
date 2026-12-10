use super::*;
use serde_json::json;

/// A test-only format with two versions: version 1 kept bare names, version 2 keeps items.
struct Names;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Body {
    items: Vec<Item>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Item {
    name: String,
}

#[derive(Deserialize)]
struct BodyV1 {
    names: Vec<String>,
}

impl JsonFormat for Names {
    const VERSION: u32 = 2;
    type Body = Body;

    fn migrate(from: u32, body: Value) -> Result<Value, serde_json::Error> {
        assert_eq!(from, 1, "the only step below version 2");
        let v1 = BodyV1::deserialize(body)?;
        serde_json::to_value(Body {
            items: v1.names.into_iter().map(|name| Item { name }).collect(),
        })
    }
}

fn file_in(dir: &Path) -> VersionedJsonFile<Names> {
    VersionedJsonFile::new(dir.join("names.json"))
}

fn body(names: &[&str]) -> Body {
    Body {
        items: names
            .iter()
            .map(|n| Item {
                name: (*n).to_owned(),
            })
            .collect(),
    }
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn an_older_version_is_migrated_and_saved_as_current() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(dir.path());
    let v1 = r#"{"version": 1, "names": ["a", "b"]}"#;
    fs::write(file.path(), v1).unwrap();

    assert_eq!(file.load().unwrap(), Some(body(&["a", "b"])));
    assert_eq!(
        fs::read_to_string(file.path()).unwrap(),
        v1,
        "load rewrites nothing"
    );

    file.save(&body(&["a", "b"])).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({"version": 2, "items": [{"name": "a"}, {"name": "b"}]})
    );
    assert_eq!(file.load().unwrap(), Some(body(&["a", "b"])));
}

#[test]
fn a_newer_file_is_reported_and_left_untouched() {
    for (content, found) in [
        (r#"{"version": 3, "items": []}"#, 3),
        (r#"{"version": 3, "items": "not a list"}"#, 3),
        (r#"{"version": 3}"#, 3),
        (r#"{"version": 4294967296, "items": []}"#, 4_294_967_296),
        (
            r#"{"version": 99999999999999999999999, "items": []}"#,
            u64::MAX,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        fs::write(file.path(), content).unwrap();
        let shown = file.path().display().to_string();

        let err = file.load().unwrap_err();
        let StoreError::Newer {
            path,
            found: f,
            supported,
        } = &err
        else {
            panic!("{content}: not newer: {err:?}");
        };
        assert_eq!((*f, *supported), (found, 2), "{content}");
        assert_eq!(path, &shown, "{content}");
        assert_eq!(
            err.to_string(),
            format!("{shown} is store version {found}; this build supports up to version 2"),
            "{content}"
        );

        let refused = file.save(&body(&["x"]));
        assert!(
            matches!(refused, Err(StoreError::Newer { .. })),
            "{content}: {refused:?}"
        );
        assert_eq!(fs::read_to_string(file.path()).unwrap(), content);
        assert_eq!(listing(dir.path()), ["names.json"], "{content}");
    }
}

#[test]
fn save_refuses_a_file_that_became_newer_after_load() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(dir.path());
    file.save(&body(&["a"])).unwrap();
    assert_eq!(file.load().unwrap(), Some(body(&["a"])));

    // A later build, sharing the file, writes its own version.
    let newer = r#"{"version": 3, "items": [{"name": "a", "colour": "red"}]}"#;
    fs::write(file.path(), newer).unwrap();

    let refused = file.save(&body(&["a", "b"]));
    assert!(
        matches!(refused, Err(StoreError::Newer { found: 3, .. })),
        "{refused:?}"
    );
    assert_eq!(fs::read_to_string(file.path()).unwrap(), newer);
    assert_eq!(listing(dir.path()), ["names.json"]);
}

#[test]
fn a_file_without_a_usable_version_is_moved_aside() {
    for content in [
        "{ not json",
        "[]",
        "[3]",
        "[1]",
        r#"{"version": 3, "version": 3}"#,
        r#"{"items": []}"#,
        r#"{"version": 0, "items": []}"#,
        r#"{"version": -1, "items": []}"#,
        r#"{"version": "1", "items": []}"#,
        r#"{"version": 1.5, "items": []}"#,
        r#"{"version": null, "items": []}"#,
        // A usable version whose body does not parse as that version.
        r#"{"version": 2, "items": "not a list"}"#,
        r#"{"version": 1, "names": "not a list"}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        fs::write(file.path(), content).unwrap();

        let loaded = file.load();
        assert!(
            matches!(loaded, Err(StoreError::Corrupt(_))),
            "{content}: {loaded:?}"
        );
        let left = listing(dir.path());
        assert_eq!(left.len(), 1, "{content}: {left:?}");
        assert!(left[0].starts_with("names.json.corrupt-"), "{left:?}");
        assert_eq!(
            fs::read_to_string(dir.path().join(&left[0])).unwrap(),
            content
        );
        assert_eq!(
            file.load().unwrap(),
            None,
            "{content}: the next load is empty"
        );
    }
}

#[test]
fn save_writes_over_a_missing_older_equal_or_unreadable_file() {
    for content in [
        None,
        Some(r#"{"version": 1, "names": ["old"]}"#),
        Some(r#"{"version": 2, "items": [{"name": "old"}]}"#),
        Some("{ not json"),
        Some(r#"{"version": 0, "items": []}"#),
        Some(r#"{"version": 2, "items": "not a list"}"#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        if let Some(c) = content {
            fs::write(file.path(), c).unwrap();
        }
        file.save(&body(&["new"])).unwrap();
        assert_eq!(file.load().unwrap(), Some(body(&["new"])), "{content:?}");
        assert_eq!(listing(dir.path()), ["names.json"], "{content:?}");
    }
}

#[test]
fn a_read_error_before_save_is_returned_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(dir.path());
    fs::create_dir(file.path()).unwrap();

    let err = file.save(&body(&["a"])).unwrap_err();
    assert!(
        matches!(err, StoreError::Io { action: "read", .. }),
        "{err:?}"
    );
    assert!(file.path().is_dir());
    assert_eq!(listing(dir.path()), ["names.json"]);
    assert_eq!(listing(file.path()), Vec::<String>::new());
}

#[test]
fn a_missing_file_loads_as_none() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(file_in(dir.path()).load().unwrap(), None);
}
