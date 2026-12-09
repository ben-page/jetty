//! The launch behind the dialog's "Open config.toml" button: a new tab that
//! runs the user's editor on the config file.

use std::path::Path;

use jetty_protocol::LaunchSpec;

/// The script `sh -c` runs; the config path arrives as `$1`, never inside it.
///
/// `$e` is unquoted on purpose: `nvim -u x` splits into words. With no editor
/// it says so and starts the user's shell, so the tab stays open.
pub(crate) const OPEN_CONFIG_SCRIPT: &str = r#"e="${VISUAL:-$EDITOR}"
if [ -n "$e" ]; then
  exec $e "$1"
fi
printf '%s\n' 'No editor is set ($VISUAL or $EDITOR). The config file is:' "$1"
exec "${SHELL:-/bin/sh}""#;

/// The launch that opens `path` in the user's editor.
///
/// The server runs it under the user's login shell, so the login files set
/// `$VISUAL` and `$EDITOR` first. That wrapping covers bash, zsh, sh and
/// fish; for any other shell the command runs unwrapped, with no login
/// files. A login shell that is not interactive reads `.zprofile` but not
/// `.zshrc`, so an editor set only there is not seen.
pub(crate) fn open_config_launch(path: &Path) -> LaunchSpec {
    let mut spec = LaunchSpec::default();
    spec.command = vec![
        "sh".into(),
        "-c".into(),
        OPEN_CONFIG_SCRIPT.into(),
        "jetty-open-config".into(),
        path.to_string_lossy().into_owned(),
    ];
    spec
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use jetty_protocol::LaunchCwd;

    use super::*;

    const SH: &str = "/bin/sh";

    /// Runs the launch's command under `sh` with a clean environment plus
    /// `env`; None (with a message) when there is no `/bin/sh`.
    fn run(path: &str, env: &[(&str, &str)]) -> Option<std::process::Output> {
        if !Path::new(SH).exists() {
            eprintln!("skipped: no {SH}");
            return None;
        }
        let spec = open_config_launch(Path::new(path));
        let mut cmd = Command::new(SH);
        cmd.args(&spec.command[1..]).env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.envs(env.iter().copied());
        Some(cmd.output().expect("sh runs"))
    }

    #[test]
    fn the_path_is_one_argument_whatever_it_contains() {
        let path = r#"/tmp/a b/"q" $x'y"#;
        let Some(out) = run(path, &[("VISUAL", "printf <%s>\\n")]) else {
            return;
        };
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("<{path}>\n"));
    }

    #[test]
    fn editor_arguments_split_into_words() {
        let Some(out) = run(
            "/tmp/c.toml",
            &[("VISUAL", ""), ("EDITOR", "printf %s|%s\\n -u")],
        ) else {
            return;
        };
        assert_eq!(String::from_utf8_lossy(&out.stdout), "-u|/tmp/c.toml\n");
    }

    #[test]
    fn no_editor_prints_the_path_and_starts_the_shell() {
        let Some(out) = run("/tmp/c.toml", &[("SHELL", "/bin/true")]) else {
            return;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("No editor is set ($VISUAL or $EDITOR). The config file is:\n"),
            "{text}"
        );
        assert!(text.lines().any(|l| l == "/tmp/c.toml"), "{text}");
        assert!(out.status.success(), "{:?}", out.status);
    }

    #[test]
    fn the_launch_spec_carries_the_script_and_the_path() {
        let spec = open_config_launch(Path::new("/x/config.toml"));
        assert_eq!(
            spec.command,
            [
                "sh",
                "-c",
                OPEN_CONFIG_SCRIPT,
                "jetty-open-config",
                "/x/config.toml"
            ]
        );
        assert!(!spec.shell_integration);
        assert_eq!(spec.profile, "");
        assert_eq!(spec.cwd, LaunchCwd::Default);
        assert_eq!(spec.env, []);
        assert!(spec.agent.is_none());
    }
}
