//! The settings dialog: applying settings, and drawing the dialog.

use jetty_config::{Loaded, SettingValue, TabStyle, entry};
use jetty_protocol::ClientMsg;

use super::*;
use crate::workspaces::prefs_of;

fn open(app: &mut ClientApp) {
    let d = Dialog::Settings(Box::new(SettingsDialog::new(
        app.settings.clone(),
        app.font_px,
    )));
    assert!(app.open_dialog(d), "the settings dialog opens");
}

/// The config file at `path` as a window loads it; it must have no error.
fn read_back(path: &Path) -> Settings {
    let loaded = jetty_config::load(path, &Settings::default());
    assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
    loaded.settings
}

fn set(app: &mut ClientApp, key: &str, v: SettingValue) {
    let Some(Dialog::Settings(d)) = app.dialog.as_mut() else {
        panic!("no settings dialog");
    };
    d.draft.set(entry(key).expect("entry"), v);
}

#[test]
fn on_settings_loaded_applies_like_a_reload() {
    let mut app = ClientApp::for_test();
    let mut new = app.settings.clone();
    new.colors = jetty_config::scheme("solarized-light").expect("scheme");
    new.font.size_px += 2.0;
    new.tabs.style = TabStyle::Scroll;
    new.window.opacity = 0.8;
    new.panes.unfocused_dim = 0.4;
    app.on_settings_loaded(new.clone());
    assert_eq!(app.settings, new);
    assert!(app.render_changes.colors);
    assert!(app.render_changes.font);
    assert!(app.render_changes.opacity);
    assert!(app.render_changes.dim);
    assert_eq!(app.font_px.to_bits(), new.font.size_px.to_bits());
    assert_eq!(app.tab_style, TabStyle::Scroll);
    assert!(app.notice.is_some(), "opacity needs a new window");
}

#[test]
fn a_reload_keeps_a_zoomed_windows_size() {
    let mut app = ClientApp::for_test();
    app.set_font_px(20.0);
    let mut new = app.settings.clone();
    new.font.size_px = 16.0;
    app.on_settings_loaded(new);
    assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
    assert_eq!(app.settings.font.size_px.to_bits(), 16.0f32.to_bits());
}

#[test]
fn preview_changes_colours_and_cancel_restores() {
    let mut app = ClientApp::for_test();
    assert_eq!(app.settings.colors.name(), "crisp-dark");
    open(&mut app);
    set(
        &mut app,
        "colors.scheme",
        SettingValue::Str("solarized-light".into()),
    );
    app.preview_settings();
    assert_eq!(app.settings.colors.name(), "solarized-light");
    assert!(app.render_changes.colors);
    app.render_changes = crate::app::RenderChanges::default();
    app.restore_settings();
    assert_eq!(app.settings.colors.name(), "crisp-dark");
    assert!(app.render_changes.colors);
}

/// Closes the settings dialog one way.
type Closer = fn(&mut ClientApp);

#[test]
fn reset_restores_a_previewed_setting() {
    // Each way the dialog goes unsaved puts the window back, once: a
    // reconnect (`reset`), closing it, and closing the window.
    let closers: [(&str, Closer); 3] = [
        ("reset", |a| a.reset(crossbeam_channel::unbounded().1)),
        ("close_dialog", ClientApp::close_dialog),
        ("on_exit", |a| eframe::App::on_exit(a)),
    ];
    for (name, close) in closers {
        let mut app = ClientApp::for_test();
        open(&mut app);
        set(
            &mut app,
            "colors.scheme",
            SettingValue::Str("solarized-light".into()),
        );
        app.preview_settings();
        assert_eq!(app.settings.colors.name(), "solarized-light", "{name}");
        app.render_changes = crate::app::RenderChanges::default();
        close(&mut app);
        assert!(app.dialog.as_ref().is_none(), "{name}: closed");
        assert_eq!(app.settings.colors.name(), "crisp-dark", "{name}: restored");
        assert!(app.render_changes.colors, "{name}");
    }
}

#[test]
fn preview_sends_no_prefs() {
    let mut app = ClientApp::for_test();
    let before = prefs_of(&app.settings);
    open(&mut app);
    // A value other than the file's, for a setting that reaches the prefs.
    let other = if app.settings.workspaces.window_mode == jetty_config::WindowMode::Switcher {
        "window"
    } else {
        "switcher"
    };
    set(
        &mut app,
        "workspaces.window_mode",
        SettingValue::Str(other.into()),
    );
    app.preview_settings();
    assert_eq!(prefs_of(&app.settings), before, "prefs apply at Save");
    assert!(
        !app.take_sent()
            .iter()
            .any(|m| matches!(m, ClientMsg::SetPrefs(_)))
    );
}

#[test]
fn cancel_restores_a_zoomed_window() {
    let mut app = ClientApp::for_test();
    let mut file = app.settings.clone();
    file.font.size_px = 14.0;
    app.apply_settings(file);
    app.set_font_px(20.0);
    open(&mut app);
    set(&mut app, "font.size_px", SettingValue::Float(16.0));
    app.preview_settings();
    assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
    app.restore_settings();
    assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
    assert_eq!(app.settings.font.size_px.to_bits(), 14.0f32.to_bits());
}

#[test]
fn a_rebase_then_cancel_follows_the_file_in_an_unzoomed_window() {
    let mut app = ClientApp::for_test();
    let mut file = app.settings.clone();
    file.font.size_px = 14.0;
    app.apply_settings(file.clone());
    assert_eq!(app.font_px.to_bits(), 14.0f32.to_bits());
    open(&mut app);
    file.font.size_px = 16.0;
    app.on_settings_loaded(file.clone());
    assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
    app.restore_settings();
    assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
    // Still following the file: not read as a zoom.
    app.close_dialog();
    file.font.size_px = 17.0;
    app.on_settings_loaded(file);
    assert_eq!(app.font_px.to_bits(), 17.0f32.to_bits());
}

