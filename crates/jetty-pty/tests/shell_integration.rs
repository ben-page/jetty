//! The integration scripts in real bash, zsh and fish, each with a temporary
//! `HOME` (the user's own dotfiles are never read or touched).
#![allow(clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Harness, screen, start_spec};
use jetty_core::{MarkKind, ShellMark};
use jetty_pty::{SpawnSpec, install_shell_integration, prepare_shell};
use jetty_term::TermEvent;
use tempfile::TempDir;

/// Shell start-up can be slow on a loaded machine; this only bounds a hang.
const STARTUP: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_secs(15);

/// The full path of a required dev tool, or a failure naming it.
fn program(name: &str) -> String {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| {
            panic!(
                "{name} is not on PATH; it is a required dev tool for the shell integration tests"
            )
        })
}

struct Shell {
    h: Harness,
    tmp: TempDir,
    nonce: String,
    seen: Vec<TermEvent>,
    /// The program and the environment it got before `prepare_shell`.
    program: String,
    env: Vec<(String, String)>,
}

/// Starts `name` with a temporary `HOME` holding `files`, prepared for
/// integration (`inject`) or not.
fn launch(name: &str, files: &[(&str, &str)], inject: bool) -> Shell {
    launch_with(name, files, inject, &[])
}

/// [`launch`] with `extra` set in the spec's environment; a leading `~/` in
/// a value is the temporary `HOME`.
fn launch_with(name: &str, files: &[(&str, &str)], inject: bool, extra: &[(&str, &str)]) -> Shell {
    launch_args(name, &[], files, inject, extra)
}

/// [`launch_with`] with `args` after the program (`-l` for a login shell).
fn launch_args(
    name: &str,
    args: &[&str],
    files: &[(&str, &str)],
    inject: bool,
    extra: &[(&str, &str)],
) -> Shell {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    for (rel, text) in files {
        let path = home.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, text).expect("write dotfile");
    }
    std::fs::create_dir_all(&home).expect("mkdir home");
    let dir = install_shell_integration(&tmp.path().join("si")).expect("install");
    let nonce = jetty_platform::random_nonce().expect("nonce");
    let at = |rel: &str| home.join(rel).to_str().expect("utf-8 path").to_owned();
    let mut spec = SpawnSpec {
        shell: std::iter::once(program(name))
            .chain(args.iter().map(|a| (*a).to_owned()))
            .collect(),
        cwd: Some(at("")),
        cols: 80,
        rows: 24,
        scrollback: 1000,
        kitty_keyboard: false,
        env: vec![
            ("HOME".into(), at("")),
            ("XDG_CONFIG_HOME".into(), at(".config")),
            ("XDG_DATA_HOME".into(), at(".local/share")),
            ("XDG_STATE_HOME".into(), at(".local/state")),
            ("XDG_CACHE_HOME".into(), at(".cache")),
            ("HISTFILE".into(), at(".history")),
            ("LC_ALL".into(), "C.UTF-8".into()),
        ],
    };
    spec.env
        .retain(|(k, _)| k != "ZDOTDIR" && k != "XDG_DATA_DIRS");
    for (k, v) in extra {
        let v = v.strip_prefix("~/").map_or_else(|| (*v).to_owned(), at);
        spec.env.push(((*k).to_owned(), v));
    }
    let env = spec.env.clone();
    let base = |k: &str| match k {
        "ZDOTDIR" | "XDG_DATA_DIRS" => None,
        _ => std::env::var(k).ok(),
    };
    prepare_shell(&mut spec, Some(&dir), Some(&nonce), inject, &base);
    Shell {
        h: start_spec(spec),
        tmp,
        nonce,
        seen: Vec::new(),
        program: program(name),
        env,
    }
}

impl Shell {
    fn path(&self) -> &Path {
        self.tmp.path()
    }

    /// What `-c script` prints in the same shell started without
    /// integration, with `ZDOTDIR` and `XDG_DATA_DIRS` really unset.
    fn baseline(&self, script: &str) -> String {
        let out = std::process::Command::new(&self.program)
            .args(["-c", script])
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .env_remove("ZDOTDIR")
            .env_remove("XDG_DATA_DIRS")
            .output()
            .expect("run baseline shell");
        assert!(out.status.success(), "baseline: {out:?}");
        String::from_utf8(out.stdout)
            .expect("utf-8")
            .trim_end()
            .to_owned()
    }

