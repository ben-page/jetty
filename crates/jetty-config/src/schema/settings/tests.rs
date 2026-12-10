use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::*;
use crate::ConfigError;
use crate::ProfileCwd;
use crate::io::{load, load_strict};
use crate::schema::profiles::{MAX_PROFILE_ARGS, MAX_PROFILE_ENV, MAX_PROFILE_TEXT, Profile};
use crate::schema::schemes;

fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
    let p = dir.path().join("config.toml");
    std::fs::write(&p, text).unwrap();
    p
}

/// `value`'s file spelling, after writing it as `key = "<spelling>"` and
/// checking the loader reads it back (through `field`) as `value`.
fn read_back<T: Serialize + PartialEq + fmt::Debug + Copy>(
    dir: &tempfile::TempDir,
    key: &str,
    value: T,
    field: impl Fn(&Settings) -> T,
) -> String {
    let spelled = spelling(value);
    let p = write(dir, &format!("{key} = \"{spelled}\"\n"));
    assert_eq!(
        field(&load_strict(&p).unwrap()),
        value,
        "{key} = {spelled:?}"
    );
    spelled
}

#[test]
fn missing_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let s = load_strict(&dir.path().join("nope.toml")).unwrap();
    assert_eq!(s, Settings::default());
    assert_eq!(s.scrollback_lines, 10_000);
    assert_eq!(s.emoji_font, "Noto Color Emoji");
    assert_eq!(s.font.size_px, 14.0);
    assert_eq!(s.tabs.style, TabStyle::Wrap);
}

#[test]
fn keyboard_settings_default_and_parse() {
    let dir = tempfile::tempdir().unwrap();
    let d = load_strict(&dir.path().join("none.toml")).unwrap().keyboard;
    assert!(d.kitty_protocol && d.ime);
    let p = write(&dir, "[keyboard]\nkitty_protocol = false\nime = false\n");
    let k = load_strict(&p).unwrap().keyboard;
    assert!(!k.kitty_protocol && !k.ime);
    let p = write(&dir, "[keyboard]\nbogus = true\n");
    assert!(load_strict(&p).is_err());
}

#[test]
fn tab_position_parses_and_rejects_left() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        load_strict(&dir.path().join("none.toml"))
            .unwrap()
            .tabs
            .position,
        TabPosition::Top
    );
    let p = write(&dir, "[tabs]\nposition = \"bottom\"\n");
    assert_eq!(load_strict(&p).unwrap().tabs.position, TabPosition::Bottom);
    let p = write(&dir, "[tabs]\nposition = \"left\"\n");
    assert!(load_strict(&p).is_err());
}

#[test]
fn opacity_range() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        (load_strict(&dir.path().join("none.toml"))
            .unwrap()
            .window
            .opacity
            - 1.0)
            .abs()
            < 1e-6
    );
    for ok in ["0.1", "0.85", "1.0"] {
        let p = write(&dir, &format!("[window]\nopacity = {ok}\n"));
        assert!(load_strict(&p).is_ok(), "{ok} should parse");
    }
    for bad in ["0.05", "1.5", "nan", "-1.0"] {
        let p = write(&dir, &format!("[window]\nopacity = {bad}\n"));
        assert!(load_strict(&p).is_err(), "{bad} should be rejected");
    }
    let p = write(&dir, "[window]\nbogus = 1\n");
    assert!(load_strict(&p).is_err());
}

#[test]
fn cursor_style_parses() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        load_strict(&dir.path().join("none.toml"))
            .unwrap()
            .cursor
            .style,
        CursorStyle::Block
    );
    for (text, want) in [
        ("block", CursorStyle::Block),
        ("beam", CursorStyle::Beam),
        ("underline", CursorStyle::Underline),
    ] {
        let p = write(&dir, &format!("[cursor]\nstyle = \"{text}\"\n"));
        assert_eq!(load_strict(&p).unwrap().cursor.style, want);
        assert_eq!(
            read_back(&dir, "[cursor]\nstyle", want, |s| s.cursor.style),
            text
        );
    }
    let p = write(&dir, "[cursor]\nstyle = \"blink\"\n");
    assert!(load_strict(&p).is_err(), "blinking is not offered");
}

#[test]
fn partial_file_merges_with_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "scrollback_lines = 500\n[font]\nsize_px = 18.0\n[tabs]\nstyle = \"scroll\"\n[colors]\nscheme = \"gruvbox-dark\"\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(s.scrollback_lines, 500);
    assert_eq!(s.font.size_px, 18.0);
    assert_eq!(s.font.family, None);
    assert_eq!(s.tabs.style, TabStyle::Scroll);
    assert_eq!(s.colors.name(), "gruvbox-dark");
    assert_eq!(s.emoji_font, "Noto Color Emoji");
}

#[test]
fn unknown_key_is_error_with_location() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "scrollback_lines = 5\n\nscrolback = 3\n");
    match load_strict(&p).unwrap_err() {
        ConfigError::Parse {
            path, line, col, ..
        } => {
            assert_eq!(path, p);
            assert_eq!((line, col), (3, 1));
        }
        e => panic!("unexpected {e:?}"),
    }
}

#[test]
fn bad_values_rejected() {
    let dir = tempfile::tempdir().unwrap();
    for text in [
        "[font]\nsize_px = 3.0\n",
        "[font]\nsize_px = 201.0\n",
        "scrollback_lines = 1000001\n",
        "[keys]\nnew_tab = \"ctrl+t\"\n",
        "[keys]\nbogus = \"ctrl+shift+t\"\n",
        "shell = []\n",
        "[cursor]\nstyle = \"blink\"\n",
        "[cursor]\nstyle = \"Block\"\n",
        "[cursor]\nstyle = 1\n",
        "[cursor]\nblinking = true\n",
        "new_terminal = \"pane\"\n",
        "[workspaces]\nwindow_mode = \"tabs\"\n",
        "[workspaces]\nauto = true\n",
    ] {
        let p = write(&dir, text);
        assert!(load_strict(&p).is_err(), "should reject {text:?}");
    }
}

#[test]
fn named_scheme_selects_its_colors() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
    let s = load_strict(&p).unwrap();
    assert_eq!(s.colors.background, Rgb(0x28, 0x28, 0x28));
    assert_eq!(s.colors, schemes::scheme("gruvbox-dark").unwrap());
}

#[test]
fn scheme_name_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[colors]\nscheme = \"gruvbox-dark\"\n");
    assert_eq!(load_strict(&p).unwrap().colors.name(), "gruvbox-dark");
    let p = write(&dir, "");
    assert_eq!(load_strict(&p).unwrap().colors.name(), "crisp-dark");
}

#[test]
fn each_removed_colour_key_names_itself() {
    let dir = tempfile::tempdir().unwrap();
    let pal = vec!["\"#000000\""; 16].join(", ");
    for (key, value) in [
        ("foreground", "\"#000000\"".to_string()),
        ("background", "\"#000000\"".to_string()),
        ("cursor", "\"#000000\"".to_string()),
        ("selection", "\"#000000\"".to_string()),
        ("palette", format!("[{pal}]")),
    ] {
        let p = write(
            &dir,
            &format!("[colors]\nscheme = \"gruvbox-dark\"\n{key} = {value}\n"),
        );
        let msg = load_strict(&p).unwrap_err().to_string();
        let want =
            format!("colors.{key} was removed: colour overrides are gone; choose a `scheme`");
        assert!(msg.contains(&want), "{msg:?} lacks {want:?}");
    }
}