#[test]
fn a_reverted_font_edit_shows_the_zoomed_size_again() {
    let mut app = ClientApp::for_test();
    let mut file = app.settings.clone();
    file.font.size_px = 14.0;
    app.apply_settings(file);
    app.set_font_px(20.0);
    open(&mut app);
    set(&mut app, "font.size_px", SettingValue::Float(16.0));
    app.preview_settings();
    assert_eq!(app.font_px.to_bits(), 16.0f32.to_bits());
    set(&mut app, "font.size_px", SettingValue::Float(14.0));
    app.preview_settings();
    assert_eq!(app.font_px.to_bits(), 20.0f32.to_bits());
    assert!(app.render_changes.font);
}

#[test]
fn a_reload_while_open_keeps_previewing_the_draft() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(
        &mut app,
        "colors.scheme",
        SettingValue::Str("gruvbox-dark".into()),
    );
    app.preview_settings();
    let mut new = app.settings.clone();
    new.colors = jetty_config::scheme("crisp-dark").expect("scheme");
    new.tabs.style = TabStyle::Scroll;
    app.on_settings_loaded(new);
    assert_eq!(app.settings.colors.name(), "gruvbox-dark");
    assert_eq!(app.tab_style, TabStyle::Scroll);
}

// Drawing the dialog.

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Rect, Shape};
use jetty_config::{Category, Kind, entries};

use super::draw::{SIDEBAR_GAP, SIDEBAR_W, snap_float, snap_int};
use crate::app::dialog_frame::PAD;
use crate::app::test_support::{button, dialog_rect, shapes, shown, text, window};
use crate::settings_dialog::search::search;

/// The window most tests show the dialog in: room for its full size.
fn big() -> Rect {
    window(1600.0, 1000.0)
}

/// A dialog over `settings` with `edit` applied to it first.
fn dialog_with(settings: Settings, edit: impl FnOnce(&mut SettingsDialog)) -> Dialog {
    let mut d = SettingsDialog::new(settings, 14.0);
    edit(&mut d);
    Dialog::Settings(Box::new(d))
}

/// The open settings dialog.
fn the_dialog(app: &mut ClientApp) -> &mut SettingsDialog {
    match app.dialog.as_mut() {
        Some(Dialog::Settings(d)) => d,
        _ => panic!("the settings dialog is open"),
    }
}

