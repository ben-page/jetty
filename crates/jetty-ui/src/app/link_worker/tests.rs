//! The link worker's jobs, through `WorkerCore` and `LinkWorker`.

use super::super::test_support::{DesktopCall, FakeDesktop, FakeFiles};
use super::*;

fn text() -> FileFacts {
    FileFacts {
        kind: FileKind::Text,
        mime: Some("text/plain".into()),
    }
}

fn png() -> FileFacts {
    FileFacts {
        kind: FileKind::Image,
        mime: Some("image/png".into()),
    }
}

fn facts_job(path: &str) -> Job {
    Job::Facts {
        term: TerminalId::from(1),
        request: 7,
        path: path.into(),
    }
}

fn app(id: &str, name: &str) -> DesktopApp {
    DesktopApp {
        id: id.into(),
        name: name.into(),
    }
}

#[test]
fn facts_are_cached_for_two_seconds() {
    let files = FakeFiles::with(&[("/a.txt", Some(text()))]);
    let mut core = WorkerCore::new(files.clone(), Arc::new(FakeDesktop::default()));
    let t0 = Instant::now();
    for t in [t0, t0 + Duration::from_millis(1999)] {
        let Reply::Facts { facts, .. } = core.run(facts_job("/a.txt"), t) else {
            panic!("a facts reply");
        };
        assert_eq!(facts, Some(text()));
    }
    assert_eq!(files.calls(), 1, "read once within the 2 s");
    core.run(facts_job("/a.txt"), t0 + FACTS_TTL);
    assert_eq!(files.calls(), 2, "read again once expired");
}

#[test]
fn the_facts_cache_is_capped() {
    let paths: Vec<String> = (0..=FACTS_CAP).map(|n| format!("/f{n}")).collect();
    let entries: Vec<(&str, Option<FileFacts>)> =
        paths.iter().map(|p| (p.as_str(), Some(text()))).collect();
    let files = FakeFiles::with(&entries);
    let mut core = WorkerCore::new(files.clone(), Arc::new(FakeDesktop::default()));
    let t0 = Instant::now();
    // Every entry is fresh (well inside the 2 s), each a little newer than the last.
    for (n, path) in paths.iter().enumerate() {
        let at = t0 + Duration::from_micros(u64::try_from(n).expect("small"));
        core.run(facts_job(path), at);
    }
    assert_eq!(core.facts.len(), FACTS_CAP, "held to the cap");
    assert_eq!(files.calls(), FACTS_CAP + 1);
    let later = t0 + Duration::from_millis(10);
    core.run(facts_job(&paths[FACTS_CAP]), later);
    assert_eq!(files.calls(), FACTS_CAP + 1, "the newest is still cached");
    core.run(facts_job(&paths[0]), later);
    assert_eq!(files.calls(), FACTS_CAP + 2, "the oldest made room");
}

#[test]
fn an_unreadable_file_has_no_facts() {
    let files = FakeFiles::with(&[]);
    let mut core = WorkerCore::new(files, Arc::new(FakeDesktop::default()));
    let reply = core.run(facts_job("/nope"), Instant::now());
    assert_eq!(
        reply,
        Reply::Facts {
            term: TerminalId::from(1),
            request: 7,
            facts: None,
            app: None
        }
    );
}