#[test]
fn unknown_scheme_lists_the_names() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[colors]\nscheme = \"nope\"\n");
    let msg = load_strict(&p).unwrap_err().to_string();
    for name in schemes::SCHEME_NAMES {
        assert!(msg.contains(name), "{msg:?} lacks {name}");
    }
}

#[test]
fn default_is_crisp_dark() {
    let d = Settings::default().colors;
    assert_eq!(d, schemes::scheme("crisp-dark").unwrap());
    // The documented look, so a change to the default is noticed.
    assert_eq!(d.foreground, Rgb(0xda, 0xda, 0xda));
    assert_eq!(d.background, Rgb(0x1b, 0x1c, 0x1f));
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[colors]\nscheme = \"crisp-dark\"\n");
    assert_eq!(load_strict(&p).unwrap().colors, ColorScheme::default());
}

#[test]
fn unknown_key_in_colors_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[colors]\nscheme = \"gruvbox-dark\"\nforegrund = \"#000000\"\n",
    );
    assert!(matches!(load_strict(&p), Err(ConfigError::Parse { .. })));
}

fn profile_names(s: &Settings) -> Vec<&str> {
    s.profiles.iter().map(|p| p.name.as_str()).collect()
}

#[test]
fn defaults_have_shell_and_claude_code_here() {
    let s = Settings::default();
    assert_eq!(profile_names(&s), ["Shell", "Claude Code here"]);
    assert_eq!(s.profiles[0].command, None);
    assert_eq!(s.profiles[0].cwd, ProfileCwd::Current);
    assert_eq!(s.profiles[1].command, Some(vec!["claude".to_owned()]));
    assert_eq!(s.profiles[1].agent.as_deref(), Some("claude-code"));
    assert_eq!(s.default_profile_index(), 0);
    assert!(s.shell_integration.enabled);
}

#[test]
fn user_profiles_replace_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[[profiles]]\nname = \"Logs\"\ncommand = [\"tail\", \"-f\", \"/var/log/x\"]\ncwd = \"~/logs\"\nenv = { A = \"1\" }\nshortcut = \"ctrl+shift+l\"\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(s.profiles.len(), 1);
    let l = &s.profiles[0];
    assert_eq!(l.name, "Logs");
    assert_eq!(l.command.as_deref().map(<[String]>::len), Some(3));
    assert_eq!(l.cwd, ProfileCwd::Fixed("~/logs".to_owned()));
    assert_eq!(l.env.get("A").map(String::as_str), Some("1"));
    assert_eq!(l.shortcut.as_deref(), Some("ctrl+shift+l"));
}

#[test]
fn default_profile_selects_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "default_profile = \"Claude Code here\"\n");
    assert_eq!(load_strict(&p).unwrap().default_profile_index(), 1);
}

#[test]
fn a_profile_says_what_its_splits_start() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[[profiles]]\nname = \"A\"\n\
         [[profiles]]\nname = \"B\"\ncommand = [\"ssh\", \"h\"]\nsplit = \"duplicate\"\n\
         [[profiles]]\nname = \"C\"\nsplit = \"default\"\n",
    );
    let s = load_strict(&p).unwrap();
    let split: Vec<_> = s.profiles.iter().map(|p| p.split).collect();
    assert_eq!(
        split,
        [
            None,
            Some(crate::ProfileSplit::Duplicate),
            Some(crate::ProfileSplit::Default)
        ]
    );
    assert!(crate::default_profiles().iter().all(|p| p.split.is_none()));
}

#[test]
fn profile_validation_rejects() {
    let dir = tempfile::tempdir().unwrap();
    let long = "x".repeat(65);
    for (text, needle) in [
        (
            "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"A\"\n".to_owned(),
            "duplicate",
        ),
        ("[[profiles]]\nname = \"\"\n".to_owned(), "name"),
        (format!("[[profiles]]\nname = \"{long}\"\n"), "name"),
        ("[[profiles]]\nname = \"A\"\ncommand = []\n".to_owned(), "command"),
        ("[[profiles]]\nname = \"A\"\ncwd = \"relative/dir\"\n".to_owned(), "cwd"),
        ("[[profiles]]\nname = \"A\"\nenv = { \"A=B\" = \"1\" }\n".to_owned(), "env"),
        ("[[profiles]]\nname = \"A\"\nenv = { \"\" = \"1\" }\n".to_owned(), "env"),
        ("[[profiles]]\nname = \"A\"\nicon = \"abcde\"\n".to_owned(), "icon"),
        (
            "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+l\"\n".to_owned(),
            "reserved",
        ),
        (
            "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n".to_owned(),
            "new_tab",
        ),
        (
            "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+l\"\n[[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+l\"\n".to_owned(),
            "same shortcut",
        ),
        ("default_profile = \"Nope\"\n".to_owned(), "default_profile"),
        ("[[profiles]]\nname = \"A\"\nagent = \"Bad Id!\"\n".to_owned(), "agent"),
        ("[[profiles]]\nname = \"A\"\nsplit = \"both\"\n".to_owned(), "duplicate"),
        (
            "[[profiles]]\nname = \"A\"\nagent = \"claude-code\"\nsplit = \"duplicate\"\n"
                .to_owned(),
            "second agent",
        ),
        ("profiles = []\n".to_owned(), "at least one"),
        ("[[profiles]]\nname = \"A\"\nbogus = 1\n".to_owned(), "bogus"),
    ] {
        let p = write(&dir, &text);
        let err = load_strict(&p).expect_err(&format!("should reject {text:?}")).to_string();
        assert!(err.contains(needle), "{text:?}: {err:?} should mention {needle:?}");
    }
}

/// A `[[profiles]]` entry named "A" with `body` after its name.
fn profile_a(body: &str) -> String {
    format!("[[profiles]]\nname = \"A\"\n{body}")
}

/// TOML for a list of `n` copies of `item`.
fn toml_list(item: &str, n: usize) -> String {
    format!("[{}]", vec![format!("\"{item}\""); n].join(", "))
}

/// TOML for an inline table of `n` env pairs `Kn = value`.
fn toml_env(n: usize, value: &str) -> String {
    let pairs: Vec<String> = (0..n).map(|i| format!("K{i} = \"{value}\"")).collect();
    format!("{{ {} }}", pairs.join(", "))
}