/// Every text drawn in `out` with its rect on screen.
fn texts(out: &egui::FullOutput) -> Vec<(String, Rect)> {
    shapes(out)
        .into_iter()
        .filter_map(|s| match s {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect()
}

/// The left edge of the right pane (right of the sidebar).
fn pane_left(app: &ClientApp) -> f32 {
    dialog_rect(app).left() + PAD + SIDEBAR_W
}

/// Every text drawn in the right pane while it is scrolled from top to
/// bottom, in a window of `screen`.
fn pane_texts(app: &mut ClientApp, screen: Rect) -> Vec<String> {
    let out = app.show_dialog(screen, 4, Vec::new());
    let d = dialog_rect(app);
    let left = pane_left(app);
    let at = Pos2::new(left + 100.0, d.center().y);
    let mut seen: Vec<String> = Vec::new();
    let mut keep = |out: &egui::FullOutput| {
        for (t, r) in texts(out) {
            if r.left() >= left && d.contains_rect(r) && !seen.contains(&t) {
                seen.push(t);
            }
        }
    };
    keep(&out);
    for _ in 0..16 {
        let wheel = vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                phase: egui::TouchPhase::Move,
                source: MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ];
        let out = app.show_dialog(screen, 1, wheel);
        keep(&out);
        let out = app.show_dialog(screen, 1, Vec::new());
        keep(&out);
    }
    seen
}

/// A primary click at `pos`: the pointer moves there, then a press and a
/// release a tenth of a second apart (`show_dialog`'s second between frames
/// is too long for a click), then a frame to settle.
fn click(app: &mut ClientApp, screen: Rect, pos: Pos2) {
    let press = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.show_dialog(screen, 1, vec![Event::PointerMoved(pos)]);
    for events in [vec![press(true)], vec![press(false)]] {
        let time = app.ctx.input(|i| i.time) + 0.1;
        app.frame_in(screen, time, events, |app, _| app.dialogs());
    }
    app.show_dialog(screen, 1, Vec::new());
}

/// The control on the row labelled `label`: the right-most drawn rect on
/// the label's line, well right of it, no taller than a line or two (not
/// the scroll bar).
fn control(out: &egui::FullOutput, label: &str) -> Rect {
    let (_, l) = text(out, label);
    shapes(out)
        .into_iter()
        .filter_map(|s| match s {
            Shape::Rect(r)
                if r.rect.left() > l.right() + 40.0
                    && r.rect.height() < 2.0 * l.height()
                    && r.rect.top() < l.bottom()
                    && r.rect.bottom() > l.top() =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .max_by(|a, b| a.right().total_cmp(&b.right()))
        .unwrap_or_else(|| panic!("{label:?} has a control"))
}

#[test]
fn settings_fits_its_cap_and_nine_tenths_of_the_window() {
    for ((w, h), (most_w, most_h)) in [
        ((1600.0, 1000.0), (760.0, 520.0)),
        ((600.0, 400.0), (540.0, 360.0)),
    ] {
        let (app, _) = shown(dialog_with(Settings::default(), |_| {}), window(w, h));
        let d = dialog_rect(&app);
        assert!(d.width() <= most_w + 0.5, "{w}×{h}: {d:?}");
        assert!(d.height() <= most_h + 0.5, "{w}×{h}: {d:?}");
        // Its size is the cap, not its content's.
        assert!(d.width() >= most_w - 1.0, "{w}×{h}: {d:?}");
        assert!(d.height() >= most_h - 1.0, "{w}×{h}: {d:?}");
    }
}

#[test]
fn the_buttons_are_open_config_left_and_cancel_save_right() {
    let (app, out) = shown(dialog_with(Settings::default(), |_| {}), big());
    let centre = dialog_rect(&app).center().x;
    let open = button(&out, "Open config.toml");
    let cancel = button(&out, "Cancel");
    let save = button(&out, "Save");
    assert!(open.right() < centre, "{open:?}");
    assert!(cancel.right() < save.left(), "{cancel:?} {save:?}");
    assert!(cancel.left() > centre, "{cancel:?}");
}

#[test]
fn each_category_shows_its_entries() {
    for &c in Category::ALL {
        let mut app = ClientApp::for_test();
        assert!(app.open_dialog(dialog_with(Settings::default(), |d| d.category = c)));
        let seen = pane_texts(&mut app, big());
        for e in entries() {
            let shown = seen.iter().any(|t| t == e.label);
            if e.category == c {
                assert!(shown, "{c:?}: {:?} is shown in {seen:?}", e.label);
            } else if e.label != c.label() {
                assert!(!shown, "{c:?}: {:?} is not shown", e.label);
            }
        }
        assert!(!the_dialog(&mut app).draft.is_dirty(), "{c:?}: no edit");
    }
}

#[test]
fn a_new_terminals_entry_shows_its_pill() {
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| {
        d.category = Category::Terminal;
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let (_, label) = text(&out, "Scrollback");
    let (_, pill) = text(&out, "new terminals");
    assert!(pill.left() > label.right(), "{label:?} {pill:?}");
    assert!(pill.left() - label.right() < 40.0, "{label:?} {pill:?}");
    let mid = pill.center().y;
    assert!(
        label.top() < mid && mid < label.bottom(),
        "{label:?} {pill:?}"
    );
}

#[test]
fn a_new_windows_entry_shows_its_pill() {
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| {
        d.category = Category::TabsAndWindows;
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let (_, label) = text(&out, "GPU");
    let (_, pill) = text(&out, "new windows");
    assert!(pill.left() > label.right(), "{label:?} {pill:?}");
    assert!(pill.left() - label.right() < 40.0, "{label:?} {pill:?}");
    let mid = pill.center().y;
    assert!(
        label.top() < mid && mid < label.bottom(),
        "{label:?} {pill:?}"
    );
}

#[test]
fn a_text_entry_edits_its_draft() {
    let word_chars = entry("selection.word_chars").expect("entry");
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| {
        d.category = Category::Terminal;
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let field = control(&out, "Word characters");
    click(&mut app, big(), field.center());
    let mut typed = press(egui::Key::End);
    typed.push(Event::Text("!".to_owned()));
    app.show_dialog(big(), 2, typed);
    let want = format!("{}!", jetty_config::DEFAULT_WORD_CHARS);
    assert_eq!(
        the_dialog(&mut app).draft.value(word_chars),
        SettingValue::Str(want)
    );
}

#[test]
fn a_changed_entry_shows_its_dot() {
    let ligatures = entry("font.ligatures").expect("entry");
    let on = Settings::default().font.ligatures;
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| {
        d.draft.set(ligatures, SettingValue::Bool(!on));
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let dots: Vec<Pos2> = shapes(&out)
        .into_iter()
        .filter_map(|s| match s {
            Shape::Circle(c) => Some(c.center),
            _ => None,
        })
        .collect();
    let has_dot = |label: &str| {
        let (_, l) = text(&out, label);
        dots.iter()
            .any(|p| p.x < l.left() && p.x > l.left() - 16.0 && p.y > l.top() && p.y < l.bottom())
    };
    assert!(has_dot("Ligatures"));
    for label in ["Colour scheme", "Font", "Font size", "Cursor shape"] {
        assert!(!has_dot(label), "{label}");
    }
}

#[test]
fn typing_a_query_lists_matches_from_every_category() {
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| d.query = "tab".into())));
    let seen = pane_texts(&mut app, big());
    let found = search("tab");
    assert!(found.len() >= 2, "matches in more than one category");
    for (c, es) in &found {
        assert!(
            seen.iter().any(|t| t == c.label()),
            "{c:?} heading in {seen:?}"
        );
        for e in es {
            assert!(
                seen.iter().any(|t| t == e.label),
                "{:?} in {seen:?}",
                e.label
            );
        }
    }
    let tabs = found.iter().find(|(c, _)| *c == Category::TabsAndWindows);
    assert!(tabs.is_some_and(|(_, es)| es.len() >= 2), "{found:?}");
    for label in ["Font size", "Ligatures", "Notifications"] {
        assert!(!seen.iter().any(|t| t == label), "{label} does not match");
    }
}

#[test]
fn an_uninstalled_font_is_shown_and_kept() {
    let mut settings = Settings::default();
    settings.font.family = Some("Nope Mono".into());
    let mut app = ClientApp::for_test();
    assert!(app.open_dialog(dialog_with(settings, |d| {
        d.fonts = FontFamilies {
            monospace: vec!["DejaVu Sans Mono".into()],
            all: vec!["DejaVu Sans Mono".into(), "Noto Sans".into()],
        };
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let (_, family) = text(&out, "Nope Mono");
    assert!(family.left() > pane_left(&app), "{family:?}");
    assert!(!the_dialog(&mut app).draft.is_dirty());
    assert_eq!(app.settings.font.family, None, "nothing previewed");
}

#[test]
fn profiles_page_lists_profiles_read_only() {
    let mut app = ClientApp::for_test();
    let before = app.settings.clone();
    assert!(app.open_dialog(dialog_with(Settings::default(), |d| {
        d.category = Category::Profiles;
    })));
    let out = app.show_dialog(big(), 8, Vec::new());
    let mut rows = Vec::new();
    for p in &app.settings.profiles {
        let (_, r) = text(&out, &p.name);
        assert!(r.left() > pane_left(&app), "{}: {r:?}", p.name);
        rows.push(r.center());
    }
    assert_ne!(rows, Vec::new());
    text(&out, "Your shell");
    text(&out, "Profiles are edited in config.toml.");
    // Clicking along each profile's row changes nothing.
    let right = dialog_rect(&app).right() - PAD - 20.0;
    for p in rows {
        for x in [p.x, f32::midpoint(p.x, right), right] {
            click(&mut app, big(), Pos2::new(x, p.y));
        }
    }
    assert!(!the_dialog(&mut app).draft.is_dirty());
    assert_eq!(app.settings, before);
}

#[test]
fn an_edit_previews_and_discard_restores() {
    let mut app = ClientApp::for_test();
    let on = app.settings.font.ligatures;
    assert!(app.open_dialog(dialog_with(app.settings.clone(), |_| {})));
    let out = app.show_dialog(big(), 8, Vec::new());
    let toggle = control(&out, "Ligatures");
    click(&mut app, big(), toggle.center());
    assert!(the_dialog(&mut app).draft.is_dirty());
    assert_eq!(app.settings.font.ligatures, !on, "previewed");
    app.show_dialog(big(), 4, press(egui::Key::Escape));
    assert!(app.dialog.is_open(), "Escape asks first");
    click_button(&mut app, "Discard");
    assert!(!app.dialog.is_open(), "Discard closes");
    assert_eq!(app.settings.font.ligatures, on, "restored");
}

#[test]
fn numbers_snap_to_the_step_and_range() {
    // Dragging back to the file's value leaves no float noise behind.
    assert_eq!(snap_float(0.900_000_000_000_000_1, 0.1, 1.0, 0.05), 0.9);
    assert_eq!(snap_float(16.000_002, 4.0, 200.0, 0.5), 16.0);
    assert_eq!(snap_float(16.3, 4.0, 200.0, 0.5), 16.5);
    assert_eq!(snap_float(1.4, 0.1, 1.0, 0.05), 1.0);
    assert_eq!(snap_float(0.0, 0.1, 1.0, 0.05), 0.1);
    assert_eq!(snap_float(333.0, 200.0, 800.0, 10.0), 330.0);
    assert_eq!(snap_int(12_345, 0, 1_000_000, 1000), 12_000);
    assert_eq!(snap_int(2_000_000, 0, 1_000_000, 1000), 1_000_000);
    assert_eq!(snap_int(0, 1, 3600, 1), 1);
    // Every Float entry's own default survives a snap.
    let base = Settings::default();
    for e in entries() {
        if let (Kind::Float { min, max, step, .. }, SettingValue::Float(v)) =
            (e.kind, e.read(&base))
        {
            assert_eq!(snap_float(v, min, max, step), v, "{}", e.key);
        }
    }
}

// Save, Cancel and the discard prompt.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};

use super::persist::{FileRead, SaveOutcome, SettingsWriter};

mod save_after_close;

/// A key press of `key`.
fn press(key: egui::Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

/// An app with the dialog open over a real writer on `dir`'s config file,
/// holding `file` if any.
fn saving_app(dir: &Path, file: Option<&str>) -> (ClientApp, PathBuf) {
    let path = dir.join("config.toml");
    if let Some(text) = file {
        std::fs::write(&path, text).expect("write the file");
    }
    let mut app = ClientApp::for_test();
    // The writer's reads share the test's channel (`reload_file`).
    let reads = app.recorded.settings_tx.clone().expect("the test sender");
    let writer = SettingsWriter::start(path.clone(), app.settings.clone(), reads, app.ctx.clone());
    app.settings_writer = Some(writer.expect("the writer starts"));
    open(&mut app);
    (app, path)
}

/// Clicks the button labelled `label`, drawn in the last frame.
fn click_button(app: &mut ClientApp, label: &str) {
    let out = app.show_dialog(big(), 4, Vec::new());
    let at = button(&out, label).center();
    click(app, big(), at);
}

/// Shows frames until the dialog closes; false after ten seconds.
fn closes(app: &mut ClientApp) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while app.dialog.is_open() {
        if Instant::now() > end {
            return false;
        }
        app.show_dialog(big(), 1, Vec::new());
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Shows frames until the dialog holds an error; its text.
fn error_after_save(app: &mut ClientApp) -> String {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        app.show_dialog(big(), 1, Vec::new());
        if let Some(e) = the_dialog(app).error.clone() {
            return e;
        }
        assert!(Instant::now() < end, "the save never answered");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn save_with_no_changes_closes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    click_button(&mut app, "Save");
    assert!(!app.dialog.is_open(), "closed at once");
    std::thread::sleep(Duration::from_millis(100));
    assert!(!path.exists(), "nothing written");
}

#[test]
fn save_writes_the_draft_and_closes_on_ok() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    app.preview_settings();
    click_button(&mut app, "Save");
    assert!(closes(&mut app), "closes on the writer's reply");
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.contains("style = \"scroll\""), "{text}");
    assert_eq!(app.tab_style, TabStyle::Scroll, "keeps the preview");
}

/// Waits (at most ten seconds) for the writer's answer to the Save in
/// progress, and hands it to the app for its next frame to read.
fn await_reply(app: &mut ClientApp) {
    let held = hold_reply(app);
    release(&held);
}

/// The writer's channel of file reads, held back from the app (the first),
/// and the sender of the relay the app reads instead (the second), which
/// carries the test's own reloads (`reload_file`) at once and the writer's
/// answer only at [`release`]: the app keeps a Save pending until then.
type HeldReply = (Receiver<FileRead>, Sender<FileRead>);

/// Holds the writer's answer to the Save in progress back from the app.
fn hold_reply(app: &mut ClientApp) -> HeldReply {
    assert!(app.pending_save.is_some(), "a Save in progress");
    let (tx, relay) = crossbeam_channel::unbounded();
    let rx = std::mem::replace(&mut app.settings_rx, relay);
    app.recorded.settings_tx = Some(tx.clone());
    (rx, tx)
}

/// Waits (at most ten seconds) for the held answer and passes it on, after
/// whatever the relay holds already, for the app's next frame to read.
fn release((rx, tx): &HeldReply) {
    let read = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the writer answers");
    assert!(matches!(read, FileRead::Saved(_)), "{read:?}");
    tx.send(read).expect("the relay holds the receiver");
}

/// A Save pending, as `save_settings` leaves one with a writer; returns
/// the sender of the app's file reads, on which the test sends the answer.
fn pending_save(app: &mut ClientApp) -> Sender<FileRead> {
    let saved_font_px = app.font_px;
    let d = the_dialog(app);
    d.saving = true;
    let pending = PendingSave {
        base: d.draft.base().clone(),
        opened_font_px: d.opened_font_px,
        saved_font_px,
    };
    app.pending_save = Some(pending);
    app.recorded.settings_tx.clone().expect("the test sender")
}

/// The writer thread going away: the app's channel of file reads
/// disconnects.
fn hang_up(app: &mut ClientApp) {
    drop(app.feed_settings());
}

/// A Save's answer after a good write: `file`, as read back.
fn written(file: Loaded) -> FileRead {
    FileRead::Saved(SaveOutcome::Written(file))
}

/// A Save's answer after a failed write: `error`, and the file read again
/// after it, `file` with no error.
fn failed(error: jetty_config::ConfigError, file: Settings) -> FileRead {
    FileRead::Saved(SaveOutcome::Failed {
        error,
        file: Loaded::new(file, Vec::new()),
    })
}

/// What `logic` and then `ui` do with the settings in one frame: `logic`'s
/// own settings work (`frame_free_logic`: the watcher's reloads), then the
/// dialog (its Save reply); then the next frame's `logic` (the prefs a change
/// sends), which comes only as soon as the returned repaint delay says.
/// Returns that delay.
fn settings_frame(app: &mut ClientApp) -> Duration {
    let ctx = app.ctx.clone();
    app.frame_free_logic(&ctx);
    let out = app.show_dialog(big(), 1, Vec::new());
    app.frame_free_logic(&ctx);
    out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// A window mode other than `s`'s, as the file spells it.
fn other_window_mode(s: &Settings) -> &'static str {
    if s.workspaces.window_mode == jetty_config::WindowMode::Switcher {
        "window"
    } else {
        "switcher"
    }
}

/// Whether the renderer has nothing to redo.
fn no_render_changes(r: &crate::app::RenderChanges) -> bool {
    !(r.colors || r.font || r.emoji || r.cursor || r.opacity || r.ligatures)
}

#[test]
fn save_applies_the_written_settings_without_a_watcher() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    app.set_conn_state(crate::ConnState::Ready);
    app.sync_prefs();
    app.take_sent();
    let new_terminal = entry("new_terminal").expect("entry");
    let window_mode = entry("workspaces.window_mode").expect("entry");
    assert!(!new_terminal.previews && !window_mode.previews);
    let mode = other_window_mode(&app.settings);
    // Two settings that do not preview, and one that does.
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    set(
        &mut app,
        "workspaces.window_mode",
        SettingValue::Str(mode.into()),
    );
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    app.preview_settings();
    assert_ne!(
        new_terminal.read(&app.settings),
        SettingValue::Str("window".into())
    );
    // Save as its button does, with no frame after it that could take the
    // reply before the test holds it.
    app.save_settings();
    await_reply(&mut app);
    // The reply's frame asks for the next at once: its effects (the prefs,
    // the renderer's changes) are carried out there, not at the next input.
    let delay = settings_frame(&mut app);
    assert!(!app.dialog.is_open(), "closes on the writer's reply");
    assert_eq!(delay, Duration::ZERO, "a repaint at once");
    let file = read_back(&path);
    assert_eq!(
        new_terminal.read(&app.settings),
        SettingValue::Str("window".into())
    );
    assert_eq!(
        window_mode.read(&app.settings),
        SettingValue::Str(mode.into())
    );
    assert_eq!(app.settings, file, "the window shows what was written");
    assert_eq!(app.tab_style, TabStyle::Scroll);
    let prefs: Vec<_> = app
        .take_sent()
        .into_iter()
        .filter(|m| matches!(m, ClientMsg::SetPrefs(_)))
        .collect();
    assert_eq!(
        prefs,
        [ClientMsg::SetPrefs(prefs_of(&file))],
        "the saved prefs, once"
    );
    // The watcher's reload of the same file, after the reply, changes
    // nothing that matters: no redraw work, no second SetPrefs.
    app.render_changes = crate::app::RenderChanges::default();
    app.reload_file(file.clone());
    settings_frame(&mut app);
    assert_eq!(app.settings, file);
    assert!(no_render_changes(&app.render_changes));
    assert_eq!(app.take_sent(), [] as [ClientMsg; 0], "no second SetPrefs");
    // Reopening the dialog shows the saved values.
    open(&mut app);
    assert_eq!(
        new_terminal.read(the_dialog(&mut app).draft.base()),
        SettingValue::Str("window".into())
    );
    assert!(!the_dialog(&mut app).draft.is_dirty());
}

#[test]
fn an_older_reload_around_a_save_ends_on_the_saved_settings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    let before = app.settings.clone();
    let new_terminal = entry("new_terminal").expect("entry");
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    // Save as its button does, with no frame after it that could take the
    // answer before the test holds it.
    app.save_settings();
    let held = hold_reply(&mut app);
    // The file was read before the Save wrote it: that read is sent before
    // the Save's answer, and both arrive in one frame, in that order, so
    // the answer wins.
    app.reload_file(before.clone());
    release(&held);
    settings_frame(&mut app);
    assert!(!app.dialog.is_open());
    let file = read_back(&path);
    assert_eq!(app.settings, file);
    // Arriving in a later frame it is applied, as any reload is; the
    // watcher's reload of the Save's own write follows it and wins.
    app.reload_file(before.clone());
    settings_frame(&mut app);
    assert_eq!(app.settings, before);
    app.reload_file(file.clone());
    settings_frame(&mut app);
    assert_eq!(
        new_terminal.read(&app.settings),
        SettingValue::Str("window".into())
    );
}

#[test]
fn a_newer_reload_after_a_saves_read_back_wins() {
    // #337: the Save's read-back, then a reload of a newer outside edit,
    // both taken in one frame: the window ends on the newer file.
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    app.save_settings();
    await_reply(&mut app);
    let mut newer = read_back(&path);
    newer.tabs.style = TabStyle::Scroll;
    app.reload_file(newer.clone());
    settings_frame(&mut app);
    assert!(!app.dialog.is_open(), "the Save closed its dialog");
    assert!(app.pending_save.is_none());
    assert_eq!(app.settings, newer, "the newer file wins");
    assert_eq!(app.tab_style, TabStyle::Scroll);
}

#[test]
fn a_pending_save_keeps_the_dialog_open_and_disables_save() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    let tx = pending_save(&mut app);
    // Save is disabled: a click on it starts nothing.
    let out = app.show_dialog(big(), 4, Vec::new());
    let at = button(&out, "Save").center();
    click(&mut app, big(), at);
    assert!(app.dialog.is_open());
    assert!(the_dialog(&mut app).saving);
    assert!(app.pending_save.is_some());
    assert!(the_dialog(&mut app).error.is_none());
    let mut saved = app.settings.clone();
    saved.tabs.style = TabStyle::Scroll;
    tx.send(written(Loaded::new(saved, Vec::new())))
        .expect("send");
    app.show_dialog(big(), 1, Vec::new());
    assert!(!app.dialog.is_open(), "closes on Ok");
    assert_eq!(
        app.tab_style,
        TabStyle::Scroll,
        "the file read back applies"
    );
}

#[test]
fn a_save_reply_asks_for_the_next_frame_at_once() {
    // A reply with no wake from a writer: the app itself must ask for the
    // frame that carries out what the reply changed (`logic`'s prefs, the
    // renderer's changes), not wait for the next input.
    let delay = |out: &egui::FullOutput| out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    let tx = pending_save(&mut app);
    // Frames until the dialog is settled and asks for nothing but the
    // pending Save's backstop.
    let out = app.show_dialog(big(), 6, Vec::new());
    assert!(delay(&out) > Duration::ZERO, "{:?}", delay(&out));
    let mut saved = app.settings.clone();
    saved.tabs.style = TabStyle::Scroll;
    tx.send(written(Loaded::new(saved, Vec::new())))
        .expect("send");
    let out = app.show_dialog(big(), 1, Vec::new());
    assert!(!app.dialog.is_open());
    assert_eq!(delay(&out), Duration::ZERO);
}

#[test]
fn a_saved_file_that_reads_back_with_errors_shows_them() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    let tx = pending_save(&mut app);
    let mut saved = app.settings.clone();
    saved.tabs.style = TabStyle::Scroll;
    let error = load_error(3, "font", "font.size_px 999 is out of range");
    let text = error.to_string();
    tx.send(written(Loaded::new(saved, vec![error])))
        .expect("send");
    app.show_dialog(big(), 1, Vec::new());
    // The write succeeded, so the dialog closes and the file applies; the
    // read back has an error as a reload can, so it is shown as one.
    assert!(!app.dialog.is_open());
    assert_eq!(app.tab_style, TabStyle::Scroll, "the rest applies");
    assert_eq!(app.config_errors, std::slice::from_ref(&text));
    let notice = app.notice.as_ref().map(|(n, _)| n.clone());
    assert_eq!(notice, Some(super::super::notice::settings_errors(&[text])));
}

#[test]
fn a_stopped_writer_is_an_error() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    // No writer at all.
    click_button(&mut app, "Save");
    app.show_dialog(big(), 1, Vec::new());
    let e = the_dialog(&mut app).error.clone().expect("an error");
    assert!(e.contains("writer stopped"), "{e}");
    assert!(!the_dialog(&mut app).saving);
    assert!(app.pending_save.is_none());
    // A writer that goes away before it answers.
    the_dialog(&mut app).error = None;
    pending_save(&mut app);
    hang_up(&mut app);
    app.show_dialog(big(), 1, Vec::new());
    assert!(app.pending_save.is_none());
    let d = the_dialog(&mut app);
    assert!(!d.saving);
    assert!(
        d.error
            .as_deref()
            .is_some_and(|e| e.contains("writer stopped"))
    );
}

#[test]
fn a_writer_found_gone_is_let_go_once() {
    // The writer's channel disconnects with no Save pending (its thread
    // ended): the window lets go of it, so the warning is logged once and
    // a later Save is refused at once.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = ClientApp::for_test();
    let (reads, _) = crossbeam_channel::unbounded();
    let writer = SettingsWriter::start(
        dir.path().join("config.toml"),
        Settings::default(),
        reads,
        app.ctx.clone(),
    );
    app.settings_writer = Some(writer.expect("the writer starts"));
    hang_up(&mut app);
    settings_frame(&mut app);
    assert!(app.settings_writer.is_none(), "let go");
    settings_frame(&mut app);
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    click_button(&mut app, "Save");
    assert!(app.pending_save.is_none());
    let e = the_dialog(&mut app).error.clone().expect("an error");
    assert!(e.contains("writer stopped"), "{e}");
}

#[test]
fn a_save_error_keeps_the_dialog_and_the_draft() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, _) = saving_app(dir.path(), Some("[font\n"));
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    click_button(&mut app, "Save");
    let e = error_after_save(&mut app);
    assert!(e.contains("config.toml:"), "{e}");
    assert!(
        e.split("config.toml:")
            .nth(1)
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())),
        "a line number: {e}"
    );
    assert!(app.dialog.is_open());
    assert!(the_dialog(&mut app).draft.is_dirty());
    assert!(
        !the_dialog(&mut app).saving && app.pending_save.is_none(),
        "Save is enabled again"
    );
    let out = app.show_dialog(big(), 2, Vec::new());
    text(&out, &e);
}