    /// A mark of `kind` carrying this terminal's nonce.
    fn authentic(&self, kind: MarkKind) -> TermEvent {
        TermEvent::Shell(ShellMark {
            kind,
            nonce: Some(self.nonce.clone()),
        })
    }

    fn is_authentic(&self, ev: &TermEvent, want: impl Fn(&MarkKind) -> bool) -> bool {
        matches!(ev, TermEvent::Shell(m) if m.nonce.as_deref() == Some(self.nonce.as_str()) && want(&m.kind))
    }

    /// Collects events until one at index `from` or later satisfies `pred`;
    /// returns its index.
    fn wait_event(
        &mut self,
        what: &str,
        from: usize,
        timeout: Duration,
        pred: impl Fn(&Self, &TermEvent) -> bool,
    ) -> usize {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(i) = self.seen[from..].iter().position(|e| pred(self, e)) {
                return from + i;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.h.events.recv_timeout(left) {
                Ok(ev) => self.seen.extend(ev),
                Err(e) => panic!(
                    "{e} waiting for {what}; events: {:?}\nscreen:\n{}",
                    self.seen,
                    screen(&*self.h.io)
                ),
            }
        }
    }

    /// Waits for the first authentic prompt.
    fn wait_prompt(&mut self) {
        self.wait_event("the first prompt", 0, STARTUP, |s, e| {
            s.is_authentic(e, |k| *k == MarkKind::PromptStart)
        });
    }

    /// Types `line`, waits for its authentic end mark and the next prompt,
    /// and returns the events from typing to that prompt.
    fn run(&mut self, line: &str) -> Vec<TermEvent> {
        let from = self.seen.len();
        self.h.io.write(format!("{line}\r").into_bytes());
        let end = self.wait_event(&format!("the end of {line:?}"), from, STEP, |s, e| {
            s.is_authentic(e, |k| matches!(k, MarkKind::CommandEnd { .. }))
        });
        let prompt = self.wait_event(&format!("the prompt after {line:?}"), end, STEP, |s, e| {
            s.is_authentic(e, |k| *k == MarkKind::PromptStart)
        });
        self.seen[from..=prompt].to_vec()
    }

    /// Waits until a screen line, trailing blanks trimmed, equals `want`.
    fn wait_line(&self, want: &str) {
        self.wait_screen(&format!("a line {want:?}"), |s| {
            s.lines().any(|l| l.trim_end() == want)
        });
    }

    fn wait_text(&self, want: &str) {
        self.wait_screen(&format!("{want:?} on screen"), |s| s.contains(want));
    }

    fn wait_screen(&self, what: &str, cond: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + STEP;
        while Instant::now() < deadline {
            if cond(&screen(&*self.h.io)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "timed out waiting for {what}; screen:\n{}",
            screen(&*self.h.io)
        );
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.h.io.kill();
    }
}

fn str_of(p: &Path) -> &str {
    p.to_str().expect("utf-8 path")
}

#[test]
fn bash_reports_commands_exit_codes_and_cwd() {
    let mut sh = launch("bash", &[(".bashrc", "PS1='$ '\n")], true);
    sh.wait_prompt();
    let target: PathBuf = sh.path().join("a b").join("é%;");
    std::fs::create_dir_all(&target).expect("mkdir target");
    let cd = format!("cd \"{}\"", str_of(&target));
    let ev = sh.run(&cd);
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine(cd.clone()))),
        "{ev:?}"
    );
    // The script reports `$HOSTNAME`, which names this machine.
    let host = jetty_platform::host_name();
    assert!(
        sh.seen
            .iter()
            .any(|e| matches!(e, TermEvent::Cwd { host: h, path }
            if path == str_of(&target)
                && jetty_term::is_local_host(h, host.as_deref()))),
        "{:?}",
        sh.seen
    );

    let ev = sh.run("false");
    for kind in [
        MarkKind::CommandLine("false".into()),
        MarkKind::CommandStart,
        MarkKind::CommandEnd { exit: Some(1) },
        MarkKind::PromptStart,
    ] {
        assert!(
            ev.contains(&sh.authentic(kind.clone())),
            "{kind:?} in {ev:?}"
        );
    }
    // E comes before C, and D after C.
    let pos = |k: MarkKind| ev.iter().position(|e| *e == sh.authentic(k.clone()));
    assert!(pos(MarkKind::CommandLine("false".into())) < pos(MarkKind::CommandStart));
    assert!(pos(MarkKind::CommandStart) < pos(MarkKind::CommandEnd { exit: Some(1) }));
}