#[test]
fn profile_validation_enforces_the_launch_caps() {
    // A profile the server's handshake would refuse must never load: the
    // default profile rides on every window's Attach.
    let dir = tempfile::tempdir().unwrap();
    let x = |n: usize| "x".repeat(n);
    let over = MAX_PROFILE_TEXT + 1;
    for (body, needle) in [
        (
            format!("command = {}\n", toml_list("a", MAX_PROFILE_ARGS + 1)),
            "arguments",
        ),
        (format!("command = [\"{}\"]\n", x(over)), "argument"),
        (format!("cwd = \"/{}\"\n", x(MAX_PROFILE_TEXT)), "cwd"),
        (
            format!("env = {}\n", toml_env(MAX_PROFILE_ENV + 1, "1")),
            "env",
        ),
        (format!("env = {{ {} = \"1\" }}\n", x(over)), "env"),
        (format!("env = {}\n", toml_env(1, &x(over))), "env"),
        ("command = [\"a\\u0000b\"]\n".to_owned(), "NUL"),
        ("cwd = \"/a\\u0000b\"\n".to_owned(), "NUL"),
        ("env = { \"A\\u0000\" = \"1\" }\n".to_owned(), "NUL"),
        ("env = { A = \"1\\u0000\" }\n".to_owned(), "NUL"),
        ("icon = \"\\u0000\"\n".to_owned(), "NUL"),
    ] {
        let text = profile_a(&body);
        let p = write(&dir, &text);
        let err = load_strict(&p)
            .expect_err(&format!("should reject {body:.80?}"))
            .to_string();
        assert!(
            err.contains("profile \"A\""),
            "{body:.80?}: {err:.200?} names the profile"
        );
        assert!(
            err.contains(needle),
            "{body:.80?}: {err:.200?} should mention {needle:?}"
        );
    }
    let p = write(&dir, "[[profiles]]\nname = \"A\\u0000\"\n");
    let err = load_strict(&p).expect_err("NUL in a name").to_string();
    assert!(err.contains("NUL"), "{err}");

    // At the limits it loads.
    let at = profile_a(&format!(
        "command = {}\nenv = {}\ncwd = \"/{}\"\n",
        toml_list(&x(MAX_PROFILE_TEXT), MAX_PROFILE_ARGS),
        toml_env(MAX_PROFILE_ENV, &x(MAX_PROFILE_TEXT)),
        x(MAX_PROFILE_TEXT - 1),
    ));
    load_strict(&write(&dir, &at)).expect("a profile at every limit loads");
}

#[test]
fn profile_bindings_resolve_chords_to_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+l\"\n",
    );
    let s = load_strict(&p).unwrap();
    let actions = crate::bindings(&s.keys).unwrap();
    let chord = |c: &str| crate::parse_chord(c).unwrap();
    // B's own shortcut replaces its place's; A keeps Ctrl+Shift+1.
    assert_eq!(
        crate::profile_bindings(&s.profiles, &actions).unwrap(),
        vec![(chord("ctrl+shift+l"), 1), (chord("ctrl+shift+1"), 0)]
    );
}

/// The Nth of the first nine profiles opens with Ctrl+Shift+N, unless
/// it has its own shortcut or the chord is taken.
#[test]
fn profiles_open_with_ctrl_shift_digit_by_place() {
    let chord = |c: &str| crate::parse_chord(c).unwrap();
    let s = Settings::default();
    let actions = crate::bindings(&s.keys).unwrap();
    assert_eq!(
        crate::profile_bindings(&s.profiles, &actions).unwrap(),
        vec![(chord("ctrl+shift+1"), 0), (chord("ctrl+shift+2"), 1)]
    );

    let dir = tempfile::tempdir().unwrap();
    let names = (1..=10)
        .map(|i| format!("[[profiles]]\nname = \"P{i}\"\n"))
        .collect::<Vec<_>>()
        .concat();
    let ten = load_strict(&write(&dir, &names)).unwrap();
    let got = crate::profile_bindings(&ten.profiles, &actions).unwrap();
    let want: Vec<_> = (0..9)
        .map(|i| (chord(&format!("ctrl+shift+{}", i + 1)), i))
        .collect();
    assert_eq!(got, want, "only the first nine");

    // Another profile's own shortcut, or an action, takes the chord
    // from the profile in that place; the file still loads.
    let taken = write(
        &dir,
        "[keys]\nnew_tab = \"ctrl+shift+2\"\n\
         [[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"B\"\n\
         [[profiles]]\nname = \"C\"\nshortcut = \"ctrl+shift+1\"\n",
    );
    let s = load_strict(&taken).unwrap();
    let actions = crate::bindings(&s.keys).unwrap();
    assert_eq!(
        crate::profile_bindings(&s.profiles, &actions).unwrap(),
        vec![(chord("ctrl+shift+1"), 2)]
    );
}

#[test]
fn shortcut_clash_follows_overridden_actions() {
    let dir = tempfile::tempdir().unwrap();
    let ok = write(
        &dir,
        "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n",
    );
    assert!(load_strict(&ok).is_ok());
    let bad = write(
        &dir,
        "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n",
    );
    let err = load_strict(&bad).unwrap_err().to_string();
    assert!(err.contains("new_tab"), "{err}");
}

#[test]
fn shell_integration_can_be_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[shell_integration]\nenabled = false\n");
    assert!(!load_strict(&p).unwrap().shell_integration.enabled);
}

#[test]
fn menus_settings_default_and_parse() {
    let d = Settings::default();
    assert!(d.menus.alt_tap);
    assert!(!d.menus.alt_letters);
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[menus]\nalt_letters = true\n");
    let s = load_strict(&p).unwrap();
    assert!(s.menus.alt_letters);
    assert!(s.menus.alt_tap, "an unset key keeps its default");
    let p = write(&dir, "[menus]\nalt_tap = false\n");
    assert!(!load_strict(&p).unwrap().menus.alt_tap);
    let p = write(&dir, "[menus]\nalt_tapp = false\n");
    assert!(load_strict(&p).is_err(), "an unknown key is rejected");
}

#[test]
fn font_fallbacks_parse_and_validate() {
    assert_eq!(Settings::default().font.fallbacks, Vec::<String>::new());
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[font]\nfallbacks = [\"Noto Sans Mono CJK SC\", \"Symbols Nerd Font\"]\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(
        s.font.fallbacks,
        vec!["Noto Sans Mono CJK SC", "Symbols Nerd Font"]
    );
    // The limits themselves are accepted.
    let names = vec![format!("\"{}\"", "a".repeat(MAX_FONT_FALLBACK_BYTES)); MAX_FONT_FALLBACKS];
    let p = write(
        &dir,
        &format!("[font]\nfallbacks = [{}]\n", names.join(", ")),
    );
    assert_eq!(
        load_strict(&p).unwrap().font.fallbacks.len(),
        MAX_FONT_FALLBACKS
    );
}

#[test]
fn ligatures_default_off_and_parse() {
    assert!(!Settings::default().font.ligatures);
    assert!(!FontSettings::default().ligatures);
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[font]\nligatures = true\n");
    let s = load_strict(&p).unwrap();
    assert!(s.font.ligatures);
    assert_eq!(s.font.size_px, 14.0, "the other keys keep their defaults");
    let p = write(&dir, "[font]\nfamily = \"JetBrains Mono\"\n");
    assert!(!load_strict(&p).unwrap().font.ligatures, "unset stays off");
    let p = write(&dir, "[font]\nligatures = \"yes\"\n");
    assert!(load_strict(&p).is_err(), "not a bool");
    let p = write(&dir, "[font]\nligature = true\n");
    assert!(load_strict(&p).is_err(), "an unknown key is rejected");
}

