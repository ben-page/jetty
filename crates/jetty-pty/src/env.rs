//! The child's environment, defined in one place (ADR-0030).
//!
//! [`child_env`] is pure: it takes the server's environment as a value, so no
//! test sets a process variable.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

/// One name and value of an environment.
pub(crate) type Var = (OsString, OsString);

/// Terminal-identity variables that name an outer terminal or multiplexer.
const IDENTITY: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOW",
    "WINDOWID",
    "TERMCAP",
    "COLUMNS",
    "LINES",
    "TERM_SESSION_ID",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "VTE_VERSION",
    "KONSOLE_VERSION",
    "TERMINATOR_UUID",
    "TILIX_ID",
    "INSIDE_EMACS",
    "NVIM",
    "VIM_TERMINAL",
    "ZED_TERM",
    "TERMINAL_EMULATOR",
    "COLORFGBG",
];

/// Identity variables by name prefix.
const IDENTITY_PREFIXES: &[&str] = &[
    "KITTY_",
    "ALACRITTY_",
    "WEZTERM_",
    "GHOSTTY_",
    "ITERM_",
    "KONSOLE_DBUS_",
    "GNOME_TERMINAL_",
    "ZELLIJ",
    "VSCODE_",
];

/// Names an identity prefix would take that are the user's own configuration, documented by the
/// terminal or multiplexer that reads them: they pass. Listed by exact name, never by pattern.
const PREFIX_EXEMPT: &[&str] = &[
    "KITTY_CONFIG_DIRECTORY",
    "WEZTERM_CONFIG_FILE",
    "WEZTERM_CONFIG_DIR",
    "ZELLIJ_CONFIG_DIR",
    "ZELLIJ_CONFIG_FILE",
];

/// Variables valid for one process launch only.
const ONE_SHOT: &[&str] = &[
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
    "NOTIFY_SOCKET",
    "LISTEN_PID",
    "LISTEN_FDS",
    "LISTEN_FDNAMES",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "GIO_LAUNCHED_DESKTOP_FILE",
    "GIO_LAUNCHED_DESKTOP_FILE_PID",
];

/// Variables Jetty sets for one terminal. A copy in the server's environment
/// comes from an outer Jetty and describes that terminal, not this one. Process
/// knobs (`JETTY_LOG`, `JETTY_LATENCY_TRACE`, ...) are not listed: they pass.
const JETTY_PER_TERMINAL: &[&str] = &[
    "JETTY_TERMINAL_ID",
    "JETTY_HOOK_SOCKET",
    "JETTY_SHELL_INTEGRATION_NONCE",
    "JETTY_SHELL_INTEGRATION_DIR",
    "JETTY_BASH_INJECT",
    "JETTY_BASH_LOGIN",
    "JETTY_ZSH_ZDOTDIR",
    "JETTY_FISH_XDG_DATA_DIR",
    "JETTY_FISH_XDG_DATA_DIRS_UNSET",
];

/// `$TERM` for every terminal.
const TERM: &str = "xterm-256color";

fn removed(name: &OsStr, vscode_askpass: bool) -> bool {
    let n = name.as_bytes();
    let is = |list: &[&str]| list.iter().any(|x| x.as_bytes() == n);
    is(IDENTITY)
        || is(ONE_SHOT)
        || is(JETTY_PER_TERMINAL)
        || (IDENTITY_PREFIXES
            .iter()
            .any(|p| n.starts_with(p.as_bytes()))
            && !is(PREFIX_EXEMPT))
        || (vscode_askpass && n == b"GIT_ASKPASS")
}

fn set(env: &mut Vec<Var>, name: OsString, value: OsString) {
    match env.iter_mut().find(|(k, _)| *k == name) {
        Some(slot) => slot.1 = value,
        None => env.push((name, value)),
    }
}