#[test]
fn bash_keeps_user_prompt_command_and_status() {
    let rc = "PROMPT_COMMAND='echo PC-RAN'\nPS1='[$?]\\$ '\nalias jj='echo RC-OK'\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("jj");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(0) })));
    sh.wait_line("RC-OK");
    let ev = sh.run("false");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })));
    sh.wait_line("PC-RAN");
    sh.wait_text("[1]$");
}

#[test]
fn bash_ignorespace_never_reports_the_previous_command() {
    let rc = "HISTCONTROL=ignorespace\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("echo a");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("echo a".into()))),
        "{ev:?}"
    );
    // A subshell line goes into history without the DEBUG trap firing in
    // the shell itself, so it gets no marks; it must not be reported later.
    let from = sh.seen.len();
    sh.h.io.write(b"(true)\r".to_vec());
    sh.wait_event("the prompt after (true)", from, STEP, |s, e| {
        s.is_authentic(e, |k| *k == MarkKind::PromptStart)
    });
    let ev = sh.run(" echo b");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert!(
        !ev.iter().any(|e| matches!(
            e,
            TermEvent::Shell(ShellMark {
                kind: MarkKind::CommandLine(_),
                ..
            })
        )),
        "{ev:?}"
    );
}

#[test]
fn bash_children_do_not_inherit_the_nonce() {
    let mut sh = launch("bash", &[(".bashrc", "PS1='$ '\n")], true);
    sh.wait_prompt();
    sh.run("env | grep -c JETTY_SHELL_INTEGRATION_NONCE");
    sh.wait_line("0");
}

#[test]
fn zsh_reports_commands_and_restores_zdotdir() {
    let rc = "PS1='%# '\nalias jj='echo RC-OK'\n";
    let mut sh = launch("zsh", &[(".zshrc", rc)], true);
    sh.wait_prompt();
    sh.run("jj");
    sh.wait_line("RC-OK");
    sh.run("print -r -- ${ZDOTDIR-unset}");
    sh.wait_line("unset");
    let ev = sh.run("false");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("false".into()))),
        "{ev:?}"
    );
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })),
        "{ev:?}"
    );
}

#[test]
fn fish_reports_commands_and_restores_xdg_data_dirs() {
    let mut sh = launch("fish", &[(".config/fish/config.fish", "")], true);
    sh.wait_prompt();
    // Without other configuration this is `1` (unset stays unset). A system
    // `vendor_conf.d` (such as flatpak's) may set XDG_DATA_DIRS in every
    // fish, so compare with a fish that never had the integration dir.
    let show = "set -q XDG_DATA_DIRS; echo $status; string join : -- $XDG_DATA_DIRS";
    let want = sh.baseline(show);
    assert!(!want.contains("si/fish"), "{want}");
    let want = want.replace('\n', " ");
    sh.run(&format!(
        "if test (begin; {show}; end | string join ' ') = '{want}'; echo SAME; else; echo DIFFERENT; end"
    ));
    sh.wait_line("SAME");
    sh.run("set -q JETTY_FISH_XDG_DATA_DIR JETTY_FISH_XDG_DATA_DIRS_UNSET JETTY_SHELL_INTEGRATION_NONCE; echo $status");
    sh.wait_line("3");
    let ev = sh.run("false");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("false".into()))),
        "{ev:?}"
    );
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })),
        "{ev:?}"
    );
}

#[test]
fn bash_chains_an_existing_debug_trap_under_set_u() {
    // The user's trap marks the probe command before it runs; the probe's
    // own expansion then shows whether the trap saw it.
    let rc = "set -u\nPS1='$ '\ntrap '[[ $BASH_COMMAND == \"echo probe\"* ]] && SEEN=yes' DEBUG\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("echo probe ${SEEN-no}");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("echo probe ${SEEN-no}".into()))),
        "{ev:?}"
    );
    sh.wait_line("probe yes");
    let ev = sh.run("false");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })));
    let screen = screen(&*sh.h.io);
    assert!(!screen.contains("unbound"), "{screen}");
}