#[test]
fn too_many_fallbacks_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let seventeen = vec!["\"DejaVu Sans Mono\""; 17].join(", ");
    for (text, needle) in [
        (format!("[font]\nfallbacks = [{seventeen}]\n"), "at most 16"),
        ("[font]\nfallbacks = [\"\"]\n".to_owned(), "empty"),
        (
            "[font]\nfallbacks = [\"Mono\\u0000Bold\"]\n".to_owned(),
            "NUL",
        ),
        (
            format!("[font]\nfallbacks = [\"{}\"]\n", "a".repeat(129)),
            "128 bytes",
        ),
    ] {
        let p = write(&dir, &text);
        match load_strict(&p) {
            Err(ConfigError::Invalid { message, .. }) => {
                assert!(message.contains(needle), "{message:?} lacks {needle:?}");
            }
            other => panic!("should reject {text:?}, got {other:?}"),
        }
    }
}

#[test]
fn font_names_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let max = MAX_FONT_FALLBACK_BYTES;
    let a = |n: usize| "a".repeat(n);
    // "é" is two bytes: the cap counts bytes, not characters.
    let e = |n: usize| "é".repeat(n);
    for key in ["[font]\nfamily", "emoji_font"] {
        for name in [a(max), e(max / 2)] {
            let p = write(&dir, &format!("{key} = \"{name}\"\n"));
            load_strict(&p)
                .unwrap_or_else(|err| panic!("{key} at {} bytes should load: {err}", name.len()));
        }
    }
    // Empty is the default font: it loads as the default, as the dialog sets it.
    let loaded =
        load_strict(&write(&dir, "[font]\nfamily = \"\"\n")).expect("an empty family loads");
    assert_eq!(loaded.font.family, None);
    assert_eq!(loaded, Settings::default());
    let loaded =
        load_strict(&write(&dir, "emoji_font = \"\"\n")).expect("an empty emoji_font loads");
    assert_eq!(loaded.emoji_font, DEFAULT_EMOJI_FONT);
    assert_eq!(loaded, Settings::default());
    for (text, key, needle) in [
        (
            format!("[font]\nfamily = \"{}\"\n", a(max + 1)),
            "font",
            "128 bytes",
        ),
        (
            format!("[font]\nfamily = \"{}a\"\n", e(max / 2)),
            "font",
            "128 bytes",
        ),
        (
            "[font]\nfamily = \"Mono\\u0000Bold\"\n".to_owned(),
            "font",
            "NUL",
        ),
        (
            format!("emoji_font = \"{}\"\n", a(max + 1)),
            "emoji_font",
            "128 bytes",
        ),
        (
            format!("emoji_font = \"{}a\"\n", e(max / 2)),
            "emoji_font",
            "128 bytes",
        ),
        (
            "emoji_font = \"Noto\\u0000\"\n".to_owned(),
            "emoji_font",
            "NUL",
        ),
    ] {
        let l = parse_over(&text, &Settings::default());
        assert_eq!(costs(&l), [Some(key)], "{text:.60?}: {:?}", l.errors);
        assert!(
            matches!(l.errors[0], ConfigError::Invalid { .. }),
            "{text:.60?}: {:?}",
            l.errors
        );
        let m = l.errors[0].to_string();
        assert!(m.contains(needle), "{text:.60?}: {m:.200} lacks {needle:?}");
        // The value's own place: line 2 for the family, line 1 for emoji_font.
        let line = if key == "font" { 2 } else { 1 };
        assert_eq!(place(&l.errors[0]).0, line, "{m:.200}");
        assert_eq!(l.settings, Settings::default(), "{text:.60?}");
    }
}

#[test]
fn shell_arguments_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let x = |n: usize| "x".repeat(n);
    // "é" is two bytes: the cap counts bytes, not characters.
    let e = |n: usize| "é".repeat(n);
    for text in [
        format!("shell = {}\n", toml_list("a", MAX_PROFILE_ARGS)),
        format!("shell = [\"zsh\", \"{}\"]\n", x(MAX_PROFILE_TEXT)),
        format!("shell = [\"zsh\", \"{}\"]\n", e(MAX_PROFILE_TEXT / 2)),
    ] {
        load_strict(&write(&dir, &text))
            .unwrap_or_else(|err| panic!("{text:.60?} should load: {err:.200}"));
    }
    // Each refused, at the list or at the argument, costing only `shell`.
    for (text, needle, col) in [
        (
            format!("shell = {}\n", toml_list("a", MAX_PROFILE_ARGS + 1)),
            "arguments",
            9,
        ),
        (
            format!("shell = [\"zsh\", \"{}\"]\n", x(MAX_PROFILE_TEXT + 1)),
            "bytes",
            17,
        ),
        (
            format!("shell = [\"zsh\", \"{}x\"]\n", e(MAX_PROFILE_TEXT / 2)),
            "bytes",
            17,
        ),
        ("shell = [\"zsh\", \"a\\u0000b\"]\n".to_owned(), "NUL", 17),
    ] {
        let l = parse_over(&text, &Settings::default());
        assert_eq!(
            costs(&l),
            [Some("shell")],
            "{text:.60?}: {:.200?}",
            l.errors
        );
        let m = l.errors[0].to_string();
        assert!(m.contains(needle), "{text:.60?}: {m:.200} lacks {needle:?}");
        assert_eq!(place(&l.errors[0]), (1, col), "{m:.200}");
        assert_eq!(l.settings.shell, None, "{text:.60?}");
    }
}

