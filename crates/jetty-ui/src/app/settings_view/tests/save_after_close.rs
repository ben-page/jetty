//! A Save whose reply comes after the settings dialog that saved has gone:
//! closed unsaved, dropped by a reconnect, or followed by a newer dialog.

use egui::Key;
use jetty_config::ConfigError;

use super::*;

/// Answers the "Discard changes?" prompt the dialog is showing.
fn discard(app: &mut ClientApp) {
    assert!(the_dialog(app).confirm_discard, "the prompt is up");
    click_button(app, "Discard");
    assert!(!app.dialog.is_open(), "Discard closes the dialog");
}

/// Cancel, then Discard on the prompt that asks first.
fn cancel(app: &mut ClientApp) {
    click_button(app, "Cancel");
    discard(app);
}

/// Escape, then Discard on the prompt that asks first.
fn escape(app: &mut ClientApp) {
    app.show_dialog(big(), 4, press(Key::Escape));
    discard(app);
}

/// The notice the window shows, if any.
fn notice_text(app: &ClientApp) -> Option<String> {
    app.notice.as_ref().map(|(n, _)| n.clone())
}

/// A write error, as the writer would report one.
fn write_error() -> ConfigError {
    ConfigError::Invalid {
        path: PathBuf::from("/x/config.toml"),
        message: "no space left".into(),
    }
}

#[test]
fn a_save_reply_after_the_dialog_closed_still_applies() {
    // Each way the dialog that saved goes before the writer's reply comes.
    let closers: [(&str, Closer); 4] = [
        ("Cancel", cancel),
        ("Escape", escape),
        ("a reconnect", |a| a.reset(crossbeam_channel::unbounded().1)),
        ("a second dialog", |a| {
            cancel(a);
            open(a);
            // An edit of the newer dialog's own, which previews.
            set(a, "colors.scheme", SettingValue::Str("gruvbox-dark".into()));
            a.preview_settings();
            // Its Save waits for the earlier one's reply: one is held at a
            // time.
            click_button(a, "Save");
            assert!(!the_dialog(a).saving, "Save is disabled meanwhile");
        }),
    ];
    let new_terminal = entry("new_terminal").expect("entry");
    let window_mode = entry("workspaces.window_mode").expect("entry");
    // Settings that do not preview: only the reply brings them in.
    assert!(!new_terminal.previews && !window_mode.previews);
    for (name, close) in closers {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, path) = saving_app(dir.path(), None);
        app.set_conn_state(crate::ConnState::Ready);
        let mode = other_window_mode(&app.settings);
        set(&mut app, "new_terminal", SettingValue::Str("window".into()));
        set(
            &mut app,
            "workspaces.window_mode",
            SettingValue::Str(mode.into()),
        );
        app.preview_settings();
        // Save as its button does, with no frame after it that could take
        // the reply before the dialog goes.
        app.save_settings();
        let held = hold_reply(&mut app);
        close(&mut app);
        settings_frame(&mut app);
        assert_ne!(
            new_terminal.read(&app.settings),
            SettingValue::Str("window".into()),
            "{name}: not applied before the reply"
        );
        app.take_sent();
        release(&held);
        settings_frame(&mut app);
        settings_frame(&mut app);
        let file = jetty_config::load(&path).expect("the file reads");
        assert_eq!(
            new_terminal.read(&app.settings),
            SettingValue::Str("window".into()),
            "{name}: the saved value applies"
        );
        assert_eq!(
            window_mode.read(&app.settings),
            SettingValue::Str(mode.into()),
            "{name}"
        );
        assert!(app.pending_save.is_none(), "{name}: the reply is taken");
        // Applied once: one SetPrefs, with the saved prefs.
        let prefs: Vec<_> = app
            .take_sent()
            .into_iter()
            .filter(|m| matches!(m, ClientMsg::SetPrefs(_)))
            .collect();
        assert_eq!(prefs, [ClientMsg::SetPrefs(prefs_of(&file))], "{name}");
        if name == "a second dialog" {
            // The newer dialog stays open, over the saved file, with its
            // own edit still previewing.
            let d = the_dialog(&mut app);
            assert_eq!(d.draft.base(), &file, "{name}: rebased");
            assert!(d.draft.is_dirty(), "{name}: keeps its edit");
            assert_eq!(app.settings.colors.name(), "gruvbox-dark", "{name}");
            // Closing it unsaved puts back the saved file, not the older
            // settings it opened over.
            cancel(&mut app);
        } else {
            assert!(!app.dialog.is_open(), "{name}");
        }
        assert_eq!(app.settings, file, "{name}: the window shows the file");
    }
}

#[test]
fn a_failed_save_after_the_dialog_closed_is_not_silent() {
    // A write that fails, from a real writer over a file that does not
    // parse.
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut app, _) = saving_app(dir.path(), Some("[font\n"));
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    app.save_settings();
    let held = hold_reply(&mut app);
    cancel(&mut app);
    assert_eq!(notice_text(&app), None);
    release(&held);
    settings_frame(&mut app);
    let notice = notice_text(&app).expect("a notice");
    assert!(
        notice.starts_with("Settings not saved: ") && notice.contains("config.toml:"),
        "{notice}"
    );
    assert!(app.pending_save.is_none());

    // A writer that stopped before it answered.
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    let tx = pending_save(&mut app);
    cancel(&mut app);
    drop(tx);
    settings_frame(&mut app);
    assert_eq!(notice_text(&app).as_deref(), Some(super::WRITER_STOPPED));
    assert!(app.pending_save.is_none());

    // Written, but the file read back does not parse: shown as a reload's
    // error is, notice and banner.
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    let tx = pending_save(&mut app);
    cancel(&mut app);
    let text = write_error().to_string();
    tx.send(Ok(Err(write_error()))).expect("send");
    settings_frame(&mut app);
    assert_eq!(app.config_error.as_deref(), Some(text.as_str()));
    assert_eq!(
        notice_text(&app),
        Some(super::super::super::notice::settings_not_applied(&text))
    );

    // With a newer dialog open, the failure is the window's notice: the
    // newer dialog did not save, so it shows no error of its own.
    let mut app = ClientApp::for_test();
    open(&mut app);
    set(&mut app, "new_terminal", SettingValue::Str("window".into()));
    let tx = pending_save(&mut app);
    cancel(&mut app);
    open(&mut app);
    tx.send(Err(write_error())).expect("send");
    settings_frame(&mut app);
    assert_eq!(
        notice_text(&app),
        Some(format!("Settings not saved: {}", write_error()))
    );
    assert!(app.dialog.is_open(), "the newer dialog stays");
    assert_eq!(the_dialog(&mut app).error, None);
    assert!(app.pending_save.is_none());
}