#[test]
fn bash_survives_set_e() {
    // Commands that leave $? non-zero without tripping errexit must not
    // make the integration's own hooks trip it (with and without a user
    // DEBUG trap to chain).
    for trap in ["", "trap 'true' DEBUG\n"] {
        let rc = format!("set -e\nPS1='[$?]$ '\n{trap}");
        let mut sh = launch("bash", &[(".bashrc", &rc)], true);
        sh.wait_prompt();
        for line in ["[[ -f nofile ]] && cat nofile", "! true"] {
            let ev = sh.run(line);
            assert!(
                ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })),
                "{trap:?} {line:?}: {ev:?}"
            );
        }
        sh.wait_text("[1]$");
        sh.run("echo alive");
        sh.wait_line("alive");
    }
}

/// Two empty lines must mark no command; then `true` marks exactly one
/// start and a clean end, both authentic.
fn assert_empty_prompts_are_not_commands(rc: &str) {
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    for _ in 0..2 {
        let from = sh.seen.len();
        sh.h.io.write(b"\r".to_vec());
        let prompt = sh.wait_event("the prompt after an empty line", from, STEP, |s, e| {
            s.is_authentic(e, |k| *k == MarkKind::PromptStart)
        });
        let ev = &sh.seen[from..=prompt];
        assert!(
            !ev.iter()
                .any(|e| sh.is_authentic(e, |k| *k == MarkKind::CommandStart)),
            "an empty line marked a command: {ev:?}"
        );
    }
    let ev = sh.run("true");
    let starts = ev
        .iter()
        .filter(|e| **e == sh.authentic(MarkKind::CommandStart))
        .count();
    assert_eq!(starts, 1, "{ev:?}");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(0) })),
        "{ev:?}"
    );
}

#[test]
fn bash_extdebug_prompt_is_not_a_command() {
    assert_empty_prompts_are_not_commands("shopt -s extdebug\n");
}

#[test]
fn bash_set_t_prompt_is_not_a_command() {
    assert_empty_prompts_are_not_commands("set -T\n");
}

#[test]
fn bash_extdebug_skipping_trap_does_not_hang() {
    // Under extdebug a non-zero DEBUG trap skips the command: the script
    // chains the user's trap, so `echo alive` is skipped (never printed) and
    // the shell reaches its next prompt. (`set -e` plus a failing user trap
    // ends bash itself, with or without Jetty, so the errexit half is covered
    // by `bash_survives_set_e`.)
    let rc = "shopt -s extdebug\ntrap '[[ $BASH_COMMAND != \"echo alive\"* ]]' DEBUG\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    sh.run("echo alive");
    let shown = screen(&*sh.h.io);
    assert!(
        !shown.lines().any(|l| l.trim_end() == "alive"),
        "the trap skipped the command: {shown}"
    );
}

#[test]
fn bash_bind_x_is_not_a_command() {
    // A `bind -x` binding (fzf's Ctrl-R/Ctrl-T) runs at the prompt; it must
    // not mark a command, and the line typed after it must get its own E and C.
    let rc = "PS1='$ '\nbind -x '\"\\C-t\": BOUND=yes'\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let line = "echo hi ${BOUND-no}";
    let from = sh.seen.len();
    sh.h.io.write(format!("\x14{line}\r").into_bytes());
    let end = sh.wait_event("the end of the line", from, STEP, |s, e| {
        s.is_authentic(e, |k| matches!(k, MarkKind::CommandEnd { .. }))
    });
    sh.wait_line("hi yes");
    let ev = &sh.seen[from..=end];
    let starts: Vec<usize> = (0..ev.len())
        .filter(|&i| ev[i] == sh.authentic(MarkKind::CommandStart))
        .collect();
    assert_eq!(starts.len(), 1, "{ev:?}");
    let text = ev
        .iter()
        .position(|e| *e == sh.authentic(MarkKind::CommandLine(line.into())));
    assert!(text.is_some_and(|t| t < starts[0]), "{ev:?}");
}

#[test]
fn bash_history_baseline_follows_the_users_prompt_command() {
    // The shared-history idiom reads other sessions' lines into history
    // from PROMPT_COMMAND; an ignored line typed next must not be reported
    // as one of them.
    let rc = "HISTCONTROL=ignorespace\nPS1='$ '\n\
              PROMPT_COMMAND='echo from-other-session >> \"$HISTFILE\"; history -n'\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run(" echo secret");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert!(
        !ev.iter().any(|e| matches!(
            e,
            TermEvent::Shell(ShellMark {
                kind: MarkKind::CommandLine(_),
                ..
            })
        )),
        "{ev:?}"
    );
}