/// Every top-level key, each set to a valid value other than its default.
const EVERY_KEY: &str = "\
scrollback_lines = 500
emoji_font = \"Twemoji\"
shell = [\"/bin/zsh\"]
default_profile = \"B\"
new_terminal = \"window\"
[font]
size_px = 16.0
[colors]
scheme = \"gruvbox-dark\"
[tabs]
style = \"scroll\"
[cursor]
style = \"beam\"
[keyboard]
ime = false
[keys]
new_tab = \"ctrl+shift+k\"
[[profiles]]
name = \"A\"
[[profiles]]
name = \"B\"
[shell_integration]
enabled = false
[menus]
alt_letters = true
[window]
opacity = 0.5
[workspaces]
auto_per_repo = true
[status]
busy_min_secs = 5
[activity_panel]
width_px = 400.0
[overview]
rows = \"one-line\"
[notifications]
working = true
[tray]
enabled = false
[gpu]
power_preference = \"high\"
[selection]
word_chars = \"_\"
[panes]
unfocused_dim = 0.4
[links]
editor = \"nvim +{line} {file}\"
";

#[test]
fn every_top_level_key_loads_into_its_field() {
    let text = EVERY_KEY;
    let l = parse_over(text, &Settings::default());
    assert!(l.errors.is_empty(), "{:?}", l.errors);
    let d = Settings::default();
    // No `..`: a new field does not compile until it is set above, and a
    // key the loader has no arm for is "unknown" and keeps its default.
    let Settings {
        font,
        colors,
        tabs,
        cursor,
        keyboard,
        scrollback_lines,
        emoji_font,
        keys,
        shell,
        profiles,
        default_profile,
        shell_integration,
        menus,
        window,
        new_terminal,
        workspaces,
        status,
        activity_panel,
        overview,
        notifications,
        tray,
        gpu,
        selection,
        panes,
        links,
    } = &l.settings;
    for (key, differs) in [
        ("font", *font != d.font),
        ("colors", *colors != d.colors),
        ("tabs", *tabs != d.tabs),
        ("cursor", *cursor != d.cursor),
        ("keyboard", *keyboard != d.keyboard),
        ("scrollback_lines", *scrollback_lines != d.scrollback_lines),
        ("emoji_font", *emoji_font != d.emoji_font),
        ("keys", *keys != d.keys),
        ("shell", *shell != d.shell),
        ("profiles", *profiles != d.profiles),
        ("default_profile", *default_profile != d.default_profile),
        (
            "shell_integration",
            *shell_integration != d.shell_integration,
        ),
        ("menus", *menus != d.menus),
        ("window", *window != d.window),
        ("new_terminal", *new_terminal != d.new_terminal),
        ("workspaces", *workspaces != d.workspaces),
        ("status", *status != d.status),
        ("activity_panel", *activity_panel != d.activity_panel),
        ("overview", *overview != d.overview),
        ("notifications", *notifications != d.notifications),
        ("tray", *tray != d.tray),
        ("gpu", *gpu != d.gpu),
        ("selection", *selection != d.selection),
        ("panes", *panes != d.panes),
        ("links", *links != d.links),
    ] {
        assert!(differs, "{key} kept its default");
    }
}

#[test]
fn workspace_settings_default_to_window_mode_tabs_and_no_auto() {
    let s = Settings::default();
    assert_eq!(s.new_terminal, NewTerminal::Tab);
    assert_eq!(s.workspaces.window_mode, WindowMode::Window);
    assert!(!s.workspaces.auto_per_repo);
}

#[test]
fn workspace_settings_parse() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "new_terminal = \"window\"\n[workspaces]\nwindow_mode = \"switcher\"\nauto_per_repo = true\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(s.new_terminal, NewTerminal::Window);
    assert_eq!(s.workspaces.window_mode, WindowMode::Switcher);
    assert!(s.workspaces.auto_per_repo);
    assert_eq!(
        read_back(&dir, "new_terminal", NewTerminal::Window, |s| s
            .new_terminal),
        "window"
    );
    assert_eq!(
        read_back(
            &dir,
            "[workspaces]\nwindow_mode",
            WindowMode::Switcher,
            |s| { s.workspaces.window_mode }
        ),
        "switcher"
    );
}

#[test]
fn window_mode_single_parses() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(&dir, "[workspaces]\nwindow_mode = \"single\"\n");
    let s = load_strict(&p).unwrap();
    assert_eq!(s.workspaces.window_mode, WindowMode::Single);
    assert_eq!(
        read_back(&dir, "[workspaces]\nwindow_mode", WindowMode::Single, |s| {
            s.workspaces.window_mode
        }),
        "single"
    );
    // Single acts as Switcher (spec §7); Window does not switch.
    assert!(WindowMode::Single.switches());
    assert!(WindowMode::Switcher.switches());
    assert!(!WindowMode::Window.switches());
}

#[test]
fn status_settings_validate_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings::default();
    assert_eq!(s.status.long_running_secs, 10);
    assert_eq!(s.status.quiet_after_secs, 30);
    assert_eq!(s.status.busy_min_secs, 2);
    let p = write(
        &dir,
        "[status]\nlong_running_secs = 1\nquiet_after_secs = 86400\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(s.status.long_running_secs, 1);
    assert_eq!(s.status.quiet_after_secs, 86_400);
    assert_eq!(s.status.busy_min_secs, 2);
    for key in ["long_running_secs", "quiet_after_secs", "busy_min_secs"] {
        for bad in [0, 86_401] {
            let p = write(&dir, &format!("[status]\n{key} = {bad}\n"));
            match load_strict(&p).unwrap_err() {
                ConfigError::Invalid { message, .. } => {
                    assert!(message.contains(key), "{message}");
                }
                e => panic!("{key} = {bad}: unexpected {e:?}"),
            }
        }
    }
    let p = write(&dir, "[status]\nbogus = 1\n");
    assert!(matches!(load_strict(&p), Err(ConfigError::Parse { .. })));
}

#[test]
fn activity_panel_settings_validate() {
    let dir = tempfile::tempdir().unwrap();
    let d = Settings::default().activity_panel;
    assert_eq!(d.side, PanelSide::Right);
    assert_eq!(d.width_px, 360.0);
    // Opened by the user, never mid-turn by itself.
    assert!(!d.open_for_agents);
    let p = write(
        &dir,
        "[activity_panel]\nside = \"left\"\nwidth_px = 160.0\nopen_for_agents = true\n",
    );
    let s = load_strict(&p).unwrap().activity_panel;
    assert_eq!(s.side, PanelSide::Left);
    assert_eq!(s.width_px, 160.0);
    assert!(s.open_for_agents);
    let p = write(&dir, "[activity_panel]\nwidth_px = 1200.0\n");
    let s = load_strict(&p).unwrap().activity_panel;
    assert_eq!((s.side, s.width_px), (PanelSide::Right, 1200.0));
    for bad in ["159.9", "1200.5", "nan", "inf", "-360.0"] {
        let p = write(&dir, &format!("[activity_panel]\nwidth_px = {bad}\n"));
        match load_strict(&p).unwrap_err() {
            ConfigError::Invalid { message, .. } => {
                assert!(message.contains("activity_panel.width_px"), "{message}");
            }
            e => panic!("width_px = {bad}: unexpected {e:?}"),
        }
    }
    for text in [
        "[activity_panel]\nside = \"top\"\n",
        "[activity_panel]\nbogus = 1\n",
    ] {
        let p = write(&dir, text);
        assert!(
            matches!(load_strict(&p), Err(ConfigError::Parse { .. })),
            "should reject {text:?}"
        );
    }
}

#[test]
fn overview_rows_defaults_to_auto() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Settings::default().overview.rows, RowLayout::Auto);
    let p = write(&dir, "scrollback_lines = 500\n");
    assert_eq!(load_strict(&p).unwrap().overview.rows, RowLayout::Auto);
}

#[test]
fn overview_rows_parses_each_value() {
    let dir = tempfile::tempdir().unwrap();
    for (text, want) in [
        ("auto", RowLayout::Auto),
        ("one-line", RowLayout::OneLine),
        ("two-line", RowLayout::TwoLine),
    ] {
        let p = write(&dir, &format!("[overview]\nrows = \"{text}\"\n"));
        assert_eq!(load_strict(&p).unwrap().overview.rows, want, "{text}");
    }
}