#[test]
fn save_succeeds_beside_an_error_elsewhere() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = "[keys]\n# mine\nnew_tab = \"ctrl+\" # broken\n";
    let (mut app, path) = saving_app(dir.path(), Some(bad));
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    click_button(&mut app, "Save");
    assert!(closes(&mut app), "closes on the writer's reply");
    let text = std::fs::read_to_string(&path).expect("written");
    assert!(text.starts_with(bad), "the bad table is untouched: {text}");
    assert!(text.contains("style = \"scroll\""), "{text}");
}

#[test]
fn save_into_a_table_that_stays_broken_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = "[tabs]\nstyle = \"nope\"\nposition = \"nope\"\n";
    let (mut app, path) = saving_app(dir.path(), Some(bad));
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    click_button(&mut app, "Save");
    let e = error_after_save(&mut app);
    assert!(e.contains("config.toml:"), "{e}");
    assert!(app.dialog.is_open());
    assert_eq!(std::fs::read_to_string(&path).expect("read"), bad);
}

#[test]
fn escape_with_changes_asks_and_keep_editing_returns() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    app.show_dialog(big(), 4, press(egui::Key::Escape));
    assert!(app.dialog.is_open());
    let out = app.show_dialog(big(), 2, Vec::new());
    text(&out, "Discard changes?");
    button(&out, "Discard");
    click(&mut app, big(), button(&out, "Keep editing").center());
    let out = app.show_dialog(big(), 2, Vec::new());
    assert!(app.dialog.is_open());
    assert!(!the_dialog(&mut app).confirm_discard);
    assert!(the_dialog(&mut app).draft.is_dirty());
    assert!(!texts(&out).iter().any(|(t, _)| t == "Discard changes?"));
}

