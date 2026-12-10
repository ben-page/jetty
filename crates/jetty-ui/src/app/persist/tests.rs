//! The settings writer: its queue, its batches and its reads of the file.

use crossbeam_channel::Receiver;
use jetty_config::{SettingEdit, SettingValue, TabPosition, TabStyle, entry};

use super::*;

/// How long a test waits for the writer thread or the watcher.
const WAIT: Duration = Duration::from_secs(10);

/// A writer on `path`, its reads loading over the default settings, and
/// the channel its reads arrive on.
fn start(path: &Path) -> (SettingsWriter, Receiver<FileRead>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let w = SettingsWriter::start(
        path.to_owned(),
        Settings::default(),
        tx,
        egui::Context::default(),
    )
    .expect("start");
    (w, rx)
}

/// The next read, which must be a reload; its settings.
fn next_reload(rx: &Receiver<FileRead>) -> Loaded {
    match rx.recv_timeout(WAIT).expect("a read") {
        FileRead::Reload(loaded) => loaded,
        other @ FileRead::Saved(_) => panic!("a reload, not {other:?}"),
    }
}

/// The next read, which must be a Save's outcome.
fn next_saved(rx: &Receiver<FileRead>) -> SaveOutcome {
    match rx.recv_timeout(WAIT).expect("a read") {
        FileRead::Saved(outcome) => outcome,
        other @ FileRead::Reload(_) => panic!("a Save's outcome, not {other:?}"),
    }
}

#[test]
fn a_pending_save_holds_the_reloaded_value_back() {
    let old = Settings::default();
    let mut new = old.clone();
    new.font.size_px += 3.0;
    new.tabs.style = TabStyle::Wrap;
    let held = hold_pending(new.clone(), &old, |s| {
        s == PendingSetting::FontSize || s == PendingSetting::TabStyle
    });
    assert_eq!(held, old);
    // Nothing pending: a hand edit applies.
    assert_eq!(hold_pending(new.clone(), &old, |_| false), new);
    // Each setting is held on its own.
    let held = hold_pending(new.clone(), &old, |s| s == PendingSetting::FontSize);
    assert_eq!(held.font.size_px, old.font.size_px);
    assert_eq!(held.tabs.style, TabStyle::Wrap);
}

#[test]
fn a_pending_position_save_holds_the_reloaded_value_back() {
    let old = Settings::default();
    let mut new = old.clone();
    new.tabs.position = TabPosition::Bottom;
    let held = hold_pending(new.clone(), &old, |s| s == PendingSetting::TabPosition);
    assert_eq!(held.tabs.position, TabPosition::Top);
    // Nothing pending: a hand edit applies.
    assert_eq!(hold_pending(new.clone(), &old, |_| false), new);
    // The style's pending flag does not hold the position.
    let held = hold_pending(new, &old, |s| s == PendingSetting::TabStyle);
    assert_eq!(held.tabs.position, TabPosition::Bottom);
}

#[test]
fn a_pending_panel_choice_holds_the_reloaded_value_back() {
    // The user opened an agent's panel; a reload of the file from before
    // the write must not close it again.
    let mut old = Settings::default();
    old.activity_panel.open_for_agents = true;
    let mut new = old.clone();
    new.activity_panel.open_for_agents = false;
    let held = hold_pending(new.clone(), &old, |s| {
        s == PendingSetting::ActivityPanelOpen
    });
    assert!(held.activity_panel.open_for_agents);
    assert!(
        !hold_pending(new, &old, |_| false)
            .activity_panel
            .open_for_agents
    );
}

#[test]
fn a_pending_panel_width_holds_the_reloaded_value_back() {
    let mut old = Settings::default();
    old.activity_panel.width_px = 360.0;
    let mut new = old.clone();
    new.activity_panel.width_px = 500.0;
    let held = hold_pending(new.clone(), &old, |s| {
        s == PendingSetting::ActivityPanelWidth
    });
    assert_eq!(held.activity_panel.width_px, 360.0);
    let held = hold_pending(new, &old, |_| false);
    assert_eq!(held.activity_panel.width_px, 500.0);
}