#[test]
fn overview_rows_rejects_others() {
    let dir = tempfile::tempdir().unwrap();
    for text in [
        "[overview]\nrows = \"compact\"\n",
        "[overview]\nrow = \"auto\"\n",
    ] {
        let p = write(&dir, text);
        // The error points at line 2, inside the [overview] table.
        match load_strict(&p).unwrap_err() {
            ConfigError::Parse { line, message, .. } => {
                assert_eq!(line, 2, "{text:?}: {message}");
            }
            e => panic!("{text:?}: unexpected {e:?}"),
        }
    }
}

#[test]
fn gpu_power_preference_defaults_to_low() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        Settings::default().gpu.power_preference,
        PowerPreference::Low
    );
    let p = write(&dir, "scrollback_lines = 500\n");
    assert_eq!(
        load_strict(&p).unwrap().gpu.power_preference,
        PowerPreference::Low
    );
}

#[test]
fn gpu_power_preference_parses_each_value() {
    let dir = tempfile::tempdir().unwrap();
    for (text, want) in [
        ("low", PowerPreference::Low),
        ("high", PowerPreference::High),
        ("none", PowerPreference::None),
    ] {
        let p = write(&dir, &format!("[gpu]\npower_preference = \"{text}\"\n"));
        assert_eq!(
            load_strict(&p).unwrap().gpu.power_preference,
            want,
            "{text}"
        );
        assert_eq!(
            read_back(&dir, "[gpu]\npower_preference", want, |s| s
                .gpu
                .power_preference),
            text
        );
    }
}

#[test]
fn gpu_power_preference_rejects_others_and_keeps_its_value() {
    let dir = tempfile::tempdir().unwrap();
    for text in [
        "[gpu]\npower_preference = \"medium\"\n",
        "[gpu]\npower_preference = \"High\"\n",
        "[gpu]\npower_preference = 1\n",
        "[gpu]\npower = \"low\"\n",
    ] {
        let p = write(&dir, text);
        // The error points at line 2, inside the [gpu] table.
        match load_strict(&p).unwrap_err() {
            ConfigError::Parse { line, message, .. } => {
                assert_eq!(line, 2, "{text:?}: {message}");
            }
            e => panic!("{text:?}: unexpected {e:?}"),
        }
    }
    // The bad table costs only itself: it keeps the value in use.
    let mut base = Settings::default();
    base.gpu.power_preference = PowerPreference::High;
    let text = format!("{GOOD_TOP}[gpu]\npower_preference = \"medium\"\n{GOOD_NOTIFY}");
    let l = parse_over(&text, &base);
    assert_good_loaded(&l.settings, &text);
    assert_eq!(l.settings.gpu.power_preference, PowerPreference::High);
    assert_eq!(costs(&l), [Some("gpu")], "{:?}", l.errors);
}

#[test]
fn rgb_roundtrip() {
    assert_eq!(Rgb::parse("#0aFF10").unwrap(), Rgb(10, 255, 16));
    assert_eq!(Rgb(10, 255, 16).to_string(), "#0aff10");
}

#[test]
fn notification_defaults() {
    let d = Settings::default();
    let n = &d.notifications;
    assert!(n.enabled);
    assert_eq!(n.when, crate::NotifyWhen::Unfocused);
    assert!(n.needs_you && n.failed && n.done && n.program);
    assert!(!n.gone_quiet && !n.working && !n.new_output);
    assert!(d.tray.enabled);
}

#[test]
fn notifications_parse_and_reject_unknown_keys() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(
        &dir,
        "[notifications]\nwhen = \"always\"\nprogram = false\ngone_quiet = true\n[tray]\nenabled = false\n",
    );
    let s = load_strict(&p).unwrap();
    assert_eq!(s.notifications.when, crate::NotifyWhen::Always);
    assert!(!s.notifications.program);
    assert!(s.notifications.gone_quiet);
    assert!(s.notifications.done, "unset keys keep their defaults");
    assert!(!s.tray.enabled);
    let p = write(&dir, "[notifications]\nseen = true\n");
    let err = load_strict(&p).unwrap_err().to_string();
    assert!(err.contains("seen"), "{err}");
    let p = write(&dir, "[notifications]\nwhen = \"never\"\n");
    assert!(load_strict(&p).is_err());
    let p = write(&dir, "[tray]\nbogus = 1\n");
    assert!(load_strict(&p).is_err());
}

// ---- One bad key costs only itself (#204) ----

/// The pure loader over `text`, as if read from `config.toml`.
fn parse_over(text: &str, base: &Settings) -> Loaded {
    parse(Path::new("config.toml"), text, base)
}

/// The top-level key each error cost, in the order returned.
fn costs(l: &Loaded) -> Vec<Option<&str>> {
    l.errors.iter().map(ConfigError::key).collect()
}

/// An error's 1-based line and column.
fn place(e: &ConfigError) -> (usize, usize) {
    match e {
        ConfigError::Parse { line, col, .. } | ConfigError::Invalid { line, col, .. } => {
            (*line, *col)
        }
        e => panic!("no place: {e:?}"),
    }
}

/// A base that differs from the defaults: font size 20 and `new_tab`
/// moved to Ctrl+Shift+K.
fn moved_base() -> Settings {
    let mut b = Settings::default();
    b.font.size_px = 20.0;
    b.keys
        .0
        .insert("new_tab".to_owned(), "ctrl+shift+k".to_owned());
    assert!(b.validate().is_ok());
    b
}

const GOOD_TOP: &str = "shell = [\"/bin/zsh\", \"-l\"]\nscrollback_lines = 500\n";
const GOOD_NOTIFY: &str = "[notifications]\nenabled = false\n";
const BAD_KEYS: &str = "[keys]\nnew_tab = \"ctrl+t\"\n";
const BAD_COLORS: &str = "[colors]\nscheme = \"gruvbox-dark\"\nforegrund = \"#000000\"\n";

/// The good keys of the fixtures came through.
fn assert_good_loaded(s: &Settings, text: &str) {
    assert_eq!(
        s.shell.as_deref(),
        Some(&["/bin/zsh".to_owned(), "-l".to_owned()][..]),
        "{text}"
    );
    assert_eq!(s.scrollback_lines, 500, "{text}");
    assert!(!s.notifications.enabled, "{text}");
}

