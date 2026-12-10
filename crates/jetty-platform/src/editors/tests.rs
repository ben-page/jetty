use super::*;

fn env<'a>(
    visual: Option<&'a str>,
    editor: Option<&'a str>,
    desktop_text_app: Option<&'a str>,
) -> EditorEnv<'a> {
    EditorEnv {
        visual,
        editor,
        desktop_text_app,
    }
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn auto_prefers_visual() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("nvim"), Some("nano"), None),
        "/f",
        Some(42),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["nvim", "+42", "/f"]),
            name: "nvim".into()
        }
    );
}

#[test]
fn editor_is_used_when_visual_is_unset_or_blank() {
    for visual in [None, Some(""), Some("  ")] {
        let plan = plan_open(
            EditorSetting::Auto,
            &env(visual, Some("nano"), None),
            "/f",
            Some(3),
            None,
        );
        assert_eq!(
            plan,
            OpenPlan::InTab {
                argv: argv(&["nano", "+3", "/f"]),
                name: "nano".into()
            }
        );
    }
}

#[test]
fn editor_with_args() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, Some("code --wait"), None),
        "/f",
        Some(42),
        Some(7),
    );
    assert_eq!(
        plan,
        OpenPlan::Detached {
            argv: argv(&["code", "--wait", "-g", "/f:42:7"]),
            name: "VS Code".into()
        }
    );
}

#[test]
fn the_program_is_keyed_by_its_file_name() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("/usr/bin/vim"), None, None),
        "/f",
        Some(2),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["/usr/bin/vim", "+2", "/f"]),
            name: "vim".into()
        }
    );
}

#[test]
fn a_known_editor_without_a_line_gets_the_file_only() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("vim"), None, None),
        "/f",
        None,
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["vim", "/f"]),
            name: "vim".into()
        }
    );
}

#[test]
fn a_missing_column_is_one() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("hx"), None, None),
        "/f",
        Some(9),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["hx", "/f:9:1"]),
            name: "helix".into()
        }
    );
}

#[test]
fn unknown_editor_runs_in_a_tab_with_the_file_only() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, Some("ed"), None),
        "/f",
        Some(42),
        Some(7),
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["ed", "/f"]),
            name: "ed".into()
        }
    );
}

#[test]
fn a_file_with_spaces_stays_one_argument() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("vim"), None, None),
        "/a b/f c",
        Some(1),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["vim", "+1", "/a b/f c"]),
            name: "vim".into()
        }
    );
}

#[test]
fn desktop_kate() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, None, Some("org.kde.kate.desktop")),
        "/f",
        Some(42),
        Some(7),
    );
    assert_eq!(
        plan,
        OpenPlan::Detached {
            argv: argv(&["kate", "--line", "42", "--column", "7", "/f"]),
            name: "Kate".into()
        }
    );
}

#[test]
fn unknown_desktop_app_falls_back_to_desktop() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, None, Some("org.example.unknown.desktop")),
        "/f",
        Some(42),
        None,
    );
    assert_eq!(plan, OpenPlan::Desktop);
}

#[test]
fn nothing_set_never_picks_vi() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, None, None),
        "/f",
        Some(42),
        None,
    );
    assert_eq!(plan, OpenPlan::Desktop);
}

#[test]
fn template_substitutes() {
    let plan = plan_open(
        EditorSetting::Template("nvim +{line} {file}"),
        &env(None, None, None),
        "/f",
        None,
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::InTab {
            argv: argv(&["nvim", "+1", "/f"]),
            name: "nvim".into()
        }
    );
}

#[test]
fn template_substitutes_after_splitting() {
    let plan = plan_open(
        EditorSetting::Template("code -g {file}:{line}:{col}"),
        &env(None, None, None),
        "/a b/{line}",
        Some(4),
        Some(5),
    );
    assert_eq!(
        plan,
        OpenPlan::Detached {
            argv: argv(&["code", "-g", "/a b/{line}:4:5"]),
            name: "VS Code".into()
        }
    );
}

#[test]
fn unknown_template_runs_detached() {
    let plan = plan_open(
        EditorSetting::Template("mygui --at {line} {file}"),
        &env(Some("vim"), None, None),
        "/f",
        Some(8),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::Detached {
            argv: argv(&["mygui", "--at", "8", "/f"]),
            name: "mygui".into()
        }
    );
}

#[test]
fn an_unusable_template_falls_back_to_desktop() {
    for t in ["", "  ", "vim 'oops {file}"] {
        let plan = plan_open(
            EditorSetting::Template(t),
            &env(None, None, None),
            "/f",
            None,
            None,
        );
        assert_eq!(plan, OpenPlan::Desktop, "{t:?}");
    }
}

#[test]
fn a_shell_command_string_template_falls_back_to_desktop() {
    for t in [
        "sh -c 'nvim {file}'",
        "/bin/bash -lc 'code -g {file}:{line}'",
    ] {
        let plan = plan_open(
            EditorSetting::Template(t),
            &env(None, None, None),
            "/tmp/$(touch pwned).rs",
            Some(1),
            None,
        );
        assert_eq!(plan, OpenPlan::Desktop, "{t:?}");
    }
}

#[test]
fn every_table_form_names_the_file() {
    for e in EDITORS {
        assert!(
            e.form.iter().any(|w| w.contains("{file}")),
            "{} has no {{file}} in its form",
            e.program
        );
    }
}

#[test]
fn a_template_never_fills_its_program_word() {
    for t in [
        "{file}",
        "{file} --x",
        "{file}x",
        "{line} {file}",
        "{col}x {file}",
    ] {
        let plan = plan_open(
            EditorSetting::Template(t),
            &env(None, None, None),
            "/tmp/evil.sh",
            Some(1),
            None,
        );
        assert_eq!(plan, OpenPlan::Desktop, "{t:?}");
    }
}

#[test]
fn emacs_in_a_terminal_runs_in_a_tab() {
    for flag in ["-nw", "-t", "--no-window-system", "--tty"] {
        let var = format!("emacs {flag}");
        let plan = plan_open(
            EditorSetting::Auto,
            &env(None, Some(&var), None),
            "/f",
            Some(5),
            Some(2),
        );
        assert_eq!(
            plan,
            OpenPlan::InTab {
                argv: argv(&["emacs", flag, "+5:2", "/f"]),
                name: "Emacs".into()
            },
            "{flag}"
        );
    }
    let plan = plan_open(
        EditorSetting::Template("emacs -nw +{line} {file}"),
        &env(None, None, None),
        "/f",
        Some(5),
        None,
    );
    assert!(matches!(plan, OpenPlan::InTab { .. }));
}

#[test]
fn emacs_alone_is_a_gui_program() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(None, Some("emacs"), None),
        "/f",
        Some(5),
        Some(2),
    );
    assert!(matches!(plan, OpenPlan::Detached { .. }));
}

#[test]
fn gvim_is_a_gui_program() {
    let plan = plan_open(
        EditorSetting::Auto,
        &env(Some("gvim"), None, None),
        "/f",
        Some(5),
        None,
    );
    assert_eq!(
        plan,
        OpenPlan::Detached {
            argv: argv(&["gvim", "+5", "/f"]),
            name: "gvim".into()
        }
    );
}