#[test]
fn the_writer_reports_a_save_pending_until_the_file_is_written() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, _reads) = start(&path);
    assert!(!w.is_pending(PendingSetting::FontSize));
    w.save(SettingChange::FontSize(15.0));
    assert!(w.is_pending(PendingSetting::FontSize));
    assert!(!w.is_pending(PendingSetting::TabStyle));
    assert!(!w.is_pending(PendingSetting::TabPosition));
    assert!(!w.is_pending(PendingSetting::ActivityPanelWidth));
    let end = Instant::now() + WAIT;
    while w.is_pending(PendingSetting::FontSize) {
        assert!(Instant::now() < end, "the write never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        std::fs::read_to_string(&path)
            .expect("written")
            .contains("15")
    );
}

#[test]
fn a_saved_panel_width_is_pending_under_its_own_setting_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (w, _reads) = start(&dir.path().join("config.toml"));
    w.save(SettingChange::ActivityPanelWidth(400.0));
    assert!(w.is_pending(PendingSetting::ActivityPanelWidth));
    assert!(!w.is_pending(PendingSetting::FontSize));
    let end = Instant::now() + WAIT;
    while w.is_pending(PendingSetting::ActivityPanelWidth) {
        assert!(Instant::now() < end, "the write never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_panel_drag_holds_the_width_even_with_nothing_queued() {
    let w = PendingSetting::ActivityPanelWidth;
    assert!(held_during_drag(w, false, true));
    assert!(!held_during_drag(w, false, false));
    assert!(held_during_drag(w, true, false));
    assert!(!held_during_drag(PendingSetting::FontSize, false, true));
}

fn font_edit() -> SettingEdit {
    entry("font.size_px")
        .expect("catalogue entry")
        .edit(&SettingValue::Float(16.0))
}

#[test]
fn a_batch_answers_with_the_file_read_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, reads) = start(&path);
    std::fs::write(&path, "[tabs]\nstyle = \"scroll\"\n").expect("seed");
    assert!(w.save_batch(vec![font_edit()]));
    let outcome = next_saved(&reads);
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("size_px = 16"), "{text}");
    // The answer carries the whole file as read back after the write.
    let SaveOutcome::Written(Loaded {
        settings, errors, ..
    }) = outcome
    else {
        panic!("the file read back: {outcome:?}");
    };
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(settings.font.size_px.to_bits(), 16.0f32.to_bits());
    assert_eq!(
        settings.tabs.style,
        TabStyle::Scroll,
        "the rest of the file"
    );
    assert_eq!(
        settings,
        jetty_config::load(&path, &Settings::default()).settings
    );
}

#[test]
fn a_batch_that_cannot_parse_the_file_answers_with_the_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let bad = "[font\nsize_px = \n";
    std::fs::write(&path, bad).expect("seed");
    let (w, reads) = start(&path);
    assert!(w.save_batch(vec![font_edit()]));
    let outcome = next_saved(&reads);
    assert!(
        matches!(
            &outcome,
            SaveOutcome::Failed {
                error: ConfigError::Parse { .. },
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read"), bad);
}

#[test]
fn a_failed_batch_answers_with_the_file_read_again() {
    // The write is refused (the table it edits stays broken), and the
    // answer carries the file as it is, read after the failure.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let text = "scrollback_lines = 9\n[tabs]\nstyle = \"nope\"\nposition = \"nope\"\n";
    std::fs::write(&path, text).expect("seed");
    let (w, reads) = start(&path);
    let edit = entry("tabs.style")
        .expect("catalogue entry")
        .edit(&SettingValue::Str("scroll".into()));
    assert!(w.save_batch(vec![edit]));
    let SaveOutcome::Failed { error, file } = next_saved(&reads) else {
        panic!("the write fails");
    };
    assert!(error.to_string().contains("config.toml:"), "{error}");
    assert_eq!(file.settings.scrollback_lines, 9, "the file as it is");
    assert!(!file.errors.is_empty(), "with its errors");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
}

#[test]
fn a_reload_sends_the_files_current_settings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, reads) = start(&path);
    let reload = w.reloader();
    std::fs::write(&path, "scrollback_lines = 7\n").expect("seed");
    reload();
    let loaded = next_reload(&reads);
    assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
    assert_eq!(loaded.settings.scrollback_lines, 7);
    // Each read loads over the one before: a key that fails keeps it.
    std::fs::write(&path, "scrollback_lines = 8\n[font]\nsize_px = 999.0\n").expect("edit");
    reload();
    let loaded = next_reload(&reads);
    assert_eq!(loaded.settings.scrollback_lines, 8);
    assert_eq!(loaded.settings.font.size_px.to_bits(), 14.0f32.to_bits());
    assert!(!loaded.errors.is_empty());
}