#[test]
fn one_bad_table_costs_only_itself() {
    let d = Settings::default();
    // The bad tables first and last, both ways round.
    for (text, want) in [
        (
            format!("{GOOD_TOP}{BAD_KEYS}{GOOD_NOTIFY}{BAD_COLORS}"),
            [Some("keys"), Some("colors")],
        ),
        (
            format!("{GOOD_TOP}{BAD_COLORS}{GOOD_NOTIFY}{BAD_KEYS}"),
            [Some("colors"), Some("keys")],
        ),
    ] {
        let l = parse_over(&text, &d);
        assert_good_loaded(&l.settings, &text);
        assert_eq!(l.settings.keys, d.keys, "{text}");
        assert_eq!(l.settings.colors, d.colors, "{text}");
        assert_eq!(costs(&l), want, "{text}: {:?}", l.errors);
    }
    // The inline and the dotted forms of a table.
    for bad in ["font = { size_px = 999.0 }\n", "font.size_px = 999.0\n"] {
        let text = format!("{GOOD_TOP}{bad}{GOOD_NOTIFY}");
        let l = parse_over(&text, &d);
        assert_good_loaded(&l.settings, &text);
        assert_eq!(l.settings.font, d.font, "{text}");
        assert_eq!(costs(&l), [Some("font")], "{text}");
        assert!(matches!(l.errors[0], ConfigError::Invalid { .. }), "{text}");
        // The value's own place: the inline table's, the dotted key's.
        let want = if bad.starts_with("font =") {
            (3, 20)
        } else {
            (3, 16)
        };
        assert_eq!(place(&l.errors[0]), want, "{text}: {:?}", l.errors);
    }
    // A top-level value of the wrong type.
    let text = format!("emoji_font = 3\n{GOOD_TOP}{GOOD_NOTIFY}");
    let l = parse_over(&text, &d);
    assert_good_loaded(&l.settings, &text);
    assert_eq!(l.settings.emoji_font, d.emoji_font);
    assert_eq!(costs(&l), [Some("emoji_font")]);
    assert_eq!(place(&l.errors[0]), (1, 14), "{:?}", l.errors);
    // An unknown top-level key is one error and costs nothing.
    let text = format!("scrolback = 3\n{GOOD_TOP}{GOOD_NOTIFY}");
    let l = parse_over(&text, &d);
    assert_good_loaded(&l.settings, &text);
    assert_eq!(costs(&l), [Some("scrolback")]);
    assert_eq!(place(&l.errors[0]), (1, 1));
    assert!(
        l.errors[0].to_string().contains("scrolback"),
        "{}",
        l.errors[0]
    );
}

#[test]
fn every_key_problem_is_placed_at_its_own_override() {
    let d = Settings::default();
    // Each error is at its own override's value, not at another action's
    // whose name the message happens to contain.
    let text = "[keys]\nbogus = \"ctrl+shift+k\"\nnew_tab = \"t\"\nclose_pane = \"ctrl+shift+bogus\"\ncopy = \"ctrl+shift+v\"\n";
    let l = parse_over(text, &d);
    let places: Vec<_> = l.errors.iter().map(place).collect();
    assert_eq!(l.errors.len(), 4, "{:?}", l.errors);
    assert_eq!(places, [(2, 9), (3, 11), (4, 14), (5, 8)], "{:?}", l.errors);
}

#[test]
fn a_profile_shortcut_none_stays_an_error() {
    let l = parse_over(
        "[[profiles]]\nname = \"A\"\nshortcut = \"none\"\n",
        &Settings::default(),
    );
    assert_eq!(l.errors.len(), 1, "{:?}", l.errors);
    assert_eq!(place(&l.errors[0]), (3, 12), "{:?}", l.errors);
    let m = l.errors[0].to_string();
    assert!(m.contains("unknown key \"none\""), "{m}");
}

#[test]
fn every_error_is_reported_with_its_place() {
    let d = Settings::default();
    // Three errors in three tables, in file order; a range error has a place.
    let text = "[font]\nsize_px = 999.0\n[cursor]\nstyle = \"blink\"\n[window]\nopacity = 7.0\n";
    let l = parse_over(text, &d);
    assert_eq!(
        costs(&l),
        [Some("font"), Some("cursor"), Some("window")],
        "{:?}",
        l.errors
    );
    let places: Vec<_> = l.errors.iter().map(place).collect();
    assert_eq!(places, [(2, 11), (4, 9), (6, 11)], "{:?}", l.errors);
    assert!(matches!(l.errors[0], ConfigError::Invalid { .. }));
    assert!(matches!(l.errors[1], ConfigError::Parse { .. }));
    let first = l.errors[0].to_string();
    assert!(first.starts_with("config.toml:2:11: "), "{first}");
    assert!(first.contains("font.size_px"), "{first}");
    // Multi-byte text before the column: columns count characters.
    let l = parse_over("font = { family = \"Ünïcødé\", size_px = 999.0 }\n", &d);
    assert_eq!(l.errors.iter().map(place).collect::<Vec<_>>(), [(1, 40)]);
    // CRLF line endings.
    let l = parse_over("scrollback_lines = 5\r\n[window]\r\nopacity = 7.0\r\n", &d);
    assert_eq!(l.settings.scrollback_lines, 5);
    assert_eq!(l.errors.iter().map(place).collect::<Vec<_>>(), [(3, 11)]);
    // Two rules that fail after parsing, in one table: both reported.
    let l = parse_over(
        "[status]\nlong_running_secs = 0\nquiet_after_secs = 86401\n",
        &d,
    );
    assert_eq!(costs(&l), [Some("status"), Some("status")]);
    assert_eq!(
        l.errors.iter().map(place).collect::<Vec<_>>(),
        [(2, 21), (3, 20)]
    );
    assert_eq!(l.settings.status, d.status);
}

#[test]
fn an_error_message_carries_no_place() {
    let d = Settings::default();
    // Not TOML, a value of the wrong type, a broken rule, an unknown key, a duplicate table: two lines lower,
    // each error is at another place with the same message (the tray knows an error by its key and message).
    for text in [
        "scrollback_lines = \n",
        "[cursor]\nstyle = \"blink\"\n",
        "[font]\nsize_px = 999.0\n",
        "no_such_key = 1\n",
        "[font]\nsize_px = 15.0\n[font]\nsize_px = 16.0\n",
    ] {
        let here = parse_over(text, &d);
        let lower = parse_over(&format!("\n\n{text}"), &d);
        assert_eq!(here.errors.len(), 1, "{text}: {:?}", here.errors);
        assert_ne!(place(&here.errors[0]), place(&lower.errors[0]), "{text}");
        let message = here.errors[0].message();
        assert_eq!(message, lower.errors[0].message(), "{text}");
        assert!(message.is_some_and(|m| !m.is_empty()), "{text}");
    }
}

#[test]
fn a_missing_key_takes_its_default_not_the_base() {
    let base = moved_base();
    let l = parse_over("scrollback_lines = 500\n", &base);
    assert!(l.errors.is_empty(), "{:?}", l.errors);
    assert_eq!(l.settings.scrollback_lines, 500);
    assert_eq!(l.settings.font, FontSettings::default());
    assert_eq!(l.settings.keys, KeyOverrides::default());
    // An empty file: all defaults, no error.
    let l = parse_over("", &base);
    assert!(l.errors.is_empty(), "{:?}", l.errors);
    assert_eq!(l.settings, Settings::default());
    // A missing file: the same.
    let dir = tempfile::tempdir().unwrap();
    let l = load(&dir.path().join("nope.toml"), &base);
    assert!(l.errors.is_empty(), "{:?}", l.errors);
    assert_eq!(l.settings, Settings::default());
}

#[test]
fn a_failing_key_keeps_the_base_value() {
    let base = moved_base();
    let text = "scrollback_lines = 500\n[font]\nsize_px = 999.0\n[keys]\nnew_tab = \"ctrl+t\"\n";
    let l = parse_over(text, &base);
    assert_eq!(l.settings.scrollback_lines, 500);
    assert_eq!(l.settings.font, base.font);
    assert_eq!(l.settings.keys, base.keys);
    assert_eq!(costs(&l), [Some("font"), Some("keys")], "{:?}", l.errors);
    assert_eq!(place(&l.errors[1]), (5, 11), "{:?}", l.errors);
}