#[test]
fn the_text_app_is_asked_once_and_media_apps_once_per_type() {
    let files = FakeFiles::with(&[
        ("/a.txt", Some(text())),
        ("/b.txt", Some(text())),
        ("/c.png", Some(png())),
    ]);
    let desktop = FakeDesktop::default();
    desktop.apps.lock().expect("apps lock").extend([
        ("text/plain".to_owned(), app("org.kde.kate.desktop", "Kate")),
        (
            "image/png".to_owned(),
            app("org.kde.gwenview.desktop", "Gwenview"),
        ),
    ]);
    let mut core = WorkerCore::new(files, Arc::new(desktop.clone()));
    let now = Instant::now();
    let app_of = |r: Reply| match r {
        Reply::Facts { app, .. } => app.map(|a| a.name),
        Reply::Opened { .. } => panic!("a facts reply"),
    };
    for path in ["/a.txt", "/b.txt", "/a.txt"] {
        assert_eq!(app_of(core.run(facts_job(path), now)), Some("Kate".into()));
    }
    for _ in 0..2 {
        assert_eq!(
            app_of(core.run(facts_job("/c.png"), now)),
            Some("Gwenview".into())
        );
    }
    let asked: Vec<_> = desktop
        .calls()
        .into_iter()
        .map(|c| format!("{c:?}"))
        .collect();
    assert_eq!(
        asked,
        [r#"DefaultApp("text/plain")"#, r#"DefaultApp("image/png")"#]
    );
}

#[test]
fn only_the_newest_file_check_runs() {
    let mut jobs = vec![facts_job("/a"), facts_job("/b"), facts_job("/c")];
    prune_superseded(&mut jobs);
    assert_eq!(jobs, [facts_job("/c")]);
}

/// The outcome of opening `open` from a link.
fn open_with(core: &mut WorkerCore, open: Open) -> Result<(), OpenFailure> {
    let job = Job::Open {
        open,
        origin: Origin::Link,
    };
    match core.run(job, Instant::now()) {
        Reply::Opened { result, .. } => result,
        Reply::Facts { .. } => panic!("an open reply"),
    }
}

#[test]
fn only_web_addresses_reach_the_desktop() {
    let desktop = FakeDesktop::default();
    let mut core = WorkerCore::new(FakeFiles::with(&[]), Arc::new(desktop.clone()));
    for url in ["https://a.example/", "HTTP://a.example/"] {
        assert_eq!(open_with(&mut core, Open::Url(url.into())), Ok(()));
    }
    for url in [
        "ssh://box",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://",
    ] {
        assert!(
            open_with(&mut core, Open::Url(url.into())).is_err(),
            "{url}"
        );
    }
    assert_eq!(
        desktop.calls(),
        [
            DesktopCall::Url("https://a.example/".into()),
            DesktopCall::Url("HTTP://a.example/".into())
        ]
    );
}

#[test]
fn a_file_is_checked_again_before_it_opens() {
    let other = FileFacts {
        kind: FileKind::Other,
        mime: None,
    };
    let files = FakeFiles::with(&[("/a.png", Some(png())), ("/x", Some(other))]);
    let desktop = FakeDesktop::default();
    desktop
        .file_types
        .lock()
        .expect("file types lock")
        .push(("/a.png".into(), "image/png".into()));
    let mut core = WorkerCore::new(files.clone(), Arc::new(desktop.clone()));
    let now = Instant::now();
    // Cached by a hover's check: the open reads it again all the same.
    core.run(facts_job("/a.png"), now);
    let png_at = |path: &str| Open::Path {
        path: path.into(),
        kind: FileKind::Image,
    };
    assert_eq!(open_with(&mut core, png_at("/a.png")), Ok(()));
    assert_eq!(files.calls(), 2, "read again at the click");
    // Never an `Other` file, whatever the caller says; nor one whose kind changed.
    let as_other = Open::Path {
        path: "/x".into(),
        kind: FileKind::Other,
    };
    assert!(open_with(&mut core, as_other).is_err());
    assert!(open_with(&mut core, png_at("/x")).is_err());
    let editor = Open::Editor {
        argv: vec!["gedit".into(), "/a.png".into()],
        file: "/a.png".into(),
    };
    assert!(open_with(&mut core, editor).is_err(), "not a text file");
    assert_eq!(
        desktop.calls(),
        [
            DesktopCall::DefaultApp("image/png".into()),
            DesktopCall::FileType("/a.png".into()),
            DesktopCall::Path("/a.png".into())
        ]
    );
}

#[test]
fn an_open_with_no_worker_fails_at_once() {
    let (not_run, replies) = unbounded();
    let mut worker = LinkWorker {
        mode: Mode::Off,
        replies,
        not_run,
    };
    worker.send(facts_job("/a.txt"));
    let open = Open::Url("https://a.example/".into());
    worker.send(Job::Open {
        open: open.clone(),
        origin: Origin::UserGuides,
    });
    assert_eq!(
        worker.try_recv(),
        Some(Reply::Opened {
            open,
            origin: Origin::UserGuides,
            result: Err(OpenFailure::Failed(
                "Jetty's link worker is not running".into()
            ))
        })
    );
    assert_eq!(worker.try_recv(), None, "a file check needs no answer");
}

#[test]
fn the_thread_answers_and_wakes_the_window() {
    let files = FakeFiles::with(&[("/a.txt", Some(text()))]);
    let (woke_tx, woke) = unbounded();
    let mut worker = LinkWorker::spawn(files, Arc::new(FakeDesktop::default()), move || {
        let _ = woke_tx.send(());
    });
    worker.send(facts_job("/a.txt"));
    woke.recv_timeout(Duration::from_secs(10))
        .expect("the worker woke the window");
    let Some(Reply::Facts { facts, .. }) = worker.try_recv() else {
        panic!("a reply is waiting once the window is woken");
    };
    assert_eq!(facts, Some(text()));
}