#[test]
fn escape_on_the_prompt_keeps_editing() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    app.show_dialog(big(), 4, press(egui::Key::Escape));
    assert!(the_dialog(&mut app).confirm_discard);
    app.show_dialog(big(), 2, press(egui::Key::Escape));
    assert!(app.dialog.is_open());
    assert!(!the_dialog(&mut app).confirm_discard);
    assert!(the_dialog(&mut app).draft.is_dirty());
}

#[test]
fn discard_restores_this_window() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(
        &mut app,
        "colors.scheme",
        SettingValue::Str("gruvbox-dark".into()),
    );
    app.preview_settings();
    assert_eq!(app.settings.colors.name(), "gruvbox-dark");
    app.show_dialog(big(), 4, press(egui::Key::Escape));
    click_button(&mut app, "Discard");
    assert!(!app.dialog.is_open());
    assert_eq!(app.settings.colors.name(), "crisp-dark");
}

#[test]
fn cancel_with_changes_asks_too() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    click_button(&mut app, "Cancel");
    assert!(the_dialog(&mut app).confirm_discard);
}

#[test]
fn escape_without_changes_closes() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    app.show_dialog(big(), 4, press(egui::Key::Escape));
    assert!(!app.dialog.is_open());
}

#[test]
fn enter_commits_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, path) = saving_app(dir.path(), None);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    app.show_dialog(big(), 4, press(egui::Key::Enter));
    std::thread::sleep(Duration::from_millis(200));
    assert!(app.dialog.is_open());
    assert!(app.pending_save.is_none(), "no batch queued");
    assert!(the_dialog(&mut app).draft.is_dirty());
    assert!(!path.exists(), "nothing written");
}