#[test]
fn not_toml_keeps_the_base_whole() {
    let base = moved_base();
    for text in [
        "scrollback_lines = \n",
        // A duplicate table header.
        "[font]\nsize_px = 15.0\n[font]\nsize_px = 16.0\n",
    ] {
        let l = parse_over(text, &base);
        assert_eq!(l.settings, base, "{text}");
        assert_eq!(costs(&l), [None], "{text}: {:?}", l.errors);
        assert!(matches!(l.errors[0], ConfigError::Parse { .. }), "{text}");
    }
    // A directory at the path: an I/O error.
    let dir = tempfile::tempdir().unwrap();
    let l = load(dir.path(), &base);
    assert_eq!(l.settings, base);
    assert_eq!(costs(&l), [None]);
    assert!(
        matches!(l.errors[0], ConfigError::Io { .. }),
        "{:?}",
        l.errors
    );
}

#[test]
fn the_result_always_validates() {
    let d = Settings::default();
    let moved = moved_base();
    // A base whose profile takes Ctrl+Shift+J.
    let with_profile = Settings {
        profiles: vec![Profile {
            name: "A".to_owned(),
            shortcut: Some("ctrl+shift+j".to_owned()),
            ..Profile::default()
        }],
        ..Settings::default()
    };
    assert!(with_profile.validate().is_ok());
    let fixtures: Vec<(String, &Settings)> = vec![
        (format!("{GOOD_TOP}{BAD_KEYS}{GOOD_NOTIFY}{BAD_COLORS}"), &d),
        ("font.size_px = 999.0\n".to_owned(), &moved),
        ("scrollback_lines = \n".to_owned(), &moved),
        (String::new(), &moved),
        (
            "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n"
                .to_owned(),
            &d,
        ),
        // `[keys]` loads and `[[profiles]]` fails, over a base whose
        // profile shortcut is the chord `[keys]` just took.
        (
            "[keys]\nnew_tab = \"ctrl+shift+j\"\n[[profiles]]\nname = \"\"\n".to_owned(),
            &with_profile,
        ),
        // `default_profile` names a profile only the failed list had.
        (
            "default_profile = \"Logs\"\n[[profiles]]\nname = \"Logs\"\nicon = \"abcdef\"\n"
                .to_owned(),
            &d,
        ),
        // An empty profile list.
        ("profiles = []\n".to_owned(), &with_profile),
    ];
    for (text, base) in &fixtures {
        let l = parse_over(text, base);
        assert_eq!(l.settings.validate(), Ok(()), "{text}: {:?}", l.errors);
    }

    let l = parse_over(&fixtures[5].0, &with_profile);
    assert_eq!(l.settings.profiles, with_profile.profiles);
    assert_eq!(
        l.settings.keys, with_profile.keys,
        "the other key falls back"
    );
    assert_eq!(
        costs(&l),
        [Some("keys"), Some("profiles")],
        "{:?}",
        l.errors
    );

    let l = parse_over(&fixtures[6].0, &d);
    assert_eq!(l.settings.profiles, d.profiles);
    assert_eq!(l.settings.default_profile, None);
    assert_eq!(
        costs(&l),
        [Some("default_profile"), Some("profiles")],
        "{:?}",
        l.errors
    );

    let l = parse_over(&fixtures[7].0, &with_profile);
    assert_eq!(l.settings.profiles, with_profile.profiles);
    assert_eq!(costs(&l), [Some("profiles")]);

    // Both from the file: the profile's shortcut is the error.
    let l = parse_over(&fixtures[4].0, &d);
    assert_eq!(
        l.settings.keys.0.get("new_tab").map(String::as_str),
        Some("ctrl+shift+k")
    );
    assert_eq!(l.settings.profiles, d.profiles);
    assert_eq!(costs(&l), [Some("profiles")]);
    assert_eq!(place(&l.errors[0]), (5, 12), "{:?}", l.errors);
}

#[test]
fn a_pairs_second_key_names_a_failed_partner() {
    let d = Settings::default();
    // `[keys]` fails and its default chord comes back: the profile clashes
    // with it, and the error says why `[keys]` is not what the file says.
    let text =
        "[keys]\nnew_tab = \"ctrl+t\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n";
    let l = parse_over(text, &d);
    assert_eq!(
        costs(&l),
        [Some("keys"), Some("profiles")],
        "{:?}",
        l.errors
    );
    let msg = l.errors[1].to_string();
    assert!(msg.contains("new_tab"), "{msg}");
    assert!(msg.ends_with("(while keys has an error)"), "{msg}");

    // `[[profiles]]` fails: `default_profile` names a profile only it had.
    let text = "default_profile = \"Logs\"\n[[profiles]]\nname = \"Logs\"\nicon = \"abcdef\"\n";
    let l = parse_over(text, &d);
    assert_eq!(
        costs(&l),
        [Some("default_profile"), Some("profiles")],
        "{:?}",
        l.errors
    );
    let msg = l.errors[0].to_string();
    assert!(msg.contains("names no profile"), "{msg}");
    assert!(msg.ends_with("(while profiles has an error)"), "{msg}");

    // A partner that loaded, or is not in the file, is not blamed.
    let text = "[keys]\nnew_tab = \"ctrl+shift+k\"\n[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+k\"\n";
    let l = parse_over(text, &d);
    assert!(!l.errors[0].to_string().contains("while"), "{:?}", l.errors);
}

#[test]
fn every_shortcut_clash_is_reported_at_its_own_profile() {
    let d = Settings::default();
    // Two profiles clash with two different actions.
    let text = "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+t\"\n\
                [[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+w\"\n";
    let l = parse_over(text, &d);
    let found: Vec<(String, (usize, usize))> =
        l.errors.iter().map(|e| (e.to_string(), place(e))).collect();
    let clashes: Vec<_> = found
        .iter()
        .filter(|(m, _)| m.contains("clashes with the"))
        .collect();
    assert_eq!(clashes.len(), 2, "{found:?}");
    assert!(clashes[0].0.contains("\"A\"") && clashes[0].0.contains("new_tab"));
    assert!(clashes[1].0.contains("\"B\"") && clashes[1].0.contains("close_pane"));
    assert_eq!(clashes[0].1, (3, 12), "{found:?}");
    assert_eq!(clashes[1].1, (6, 12), "{found:?}");

    // Two profiles on one chord are the profiles table's own error, reported
    // at the second one, so no action clash is added to it.
    let text = "[[profiles]]\nname = \"A\"\nshortcut = \"ctrl+shift+w\"\n\
                [[profiles]]\nname = \"B\"\nshortcut = \"ctrl+shift+w\"\n";
    let l = parse_over(text, &d);
    let found: Vec<String> = l.errors.iter().map(ToString::to_string).collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("same shortcut"), "{found:?}");
}
