//! The system's monospace font: the desktop's setting (feature `desktop-settings`) and fontconfig's answer.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The families to try, in order, for the system's monospace font, asked in the background so that the wait
/// overlaps the caller's other start-up work (the font scan): the desktop's monospace font (with feature
/// `desktop-settings`: the settings portal's `monospace-font-name`, its family with its trailing style words and
/// then without them, one at a time), then the family fontconfig matches for `monospace` (`fc-match monospace
/// --format=%{family[0]}`); each name once.
///
/// [`MonospaceFamilies::ask`] starts both questions and returns at once; [`MonospaceFamilies::answer`] blocks
/// until both answered or gave up, at most [`ASK_TIMEOUT`] after `ask` (the desktop's limit, 1 s, is shorter).
/// Ask once at window start, never on the render loop's hot path. Dropped unanswered, it stops `fc-match`.
#[derive(Debug)]
pub struct MonospaceFamilies {
    /// The desktop's answer; taken by [`MonospaceFamilies::answer`].
    desktop: Option<DesktopQuery>,
    /// The running `fc-match`; `None` once collected, or when it could not start.
    fc_match: Option<Child>,
    /// When `fc-match` is given up on.
    deadline: Instant,
}

impl MonospaceFamilies {
    /// Starts asking the desktop and fontconfig.
    #[must_use]
    pub fn ask() -> Self {
        Self::ask_with(Some(DesktopQuery::start()), fc_match_command(), ASK_TIMEOUT)
    }

    /// Starts `cmd` as the fontconfig question, given up on `timeout` from now, beside `desktop`.
    fn ask_with(desktop: Option<DesktopQuery>, cmd: Command, timeout: Duration) -> Self {
        Self {
            desktop,
            fc_match: fc_match_child(cmd),
            deadline: Instant::now() + timeout,
        }
    }

    /// The families to try, in order; empty when neither source answers. `fc-match` gives no answer when it cannot
    /// start, exits non-zero, prints nothing but whitespace or output that is not UTF-8, or runs past the deadline
    /// (it is then killed and reaped).
    #[must_use]
    pub fn answer(mut self) -> Vec<String> {
        let fontconfig = self.fc_match.take().and_then(|child| {
            collect(
                child,
                self.deadline.saturating_duration_since(Instant::now()),
            )
        });
        let desktop = self
            .desktop
            .take()
            .map_or_else(Vec::new, DesktopQuery::answer);
        in_order(desktop, fontconfig)
    }
}

impl Drop for MonospaceFamilies {
    fn drop(&mut self) {
        if let Some(mut child) = self.fc_match.take() {
            // Already exited: nothing to do but reap it.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// `cmd` started ([`spawn`]); `None` when it cannot start.
#[cfg(target_os = "linux")]
fn fc_match_child(cmd: Command) -> Option<Child> {
    spawn(cmd)
}

/// Not implemented on this platform yet: fontconfig is not asked (no answer).
#[cfg(not(target_os = "linux"))]
fn fc_match_child(_cmd: Command) -> Option<Child> {
    None
}

/// The desktop's families, then fontconfig's family when it is not among them.
fn in_order(desktop: Vec<String>, fontconfig: Option<String>) -> Vec<String> {
    let mut families = desktop;
    if let Some(family) = fontconfig.filter(|f| !families.contains(f)) {
        families.push(family);
    }
    families
}

/// The desktop's monospace font, read from the settings portal.
#[cfg(all(target_os = "linux", feature = "desktop-settings"))]
use crate::desktop::MonospaceQuery as DesktopQuery;

/// Without feature `desktop-settings` the desktop is not asked: no answer.
#[cfg(not(all(target_os = "linux", feature = "desktop-settings")))]
#[derive(Debug)]
struct DesktopQuery;

#[cfg(not(all(target_os = "linux", feature = "desktop-settings")))]
impl DesktopQuery {
    fn start() -> Self {
        Self
    }

    #[expect(clippy::unused_self, reason = "the same shape as the feature's query")]
    fn answer(self) -> Vec<String> {
        Vec::new()
    }
}

/// How long after [`MonospaceFamilies::ask`] `fc-match` is given up on, and so the latest
/// [`MonospaceFamilies::answer`] returns.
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
#[cfg(test)]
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

    /// No family: no answer.
    const NONE: [&str; 0] = [];

    /// `sh -c script`: a stand-in for `fc-match`, so no test runs the real one.
    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[test]
    fn the_desktops_families_come_before_fontconfigs() {
        let desktop = vec![
            "DejaVu Sans Mono Bold".to_owned(),
            "DejaVu Sans Mono".to_owned(),
        ];
        assert_eq!(
            in_order(desktop, Some("Noto Sans Mono".to_owned())),
            [
                "DejaVu Sans Mono Bold",
                "DejaVu Sans Mono",
                "Noto Sans Mono"
            ]
        );
    }

    #[test]
    fn either_source_alone_answers() {
        assert_eq!(in_order(vec!["Hack".to_owned()], None), ["Hack"]);
        assert_eq!(
            in_order(Vec::new(), Some("Noto Sans Mono".to_owned())),
            ["Noto Sans Mono"]
        );
        assert_eq!(in_order(Vec::new(), None), NONE);
    }

    #[test]
    fn a_family_both_name_is_listed_once() {
        assert_eq!(
            in_order(vec!["Hack".to_owned()], Some("Hack".to_owned())),
            ["Hack"]
        );
    }

    #[test]
    fn the_answer_is_fontconfigs_family_after_the_desktops() {
        let asked = MonospaceFamilies::ask_with(None, sh("printf 'Foo, Mono'"), ASK_TIMEOUT);
        assert_eq!(asked.answer(), ["Foo, Mono"]);
    }

    #[test]
    fn the_limit_runs_from_ask_not_from_answer() {
        // The caller's own start-up work (the font scan) uses up the limit: `answer` then gives up
        // at once instead of waiting a fresh limit.
        let limit = Duration::from_millis(1000);
        let asked = MonospaceFamilies::ask_with(None, sh("exec sleep 30"), limit);
        std::thread::sleep(Duration::from_millis(900));
        let started = std::time::Instant::now();
        assert_eq!(asked.answer(), NONE);
        let took = started.elapsed();
        // At most the 100 ms left; a fresh limit would take at least 1000 ms.
        assert!(took < Duration::from_millis(900), "answer took {took:?}");
    }

    #[test]
    fn dropped_unanswered_it_stops_fc_match() {
        let asked = MonospaceFamilies::ask_with(None, sh("exec sleep 30"), ASK_TIMEOUT);
        let pid = asked.fc_match.as_ref().map(Child::id).expect("sh starts");
        drop(asked);
        // Killed and reaped: no process, not even a zombie, is left under its pid.
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "process {pid} is still there"
        );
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