#[test]
fn bash_startup_files_do_not_see_the_nonce() {
    // Whatever .bashrc starts (exec tmux, keychain) must not inherit it.
    let rc = "env > \"$HOME/rc-env\"\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let env = std::fs::read_to_string(sh.path().join("home/rc-env")).expect("rc-env");
    assert!(env.contains("JETTY_SHELL_INTEGRATION_DIR="), "{env}");
    assert!(!env.contains("JETTY_SHELL_INTEGRATION_NONCE"), "{env}");
}

#[test]
fn zsh_keeps_a_zdotdir_setup_and_nounset() {
    let rc =
        "setopt nounset\nPS1='%# '\nalias jj='echo ZRC-OK'\nprecmd() { print -r -- \"P=$?\" }\n";
    let mut sh = launch_with(
        "zsh",
        &[
            (".config/zsh/.zshenv", "export FROM_ZSHENV=yes\n"),
            (".config/zsh/.zshrc", rc),
        ],
        true,
        &[("ZDOTDIR", "~/.config/zsh")],
    );
    sh.wait_prompt();
    sh.run("jj");
    sh.wait_line("ZRC-OK");
    let ev = sh.run("false");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })));
    // The user's own precmd still sees the command's status.
    sh.wait_line("P=1");
    let want = format!("{}/home/.config/zsh", str_of(sh.path()));
    sh.run("print -r -- Z=$ZDOTDIR E=$FROM_ZSHENV ${+JETTY_ZSH_ZDOTDIR}");
    sh.wait_line(&format!("Z={want} E=yes 0"));
    let screen = screen(&*sh.h.io);
    assert!(!screen.contains("parameter not set"), "{screen}");
}

/// Whether `ev` holds a command-line (E) mark carrying `nonce` (fish also
/// sends its own, without one).
fn has_command_line(ev: &[TermEvent], nonce: &str) -> bool {
    ev.iter().any(|e| {
        matches!(
            e,
            TermEvent::Shell(ShellMark {
                kind: MarkKind::CommandLine(_),
                nonce: Some(n),
            }) if n == nonce
        )
    })
}

#[test]
fn zsh_hist_ignore_space_is_not_reported() {
    // The user kept the line out of history on purpose.
    let rc = "setopt hist_ignore_space\nPS1='%# '\n";
    let mut sh = launch("zsh", &[(".zshrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run(" echo secret-pw");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert!(!has_command_line(&ev, &sh.nonce), "{ev:?}");
    let ev = sh.run("echo kept");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("echo kept".into()))),
        "{ev:?}"
    );
}

#[test]
fn fish_leading_space_is_not_reported() {
    // fish keeps a line that starts with a space out of history.
    let mut sh = launch("fish", &[(".config/fish/config.fish", "")], true);
    sh.wait_prompt();
    let ev = sh.run(" echo secret-pw");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert!(!has_command_line(&ev, &sh.nonce), "{ev:?}");
    let ev = sh.run("echo kept");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandLine("echo kept".into()))),
        "{ev:?}"
    );
}

#[test]
fn zsh_children_do_not_inherit_the_nonce() {
    // Under `setopt allexport` in the user's .zshenv every assignment after
    // it is exported, the integration's own shell variables included.
    for zshenv in ["", "setopt allexport\n"] {
        let files = [(".zshenv", zshenv), (".zshrc", "PS1='%# '\n")];
        let mut sh = launch("zsh", &files, true);
        sh.wait_prompt();
        let nonce = sh.nonce.clone();
        sh.run(&format!("print -r -- N=$(env | grep -c {nonce})"));
        sh.wait_screen("the count", |s| s.lines().any(|l| l.starts_with("N=")));
        let screen = screen(&*sh.h.io);
        assert!(
            screen.lines().any(|l| l.trim_end() == "N=0"),
            ".zshenv {zshenv:?}: {screen}"
        );
    }
}

#[test]
fn zsh_startup_files_do_not_see_the_nonce() {
    // Whatever .zshenv or .zshrc starts must not inherit it.
    let files = [
        (".zshenv", "env > \"$HOME/zshenv-env\"\n"),
        (".zshrc", "env > \"$HOME/zshrc-env\"\nPS1='%# '\n"),
    ];
    let mut sh = launch("zsh", &files, true);
    sh.wait_prompt();
    for file in ["zshenv-env", "zshrc-env"] {
        let env = std::fs::read_to_string(sh.path().join("home").join(file)).expect(file);
        assert!(
            env.contains("JETTY_SHELL_INTEGRATION_DIR="),
            "{file}: {env}"
        );
        assert!(!env.contains(&sh.nonce), "{file} saw the nonce: {env}");
    }
}