#[test]
fn an_invalid_file_shows_a_banner_and_keeps_the_draft() {
    let mut app = ClientApp::for_test();
    app.config_errors = vec!["config.toml:3:1: expected a value".into()];
    open(&mut app);
    set(&mut app, "tabs.style", SettingValue::Str("scroll".into()));
    let out = app.show_dialog(big(), 4, Vec::new());
    text(
        &out,
        "config.toml has an error; a change elsewhere in the file still saves, a change to a table or setting listed here is refused:",
    );
    let (_, banner) = text(&out, "config.toml:3:1: expected a value");
    assert!(
        banner.left() > pane_left(&app),
        "above the pages: {banner:?}"
    );
    assert!(the_dialog(&mut app).draft.is_dirty());
    // A failed Save's error goes with the next good reload too.
    the_dialog(&mut app).error = Some("config.toml:9:9: other".into());
    let out = app.show_dialog(big(), 2, Vec::new());
    text(&out, "Not saved:");
    // A good reload clears both.
    let new = app.settings.clone();
    app.on_settings_loaded(new);
    assert_eq!(app.config_errors, Vec::<String>::new());
    assert!(the_dialog(&mut app).error.is_none());
    let out = app.show_dialog(big(), 2, Vec::new());
    assert!(
        !texts(&out)
            .iter()
            .any(|(t, _)| t.contains("expected a value")
                || t.contains("other")
                || t == "Not saved:")
    );
}

