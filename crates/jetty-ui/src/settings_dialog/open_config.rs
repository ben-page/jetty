//! The launch behind the dialog's "Open config.toml" button: a new tab that
//! runs the user's editor on the config file.

use std::path::Path;

use jetty_protocol::LaunchSpec;

/// The script `sh -c` runs; the config path arrives as `$1`, never inside it.
///
/// `$e` is unquoted on purpose: `nvim -u x` splits into words. An editor that
/// runs ends the tab with its own status. One that cannot start (status 126
/// or 127, which an editor exiting 127 itself is taken for), or no editor at
/// all, gets a message and the user's shell, so the tab stays open. The
/// editor is not `exec`ed: a non-interactive `sh` exits when `exec` fails.
/// The `trap` leaves Ctrl-C and Ctrl-\ to the editor: without it some `sh`s
/// end the script on them, during or after the editor. A handler, unlike an
/// ignored signal, is reset to the default for the editor.
pub(crate) const OPEN_CONFIG_SCRIPT: &str = r#"trap : INT QUIT
e="${VISUAL:-$EDITOR}"
if [ -n "$e" ]; then
  $e "$1"
  s=$?
  if [ "$s" -ne 126 ] && [ "$s" -ne 127 ]; then
    exit "$s"
  fi
  printf '%s\n' "Could not start the editor: $e" 'The config file is:' "$1"
else
  printf '%s\n' 'No editor is set ($VISUAL or $EDITOR). The config file is:' "$1"
fi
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
    /// `env`; fails the test, naming it, when there is no `/bin/sh`.
    fn run(path: &str, env: &[(&str, &str)]) -> std::process::Output {
        run_fed(path, env, "")
    }

    /// [`run`], with `input` on the command's standard input.
    fn run_fed(path: &str, env: &[(&str, &str)], input: &str) -> std::process::Output {
        use std::io::Write;
        use std::process::Stdio;
        assert!(
            Path::new(SH).exists(),
            "this test needs {SH}, which does not exist"
        );
        let spec = open_config_launch(Path::new(path));
        let mut cmd = Command::new(SH);
        cmd.args(&spec.command[1..]).env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.envs(env.iter().copied());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("sh runs");
        let mut stdin = child.stdin.take().expect("piped");
        // A child that never reads its input closes the pipe: not an error.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        child.wait_with_output().expect("sh ends")
    }

    #[test]
    fn the_path_is_one_argument_whatever_it_contains() {
        let path = r#"/tmp/a b/"q" $x'y"#;
        let out = run(path, &[("VISUAL", "printf <%s>\\n")]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("<{path}>\n"));
    }

    #[test]
    fn editor_arguments_split_into_words() {
        let out = run(
            "/tmp/c.toml",
            &[("VISUAL", ""), ("EDITOR", "printf %s|%s\\n -u")],
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "-u|/tmp/c.toml\n");
    }

    #[test]
    fn no_editor_prints_the_path_and_starts_the_shell() {
        let out = run("/tmp/c.toml", &[("SHELL", "/bin/true")]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("No editor is set ($VISUAL or $EDITOR). The config file is:\n"),
            "{text}"
        );
        assert!(text.lines().any(|l| l == "/tmp/c.toml"), "{text}");
        assert!(out.status.success(), "{:?}", out.status);
    }

    /// An editor (a `$VISUAL` or `$EDITOR` value) that runs `body`: `/bin/sh`
    /// reading it from `dir/name`. No file a test wrote is executed: a process forked by
    /// another test thread while the file was open for writing would hold
    /// that handle until its own exec, and exec'ing the file then fails
    /// with "Text file busy" (status 126, read as "cannot start").
    fn sh_script(dir: &Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, format!("{body}\n")).expect("write the script");
        format!("{SH} {}", path.to_string_lossy())
    }

    #[test]
    fn an_editor_that_cannot_start_falls_back_to_the_shell() {
        let dir = tempfile::tempdir().expect("tempdir");
        // The user's shell is `/bin/sh`, reading this from its input: it says
        // it started and exits 42, so a status of 42 means the tab fell
        // through to it.
        let shell = ("SHELL", SH);
        let shell_input = "echo shell-started; exit 42\n";
        // Never executable, so no write handle can make it busy instead.
        let not_executable = dir.path().join("not-executable");
        std::fs::write(&not_executable, "#!/bin/sh\nexit 0\n").expect("write");
        let not_executable = not_executable.to_string_lossy().into_owned();
        let exits_127 = sh_script(dir.path(), "exits-127", "exit 127");
        let cannot_start = [
            (
                "a path that does not exist",
                "/nonexistent/editor".to_owned(),
            ),
            ("a name not on PATH", "jetty-no-such-editor".to_owned()),
            ("a file that is not executable", not_executable),
            (
                "arguments after a missing editor",
                "/nonexistent/vi -n".to_owned(),
            ),
            // Taken for one that cannot start (the plan's decision).
            ("an editor that exits 127 itself", exits_127),
        ];
        for (case, editor) in cannot_start {
            let out = run_fed(
                "/tmp/c.toml",
                &[("EDITOR", editor.as_str()), shell],
                shell_input,
            );
            let text = String::from_utf8_lossy(&out.stdout);
            assert_eq!(out.status.code(), Some(42), "{case}: the shell's status");
            assert!(
                text.contains(&format!("Could not start the editor: {editor}\n")),
                "{case}: {text}"
            );
            assert!(text.lines().any(|l| l == "/tmp/c.toml"), "{case}: {text}");
            assert!(text.ends_with("shell-started\n"), "{case}: {text}");
        }
        // An editor that runs ends the tab with its own status, arguments
        // and all, and the shell does not start.
        let editor = sh_script(dir.path(), "editor", "printf '%s|' \"$@\"; exit 3");
        let with_args = format!("{editor} -n");
        let out = run_fed(
            "/tmp/c.toml",
            &[("VISUAL", with_args.as_str()), shell],
            shell_input,
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "-n|/tmp/c.toml|");
        assert_eq!(out.status.code(), Some(3));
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