#[test]
fn integration_off_leaves_bash_untouched() {
    let rc = "PS1='RDY$ '\nalias jj='echo RC-OK'\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], false);
    sh.wait_text("RDY$");
    sh.h.io.write(b"jj\r".to_vec());
    sh.wait_line("RC-OK");
    sh.h.io.write(b"false\r".to_vec());
    sh.wait_screen("a third prompt", |s| s.matches("RDY$").count() >= 3);
    while let Ok(ev) = sh.h.events.try_recv() {
        sh.seen.extend(ev);
    }
    assert!(
        !sh.seen
            .iter()
            .any(|e| matches!(e, TermEvent::Shell(m) if m.nonce.is_some())),
        "{:?}",
        sh.seen
    );
}

/// The command-line (E) texts in `ev` carrying `nonce`.
fn command_lines(ev: &[TermEvent], nonce: &str) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            TermEvent::Shell(ShellMark {
                kind: MarkKind::CommandLine(text),
                nonce: Some(n),
            }) if n == nonce => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn bash_ignoredups_reports_a_repeated_command() {
    let rc = "HISTCONTROL=ignoredups\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    for _ in 0..2 {
        let ev = sh.run("echo hi");
        assert_eq!(command_lines(&ev, &sh.nonce), ["echo hi"], "{ev:?}");
    }
}

#[test]
fn bash_erasedups_reports_a_repeated_command() {
    // erasedups drops the older copy, so the history number stays put even
    // when the repeat is not of the line right before it.
    let rc = "HISTCONTROL=erasedups\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    for line in ["echo a", "echo b", "echo a", "echo a"] {
        let ev = sh.run(line);
        assert_eq!(command_lines(&ev, &sh.nonce), [line], "{ev:?}");
    }
}

#[test]
fn bash_ignoreboth_never_reports_a_leading_space_repeat() {
    // A leading-space line leaves the history number unchanged just as a
    // repeat does; under ignorespace the two can't be told apart.
    let rc = "HISTCONTROL=ignoreboth\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("echo hi");
    assert_eq!(command_lines(&ev, &sh.nonce), ["echo hi"], "{ev:?}");
    let ev = sh.run(" echo hi");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert_eq!(command_lines(&ev, &sh.nonce), [] as [&str; 0], "{ev:?}");
}

#[test]
fn bash_ignoredups_never_reports_a_longer_previous_command() {
    // HISTIGNORE keeps `echo` out of history, and it is only the start of
    // the newest entry's first command: it is not a repeat.
    let rc = "HISTCONTROL=ignoredups\nHISTIGNORE=echo\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("echo hi");
    assert_eq!(command_lines(&ev, &sh.nonce), ["echo hi"], "{ev:?}");
    let ev = sh.run("echo");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert_eq!(command_lines(&ev, &sh.nonce), [] as [&str; 0], "{ev:?}");
}

#[test]
fn bash_without_ignoredups_never_reports_an_unsaved_line() {
    // Without a dups setting an unchanged history number means the line
    // was kept out (here by HISTIGNORE), even when it begins the newest
    // entry.
    let rc = "HISTCONTROL=\nHISTIGNORE=echo\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("echo; true");
    assert_eq!(command_lines(&ev, &sh.nonce), ["echo; true"], "{ev:?}");
    let ev = sh.run("echo");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert_eq!(command_lines(&ev, &sh.nonce), [] as [&str; 0], "{ev:?}");
}

#[test]
fn bash_ignoredups_never_reports_a_histignore_line() {
    // HISTIGNORE keeps the second line out of history; it begins with the
    // newest entry, but the user did not run that entry again.
    let rc = "HISTCONTROL=ignoredups\nHISTIGNORE='*secret*'\nPS1='$ '\n";
    let mut sh = launch("bash", &[(".bashrc", rc)], true);
    sh.wait_prompt();
    let ev = sh.run("true");
    assert_eq!(command_lines(&ev, &sh.nonce), ["true"], "{ev:?}");
    let ev = sh.run("true && echo secret");
    assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
    assert_eq!(command_lines(&ev, &sh.nonce), [] as [&str; 0], "{ev:?}");
}