/// A load error at `line` in `config.toml`, costing `key`.
fn load_error(line: usize, key: &str, message: &str) -> jetty_config::ConfigError {
    jetty_config::ConfigError::Invalid {
        path: "config.toml".into(),
        line,
        col: 1,
        key: Some(key.to_owned()),
        message: message.to_owned(),
    }
}

#[test]
fn a_reload_with_errors_applies_the_rest_and_keeps_the_banner() {
    let mut app = ClientApp::for_test();
    let feed = app.feed_settings();
    let mut new = app.settings.clone();
    new.tabs.style = TabStyle::Scroll;
    let errors = vec![
        load_error(3, "font", "font.size_px 999 is out of range"),
        load_error(9, "window", "window.opacity 7 is out of range"),
    ];
    feed.send(FileRead::Reload(Loaded::new(new, errors)))
        .expect("the app holds the receiver");
    app.reload_settings();
    // The rest applies; applying clears the banner, so the errors come after.
    assert_eq!(app.settings.tabs.style, TabStyle::Scroll);
    assert_eq!(app.tab_style, TabStyle::Scroll);
    assert_eq!(
        app.config_errors,
        [
            "config.toml:3:1: font.size_px 999 is out of range",
            "config.toml:9:1: window.opacity 7 is out of range",
        ]
    );
    let (notice, _) = app.notice.clone().expect("a notice");
    assert_eq!(
        notice,
        "The settings file has 2 errors; the first: config.toml:3:1: font.size_px 999 is out of range"
    );
    // The banner lists both.
    open(&mut app);
    let out = app.show_dialog(big(), 4, Vec::new());
    text(
        &out,
        "config.toml has 2 errors; a change elsewhere in the file still saves, a change to a table or setting listed here is refused:",
    );
    text(&out, "config.toml:3:1: font.size_px 999 is out of range");
    text(&out, "config.toml:9:1: window.opacity 7 is out of range");
    // A reload with none clears it.
    let same = app.settings.clone();
    feed.send(FileRead::Reload(Loaded::new(same, Vec::new())))
        .expect("the app holds the receiver");
    app.reload_settings();
    assert_eq!(app.config_errors, Vec::<String>::new());
    let out = app.show_dialog(big(), 2, Vec::new());
    assert!(!texts(&out).iter().any(|(t, _)| t.contains("out of range")));
}