/// The child's whole environment: `server` without the terminal-identity,
/// one-shot and per-terminal variables, then `spec_env` (so a launch can set
/// any of them), then the four variables the spec cannot override.
pub(crate) fn child_env(
    server: impl IntoIterator<Item = Var>,
    spec_env: &[(String, String)],
) -> Vec<Var> {
    let server: Vec<Var> = server.into_iter().collect();
    let vscode_askpass = server.iter().any(|(k, _)| k == "VSCODE_GIT_ASKPASS_MAIN");
    let mut env: Vec<Var> = server
        .into_iter()
        .filter(|(k, _)| !removed(k, vscode_askpass))
        .collect();
    for (k, v) in spec_env {
        set(&mut env, k.into(), v.into());
    }
    for (k, v) in [
        ("TERM", TERM),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "jetty"),
        ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
    ] {
        set(&mut env, k.into(), v.into());
    }
    env
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<Var> {
        list.iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn get<'a>(env: &'a [Var], name: &str) -> Option<&'a OsStr> {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_os_str())
    }

    fn spec(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn terminal_identity_and_one_shot_variables_are_removed() {
        let server = pairs(&[
            ("TMUX", "/tmp/tmux-1/default,1,0"),
            ("TMUX_PANE", "%1"),
            ("STY", "1.pts"),
            ("COLUMNS", "80"),
            ("VTE_VERSION", "7000"),
            ("NVIM", "/run/nvim"),
            ("KITTY_WINDOW_ID", "1"),
            ("ALACRITTY_LOG", "/tmp/a"),
            ("WEZTERM_PANE", "1"),
            ("GHOSTTY_RESOURCES_DIR", "/x"),
            ("ITERM_SESSION_ID", "w0"),
            ("KONSOLE_DBUS_SESSION", "/s"),
            ("GNOME_TERMINAL_SCREEN", "/s"),
            ("ZELLIJ", "0"),
            ("ZELLIJ_SESSION_NAME", "x"),
            ("VSCODE_INJECTION", "1"),
            ("XDG_ACTIVATION_TOKEN", "t"),
            ("DESKTOP_STARTUP_ID", "t"),
            ("NOTIFY_SOCKET", "/run/n"),
            ("LISTEN_FDS", "1"),
            ("INVOCATION_ID", "i"),
            ("JOURNAL_STREAM", "8:1"),
            ("GIO_LAUNCHED_DESKTOP_FILE", "/f.desktop"),
            ("HOME", "/home/u"),
        ]);
        let env = child_env(server, &[]);
        let names: Vec<_> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for gone in [
            "TMUX",
            "TMUX_PANE",
            "STY",
            "COLUMNS",
            "VTE_VERSION",
            "NVIM",
            "KITTY_WINDOW_ID",
            "ALACRITTY_LOG",
            "WEZTERM_PANE",
            "GHOSTTY_RESOURCES_DIR",
            "ITERM_SESSION_ID",
            "KONSOLE_DBUS_SESSION",
            "GNOME_TERMINAL_SCREEN",
            "ZELLIJ",
            "ZELLIJ_SESSION_NAME",
            "VSCODE_INJECTION",
            "XDG_ACTIVATION_TOKEN",
            "DESKTOP_STARTUP_ID",
            "NOTIFY_SOCKET",
            "LISTEN_FDS",
            "INVOCATION_ID",
            "JOURNAL_STREAM",
            "GIO_LAUNCHED_DESKTOP_FILE",
        ] {
            assert!(
                !names.iter().any(|n| n == gone),
                "{gone} survived: {names:?}"
            );
        }
        assert_eq!(get(&env, "HOME"), Some(OsStr::new("/home/u")));
    }

    #[test]
    fn the_launch_s_own_variables_survive() {
        let env = child_env(
            pairs(&[("A", "server")]),
            &spec(&[
                ("A", "launch"),
                ("B", "b"),
                ("TMUX", "mine"),
                ("JETTY_TERMINAL_ID", "9"),
            ]),
        );
        assert_eq!(get(&env, "A"), Some(OsStr::new("launch")));
        assert_eq!(get(&env, "B"), Some(OsStr::new("b")));
        // A launch may set a variable the server's copy of which is removed.
        assert_eq!(get(&env, "TMUX"), Some(OsStr::new("mine")));
        assert_eq!(get(&env, "JETTY_TERMINAL_ID"), Some(OsStr::new("9")));
    }

    #[test]
    fn the_spec_cannot_override_term_or_term_program() {
        let env = child_env(
            pairs(&[("TERM", "dumb"), ("TERM_PROGRAM", "other")]),
            &spec(&[
                ("TERM", "vt100"),
                ("COLORTERM", "no"),
                ("TERM_PROGRAM", "x"),
                ("TERM_PROGRAM_VERSION", "0"),
            ]),
        );
        assert_eq!(get(&env, "TERM"), Some(OsStr::new("xterm-256color")));
        assert_eq!(get(&env, "COLORTERM"), Some(OsStr::new("truecolor")));
        assert_eq!(get(&env, "TERM_PROGRAM"), Some(OsStr::new("jetty")));
        assert_eq!(
            get(&env, "TERM_PROGRAM_VERSION"),
            Some(OsStr::new(env!("CARGO_PKG_VERSION")))
        );
        assert_eq!(env.iter().filter(|(k, _)| k == "TERM").count(), 1);
    }

    #[test]
    fn session_variables_pass_through() {
        let list = [
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("SSH_AUTH_SOCK", "/run/ssh"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/bus"),
            ("JETTY_LOG", "debug"),
            ("JETTY_LATENCY_TRACE", "1"),
        ];
        let env = child_env(pairs(&list), &[]);
        for (k, v) in list {
            assert_eq!(get(&env, k), Some(OsStr::new(v)), "{k}");
        }
    }

    #[test]
    fn an_outer_jetty_s_terminal_variables_are_removed() {
        let list = JETTY_PER_TERMINAL
            .iter()
            .map(|n| (*n, "outer"))
            .collect::<Vec<_>>();
        let env = child_env(pairs(&list), &[]);
        for (k, _) in list {
            assert_eq!(get(&env, k), None, "{k}");
        }
    }

    #[test]
    fn only_a_whole_prefix_matches() {
        let env = child_env(
            pairs(&[
                ("KITTYX", "1"),
                ("KITTY", "1"),
                ("WINDOWS", "1"),
                ("ZELLIJX", "1"),
            ]),
            &[],
        );
        assert_eq!(get(&env, "KITTYX"), Some(OsStr::new("1")));
        assert_eq!(get(&env, "KITTY"), Some(OsStr::new("1")));
        assert_eq!(get(&env, "WINDOWS"), Some(OsStr::new("1")));
        // `ZELLIJ` is a bare prefix, so it also takes `ZELLIJX`.
        assert_eq!(get(&env, "ZELLIJX"), None);
    }

    #[test]
    fn a_user_s_terminal_configuration_folders_survive_the_prefix_rules() {
        let list = [
            ("KITTY_CONFIG_DIRECTORY", "/home/u/kitty"),
            ("WEZTERM_CONFIG_FILE", "/home/u/wez.lua"),
            ("WEZTERM_CONFIG_DIR", "/home/u/wez"),
            ("ZELLIJ_CONFIG_DIR", "/home/u/zellij"),
            ("ZELLIJ_CONFIG_FILE", "/home/u/zellij.kdl"),
        ];
        let mut server = pairs(&list);
        // The exemption is by exact name, not a `*_CONFIG_*` pattern.
        server.extend(pairs(&[
            ("KITTY_CONFIG_OTHER", "1"),
            ("ZELLIJ_CONFIG", "1"),
        ]));
        let env = child_env(server, &[]);
        for (k, v) in list {
            assert_eq!(get(&env, k), Some(OsStr::new(v)), "{k}");
        }
        assert_eq!(get(&env, "KITTY_CONFIG_OTHER"), None);
        assert_eq!(get(&env, "ZELLIJ_CONFIG"), None);
    }

    #[test]
    fn other_terminals_names_and_colours_are_removed() {
        let list = [
            ("ZED_TERM", "true"),
            ("TERMINAL_EMULATOR", "JetBrains-JediTerm"),
            ("COLORFGBG", "15;0"),
        ];
        let env = child_env(pairs(&list), &[]);
        for (k, _) in list {
            assert_eq!(get(&env, k), None, "{k}");
        }
    }

    #[test]
    fn non_utf8_names_and_values_pass_untouched() {
        let value = OsString::from_vec(vec![b'a', 0xff, b'b']);
        let name = OsString::from_vec(vec![b'X', 0xfe]);
        let env = child_env(
            vec![(name.clone(), value.clone()), ("A".into(), value.clone())],
            &[],
        );
        assert_eq!(get(&env, "A"), Some(value.as_os_str()));
        assert!(env.iter().any(|(k, v)| *k == name && *v == value));
    }

    #[test]
    fn git_askpass_goes_only_with_the_vs_code_marker() {
        let without = child_env(pairs(&[("GIT_ASKPASS", "/usr/bin/ask")]), &[]);
        assert_eq!(
            get(&without, "GIT_ASKPASS"),
            Some(OsStr::new("/usr/bin/ask"))
        );
        let with = child_env(
            pairs(&[
                ("GIT_ASKPASS", "/vscode/askpass.sh"),
                ("VSCODE_GIT_ASKPASS_MAIN", "/vscode/main.js"),
            ]),
            &[],
        );
        assert_eq!(get(&with, "GIT_ASKPASS"), None);
    }
}