#[test]
fn bash_ignoredups_with_history_off_never_reports_a_repeat() {
    // With history off nothing is added, so an unchanged number says
    // nothing about the line typed; the newest entry is the loaded file's.
    let rc = "HISTCONTROL=ignoredups\nset +o history\nPS1='$ '\n";
    let files = [(".bashrc", rc), (".history", "ls; true\n")];
    let mut sh = launch("bash", &files, true);
    sh.wait_prompt();
    for _ in 0..2 {
        let ev = sh.run("ls");
        assert!(ev.contains(&sh.authentic(MarkKind::CommandStart)), "{ev:?}");
        assert_eq!(command_lines(&ev, &sh.nonce), [] as [&str; 0], "{ev:?}");
    }
}

/// A two-line `for` loop holding `\`, `;`, a newline and a control
/// character escape in `shell`'s syntax.
fn escapes_line(shell: &str) -> &'static str {
    match shell {
        "fish" => "for i in 1\necho 'a\\b;c' \\x01; end",
        _ => "for i in 1\ndo echo 'a\\b;c' $'\\x01'; done",
    }
}

/// Runs [`escapes_line`] in `sh` and checks the E text is the line typed.
fn check_escapes_round_trip(mut sh: Shell, shell: &str) {
    sh.wait_prompt();
    let line = escapes_line(shell);
    let ev = sh.run(line);
    assert_eq!(command_lines(&ev, &sh.nonce), [line], "{ev:?}");
}

#[test]
fn bash_e_text_round_trips_escapes() {
    // lithist keeps the loop's newline in history (cmdhist alone joins
    // the lines with `;`).
    let rc = "shopt -s lithist\nPS1='$ '\nPS2='> '\n";
    check_escapes_round_trip(launch("bash", &[(".bashrc", rc)], true), "bash");
}

#[test]
fn zsh_e_text_round_trips_escapes() {
    let rc = "PS1='%# '\nPS2='> '\n";
    check_escapes_round_trip(launch("zsh", &[(".zshrc", rc)], true), "zsh");
}

#[test]
fn fish_e_text_round_trips_escapes() {
    let files = [(".config/fish/config.fish", "")];
    check_escapes_round_trip(launch("fish", &files, true), "fish");
}

/// `true; false && true` gives exactly one E (the whole line) and one C.
fn check_multi_command_line(mut sh: Shell) {
    sh.wait_prompt();
    let line = "true; false && true";
    let ev = sh.run(line);
    assert_eq!(command_lines(&ev, &sh.nonce), [line], "{ev:?}");
    let starts = ev
        .iter()
        .filter(|e| **e == sh.authentic(MarkKind::CommandStart))
        .count();
    assert_eq!(starts, 1, "{ev:?}");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })),
        "{ev:?}"
    );
}

#[test]
fn bash_multi_command_line_is_one_command() {
    check_multi_command_line(launch("bash", &[(".bashrc", "PS1='$ '\n")], true));
}

#[test]
fn zsh_multi_command_line_is_one_command() {
    check_multi_command_line(launch("zsh", &[(".zshrc", "PS1='%# '\n")], true));
}

#[test]
fn fish_multi_command_line_is_one_command() {
    let files = [(".config/fish/config.fish", "")];
    check_multi_command_line(launch("fish", &files, true));
}

#[test]
fn bash_login_path_hides_the_nonce() {
    // `bash -l` reads ~/.bash_profile (not ~/.bashrc), with the nonce
    // already out of the environment.
    let profile =
        "echo \"${JETTY_SHELL_INTEGRATION_NONCE-unset}\" > \"$HOME/profile-nonce\"\nPS1='$ '\n";
    let files = [
        (".bash_profile", profile),
        (".bashrc", "echo bashrc-ran > \"$HOME/bashrc-ran\"\n"),
    ];
    let mut sh = launch_args("bash", &["-l"], &files, true, &[]);
    sh.wait_prompt();
    let seen =
        std::fs::read_to_string(sh.path().join("home/profile-nonce")).expect("profile-nonce");
    assert_eq!(seen.trim_end(), "unset");
    assert!(!sh.path().join("home/bashrc-ran").exists());
    let ev = sh.run("false");
    assert_eq!(command_lines(&ev, &sh.nonce), ["false"], "{ev:?}");
    assert!(
        ev.contains(&sh.authentic(MarkKind::CommandEnd { exit: Some(1) })),
        "{ev:?}"
    );
}