#[test]
fn a_refused_save_says_why_beside_the_banner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = "[font]\nsize_px = 999\n";
    let (mut app, path) = saving_app(dir.path(), Some(bad));
    // The banner holds the very error the refused Save returns.
    let e = jetty_config::edit_text(
        &path,
        bad,
        &[jetty_config::entry("font.family")
            .expect("entry")
            .edit(&SettingValue::Str("X".into()))],
    )
    .expect_err("refused")
    .to_string();
    app.config_errors = vec![e.clone()];
    set(&mut app, "font.family", SettingValue::Str("X".into()));
    click_button(&mut app, "Save");
    let got = error_after_save(&mut app);
    assert!(got.contains("font.size_px"), "{got}");
    let out = app.show_dialog(big(), 2, Vec::new());
    text(&out, "Not saved:");
}

#[test]
fn the_sidebar_stops_a_gap_short_of_the_page() {
    let mut app = ClientApp::for_test();
    open(&mut app);
    let out = app.show_dialog(big(), 4, Vec::new());
    let pane = pane_left(&app);
    let right = shapes(&out)
        .into_iter()
        .filter_map(|s| match s {
            Shape::Rect(r) => Some(r.rect),
            _ => None,
        })
        .filter(|r| r.right() <= pane + 2.0 && r.width() > 100.0)
        .map(|r| r.right())
        .fold(f32::MIN, f32::max);
    assert!(right > f32::MIN, "the search box is drawn");
    assert!(
        right <= pane - SIDEBAR_GAP + 2.0,
        "sidebar right {right} vs page {pane}"
    );
}

#[test]
fn a_file_invalid_at_start_shows_the_banner() {
    let mut app = ClientApp::for_test();
    app.take_startup_errors(vec!["config.toml:3:1: expected a value".into()]);
    open(&mut app);
    let out = app.show_dialog(big(), 4, Vec::new());
    text(
        &out,
        "config.toml has an error; a change elsewhere in the file still saves, a change to a table or setting listed here is refused:",
    );
    let (_, banner) = text(&out, "config.toml:3:1: expected a value");
    assert!(
        banner.left() > pane_left(&app),
        "above the pages: {banner:?}"
    );
}

#[test]
fn open_config_sends_a_new_tab_launch() {
    let mut app = ClientApp::for_test();
    app.set_conn_state(crate::ConnState::Ready);
    app.settings_path = std::path::PathBuf::from("/x/config.toml");
    open(&mut app);
    app.take_sent();
    click_button(&mut app, "Open config.toml");
    let launches: Vec<_> = app
        .take_sent()
        .into_iter()
        .filter(|m| matches!(m, ClientMsg::Launch { .. }))
        .collect();
    assert_eq!(launches.len(), 1, "{launches:?}");
    let ClientMsg::Launch { spec, place } = &launches[0] else {
        unreachable!()
    };
    assert_eq!(*place, jetty_protocol::LaunchPlace::NewTab);
    assert_eq!(
        *spec,
        crate::settings_dialog::open_config::open_config_launch(std::path::Path::new(
            "/x/config.toml"
        ))
    );
    assert!(
        matches!(app.dialog.as_ref(), Some(Dialog::Settings(_))),
        "stays open"
    );
}

#[test]
fn open_config_with_no_live_connection_shows_a_notice() {
    // `for_test` has no connection: the launch would be dropped.
    let mut app = ClientApp::for_test();
    open(&mut app);
    click_button(&mut app, "Open config.toml");
    let notice = app.notice.as_ref().map(|(text, _)| text.as_str());
    assert_eq!(notice, Some(NOT_CONNECTED_FOR_CONFIG));
    assert!(
        matches!(app.dialog.as_ref(), Some(Dialog::Settings(_))),
        "stays open"
    );
}

/// How many banner lines are config errors, and the "and N more" line if any.
fn banner_lines(n: usize) -> (usize, Vec<String>) {
    let mut app = ClientApp::for_test();
    app.config_errors = (1..=n)
        .map(|i| format!("config.toml:{i}:1: error number {i}"))
        .collect();
    open(&mut app);
    let out = app.show_dialog(big(), 4, Vec::new());
    let all = texts(&out);
    let listed = all
        .iter()
        .filter(|(t, _)| t.starts_with("config.toml:") && t.contains("error number"))
        .count();
    let more = all
        .iter()
        .filter(|(t, _)| t.starts_with("and ") && t.ends_with(" more"))
        .map(|(t, _)| t.clone())
        .collect();
    (listed, more)
}

#[test]
fn the_banner_shows_ten_errors_then_a_count() {
    let (listed, more) = banner_lines(12);
    assert_eq!((listed, more), (10, vec!["and 2 more".to_owned()]));
}

#[test]
fn the_banner_with_ten_errors_has_no_count_line() {
    let (listed, more) = banner_lines(10);
    assert_eq!((listed, more), (10, Vec::new()));
}