#[test]
fn a_reload_while_changes_wait_is_sent_at_once_and_writes_nothing() {
    // The worker runs here, on jobs queued before it starts: a change,
    // then a reload while the change waits out the delay, then the stop.
    // No thread and no clock: `recv_timeout` hands back a queued job
    // before it looks at the deadline.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "scrollback_lines = 7\n").expect("seed");
    let change = SettingChange::FontSize(15.0);
    let (jobs_tx, jobs) = mpsc::channel();
    for job in [Job::Change(change.clone()), Job::Reload, Job::Stop] {
        jobs_tx.send(job).expect("queued");
    }
    let (reads_tx, reads) = crossbeam_channel::unbounded();
    let pending = Arc::new(Pending::default());
    // As `SettingsWriter::save` counts it.
    pending.counter(&change).fetch_add(1, Ordering::AcqRel);
    Worker {
        path: path.clone(),
        last: Settings::default(),
        reads: reads_tx,
        wake: egui::Context::default(),
        errors: Arc::default(),
        pending: Arc::clone(&pending),
    }
    .run(&jobs);
    // One read, made before the queued change was written: the file still
    // had the old size.
    let read: Vec<_> = reads.try_iter().collect();
    let [FileRead::Reload(loaded)] = read.as_slice() else {
        panic!("one reload: {read:?}");
    };
    assert_eq!(loaded.settings.scrollback_lines, 7);
    assert_eq!(loaded.settings.font.size_px.to_bits(), 14.0f32.to_bits());
    // The stop wrote the change, and it is no longer pending.
    assert_eq!(pending.font_size.load(Ordering::Acquire), 0);
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("15"), "{text}");
}

#[test]
fn a_reload_asked_after_a_batch_arrives_after_its_answer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, reads) = start(&path);
    assert!(w.save_batch(vec![font_edit()]));
    w.reloader()();
    let SaveOutcome::Written(saved) = next_saved(&reads) else {
        panic!("written");
    };
    let reloaded = next_reload(&reads);
    assert_eq!(saved.settings.font.size_px.to_bits(), 16.0f32.to_bits());
    assert_eq!(reloaded.settings, saved.settings);
}

#[test]
fn dropping_the_writer_flushes_while_a_reloader_lives() {
    // The watcher keeps a reloader (a sender) for as long as it runs;
    // shutdown must not wait for it.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, _reads) = start(&path);
    let reload = w.reloader();
    w.save(SettingChange::FontSize(15.0));
    let (done, dropped) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(w);
        let _ = done.send(());
    });
    dropped.recv_timeout(WAIT).expect("the drop returns");
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("15"), "{text}");
    // A reload asked of a stopped writer is dropped.
    reload();
}

#[test]
fn the_watch_reads_through_the_writer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (w, reads) = start(&path);
    let (unused, _) = crossbeam_channel::unbounded();
    let watcher = watch_file(
        &path,
        Some(&w),
        Settings::default(),
        unused,
        egui::Context::default(),
    );
    assert!(watcher.is_some());
    std::fs::write(&path, "scrollback_lines = 11\n").expect("edit");
    assert_eq!(next_reload(&reads).settings.scrollback_lines, 11);
}

#[test]
fn with_no_writer_the_watch_reads_the_file_itself() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let (tx, reads) = crossbeam_channel::unbounded();
    let watcher = watch_file(
        &path,
        None,
        Settings::default(),
        tx,
        egui::Context::default(),
    );
    assert!(watcher.is_some());
    std::fs::write(&path, "scrollback_lines = 12\n").expect("edit");
    assert_eq!(next_reload(&reads).settings.scrollback_lines, 12);
}

#[test]
fn coalesce_keeps_the_last_of_each_kind() {
    let got = coalesce(vec![
        SettingChange::FontSize(15.0),
        SettingChange::TabStyle(TabStyle::Scroll),
        SettingChange::FontSize(16.0),
        SettingChange::TabPosition(TabPosition::Bottom),
        SettingChange::TabStyle(TabStyle::Wrap),
        SettingChange::TabPosition(TabPosition::Top),
        SettingChange::FontSize(17.0),
    ]);
    assert_eq!(
        got,
        vec![
            SettingChange::FontSize(17.0),
            SettingChange::TabStyle(TabStyle::Wrap),
            SettingChange::TabPosition(TabPosition::Top),
        ]
    );
}
