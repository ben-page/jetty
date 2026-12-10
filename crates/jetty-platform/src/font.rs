//! The system's monospace font family, as fontconfig names it.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The family the system's fontconfig matches for `monospace`: runs `fc-match monospace
/// --format=%{family[0]}` once, blocking until it exits (at most [`ASK_TIMEOUT`]). Call it
/// once at window start, never on the render loop's hot path.
///
/// `None`, "no answer", when `fc-match` cannot start, exits non-zero, prints nothing but
/// whitespace or output that is not UTF-8, or runs past the timeout (it is then killed).
#[cfg(target_os = "linux")]
#[must_use]
pub fn system_monospace_family() -> Option<String> {
    ask(fc_match_command(), ASK_TIMEOUT)
}

/// The family the system names for `monospace`.
///
/// Not implemented on this platform yet: always `None` (no answer).
#[cfg(not(target_os = "linux"))]
#[must_use]
pub fn system_monospace_family() -> Option<String> {
    None
}

/// How long [`system_monospace_family`] waits for `fc-match` before it gives up.
const ASK_TIMEOUT: Duration = Duration::from_secs(2);

/// How often a running `fc-match` is checked for having exited.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// `fc-match monospace --format=%{family[0]}`: the matched font's first family value, whole.
/// fontconfig lists the typographic family first (the name font databases match a family by)
/// and then other names the font carries, such as the legacy family with the style folded in;
/// `%{family}` would join them with commas it does not escape, so a family named "Foo, Mono"
/// could not be told apart from two names.
fn fc_match_command() -> Command {
    let mut cmd = Command::new("fc-match");
    cmd.args(["monospace", "--format=%{family[0]}"]);
    cmd
}

/// Runs `cmd` ([`spawn`]) and answers what [`collect`] reads from it; `None` if it cannot
/// start.
fn ask(cmd: Command, timeout: Duration) -> Option<String> {
    collect(spawn(cmd)?, timeout)
}

/// Starts `cmd` with stdin and stderr null and stdout piped; `None` if it cannot start.
fn spawn(mut cmd: Command) -> Option<Child> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// Waits for `child` and parses its output with [`parse_family`]; `None` if it exits
/// non-zero or is still running after `timeout` (it is then killed and reaped). Its output
/// must fit the pipe's buffer, as a family name does: the output is read only once it has
/// exited.
fn collect(mut child: Child, timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::time::Instant;

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL_INTERVAL),
            // Too slow, or its state cannot be read: stop it and reap it.
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut out = Vec::new();
    child.stdout.take()?.read_to_end(&mut out).ok()?;
    parse_family(&out)
}

/// The family in `fc-match --format=%{family[0]}` output: the output, trimmed. `None` when
/// that is empty or the output is not UTF-8.
fn parse_family(stdout: &[u8]) -> Option<String> {
    let family = std::str::from_utf8(stdout).ok()?.trim();
    (!family.is_empty()).then(|| family.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sh -c script`: a stand-in for `fc-match`, so no test runs the real one.
    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[test]
    fn the_family_is_the_trimmed_output() {
        assert_eq!(
            parse_family(b"DejaVu Sans Mono").as_deref(),
            Some("DejaVu Sans Mono")
        );
        assert_eq!(
            parse_family(b"  Fira Code \n").as_deref(),
            Some("Fira Code")
        );
    }

    #[test]
    fn a_family_with_a_comma_comes_back_whole() {
        // fontconfig does not escape a comma inside a name: `%{family[0]}` of a font whose
        // family is "Foo, Mono" prints `Foo, Mono`.
        assert_eq!(parse_family(b"Foo, Mono\n").as_deref(), Some("Foo, Mono"));
    }

    #[test]
    fn empty_or_unreadable_output_is_no_answer() {
        for out in [&b""[..], b"   \n", b"\n", b"\xff\xfe"] {
            assert_eq!(parse_family(out), None, "{out:?}");
        }
    }

    #[test]
    fn the_query_is_fc_match_for_monospace() {
        let cmd = fc_match_command();
        assert_eq!(cmd.get_program(), "fc-match");
        let args: Vec<_> = cmd.get_args().collect();
        // `%{family[0]}`: the first family value whole (the typographic family), commas
        // included; `%{family}` joins every value with unescaped commas.
        assert_eq!(args, ["monospace", "--format=%{family[0]}"]);
    }

    #[test]
    fn a_successful_run_answers_its_family() {
        // What `fc-match --format=%{family[0]}` prints for a family named "Foo, Mono".
        let answer = ask(sh("printf 'Foo, Mono'"), ASK_TIMEOUT);
        assert_eq!(answer.as_deref(), Some("Foo, Mono"));
    }

    #[test]
    fn a_failed_run_is_no_answer() {
        // Output on a non-zero exit is not trusted.
        assert_eq!(ask(sh("printf 'Fake Mono'; exit 1"), ASK_TIMEOUT), None);
        assert_eq!(ask(sh("printf '  \\n'"), ASK_TIMEOUT), None, "blank output");
    }

    #[test]
    fn a_missing_program_is_no_answer() {
        let cmd = Command::new("/nonexistent/jetty-test-7f3a/fc-match");
        assert_eq!(ask(cmd, ASK_TIMEOUT), None);
    }

    #[test]
    fn a_run_past_the_timeout_is_killed_reaped_and_no_answer() {
        let child = spawn(sh("printf 'Late Mono'; exec sleep 30")).expect("sh starts");
        let pid = child.id();
        let started = std::time::Instant::now();
        assert_eq!(collect(child, Duration::from_millis(50)), None);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "gave up after {:?}",
            started.elapsed()
        );
        // Killed and reaped: no process, not even a zombie, is left under its pid.
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "process {pid} is still there"
        );
    }
}
