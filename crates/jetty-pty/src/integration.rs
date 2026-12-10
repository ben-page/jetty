//! Shell integration: the embedded bash, zsh and fish scripts, their
//! installation into a private directory, and the argv/environment rewrite
//! that makes a shell load them without touching the user's dotfiles.
//!
//! The scripts report prompts, commands and exit codes with OSC 133/633 marks
//! that carry a per-terminal nonce, and the folder with OSC 7. Each script
//! restores the variables injected here, so the shell's own children see the
//! environment exactly as it was.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::{PtyError, SpawnSpec};

/// Carries the terminal's nonce to the scripts (which unexport it).
const NONCE_VAR: &str = "JETTY_SHELL_INTEGRATION_NONCE";
/// The installed script directory, for the scripts and for manual loading.
const DIR_VAR: &str = "JETTY_SHELL_INTEGRATION_DIR";

/// The bash script, relative to the integration directory.
const BASH_RC: &str = "bash/jetty.bash";
/// The `ZDOTDIR` zsh is pointed at, relative to the integration directory.
const ZSH_DIR: &str = "zsh";
/// The `XDG_DATA_DIRS` entry fish is given, relative to the integration
/// directory; fish loads `<entry>/fish/vendor_conf.d/*.fish`.
const FISH_DATA_DIR: &str = "fish";
/// `XDG_DATA_DIRS` when unset, per the XDG base directory specification.
const XDG_DATA_DIRS_DEFAULT: &str = "/usr/local/share:/usr/share";

/// Every embedded script: its path under the integration directory and text.
const SCRIPTS: &[(&str, &str)] = &[
    (
        BASH_RC,
        include_str!("../shell-integration/bash/jetty.bash"),
    ),
    (
        "zsh/.zshenv",
        include_str!("../shell-integration/zsh/.zshenv"),
    ),
    (
        "zsh/jetty-integration.zsh",
        include_str!("../shell-integration/zsh/jetty-integration.zsh"),
    ),
    (
        "fish/fish/vendor_conf.d/jetty-shell-integration.fish",
        include_str!("../shell-integration/fish/fish/vendor_conf.d/jetty-shell-integration.fish"),
    ),
];

/// A shell Jetty has an integration script for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    /// GNU bash (4.4 or newer for marks).
    Bash,
    /// zsh.
    Zsh,
    /// fish.
    Fish,
}

impl ShellKind {
    /// The kind of `program`, judged by its file name with any leading `-`
    /// (a login shell's `argv[0]`) removed: exactly `bash`, `zsh` or `fish`.
    #[must_use]
    pub fn detect(program: &str) -> Option<ShellKind> {
        match base_name(program) {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }
}

/// `program`'s file name without a leading `-`.
fn base_name(program: &str) -> &str {
    let name = program.rsplit('/').next().unwrap_or(program);
    name.strip_prefix('-').unwrap_or(name)
}

/// Whether [`prepare_shell`] rewrote the shell to load its script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Injected {
    /// The shell will load the integration script of this kind.
    Yes(ShellKind),
    /// The shell was left as it was.
    No,
}

/// A directory holding the installed integration scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationDir(PathBuf);

impl IntegrationDir {
    /// The directory's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Writes the embedded scripts under `dir` (directories mode 0700, files mode
/// 0600), each through a temporary file renamed into place. Existing files
/// are replaced, so an upgraded server never serves old scripts.
///
/// # Errors
/// [`PtyError::Install`] naming the path that could not be written.
pub fn install_shell_integration(dir: &Path) -> Result<IntegrationDir, PtyError> {
    let err = |op, path: &Path| {
        let path = path.to_path_buf();
        move |source| PtyError::Install { op, path, source }
    };
    jetty_platform::create_private_dir_all(dir).map_err(err("create directory", dir))?;
    for (rel, text) in SCRIPTS {
        let path = dir.join(rel);
        let parent = path.parent().unwrap_or(dir);
        jetty_platform::create_private_dir_all(parent).map_err(err("create directory", parent))?;
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
        write_private(&tmp, text).map_err(err("write", &tmp))?;
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(err("rename into place", &path)(e));
        }
    }
    Ok(IntegrationDir(dir.to_path_buf()))
}

/// Writes `text` to a new mode-0600 file at `path`. Whatever a stale run left
/// there is removed first and the file is created exclusively (`O_EXCL`), so a
/// symlink or hard link at `path` is replaced, never written through.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = jetty_platform::create_new_private_file(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Prepares `spec` for shell integration.
///
/// Always sets `JETTY_SHELL_INTEGRATION_NONCE` (when `nonce` is given) and
/// `JETTY_SHELL_INTEGRATION_DIR` (when `dir` is given and its path is UTF-8),
/// replacing same-named entries already in `spec.env`. When `inject` is true,
/// `dir` is set, `spec.shell[0]` is bash, zsh or fish and its arguments are
/// only `-l`, `--login` or `-i`, it also rewrites the program's argv or
/// environment so the shell loads its script:
///
/// - bash: `[program, "--rcfile", <dir>/bash/jetty.bash]` with
///   `JETTY_BASH_INJECT=1`, and `JETTY_BASH_LOGIN=1` for a login shell (the
///   script then reads the login files instead of `~/.bashrc`);
/// - zsh: `ZDOTDIR=<dir>/zsh`, remembering a set `ZDOTDIR` in
///   `JETTY_ZSH_ZDOTDIR`;
/// - fish: `<dir>/fish` prepended to `XDG_DATA_DIRS` (or its default), named
///   in `JETTY_FISH_XDG_DATA_DIR`, with `JETTY_FISH_XDG_DATA_DIRS_UNSET=1`
///   when it was unset or empty.
///
/// `base_env` reads the environment the child inherits (the server's own),
/// for the original `ZDOTDIR` and `XDG_DATA_DIRS` when `spec.env` does not
/// set them.
pub fn prepare_shell(
    spec: &mut SpawnSpec,
    dir: Option<&IntegrationDir>,
    nonce: Option<&str>,
    inject: bool,
    base_env: &dyn Fn(&str) -> Option<String>,
) -> Injected {
    if let Some(nonce) = nonce {
        set_env(spec, NONCE_VAR, nonce);
    }
    let Some(dir) = dir.and_then(|d| d.path().to_str()) else {
        return Injected::No;
    };
    set_env(spec, DIR_VAR, dir);
    let Some((program, args)) = spec.shell.split_first() else {
        return Injected::No;
    };
    let safe = args
        .iter()
        .all(|a| matches!(a.as_str(), "-l" | "--login" | "-i"));
    let Some(kind) = ShellKind::detect(program).filter(|_| inject && safe) else {
        return Injected::No;
    };
    let login = args.iter().any(|a| a == "-l" || a == "--login");
    let original = |spec: &SpawnSpec, key: &str| {
        spec.env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| base_env(key))
    };
    match kind {
        ShellKind::Bash => {
            spec.shell = vec![
                program.clone(),
                "--rcfile".into(),
                format!("{dir}/{BASH_RC}"),
            ];
            set_env(spec, "JETTY_BASH_INJECT", "1");
            if login {
                set_env(spec, "JETTY_BASH_LOGIN", "1");
            }
        }
        ShellKind::Zsh => {
            if let Some(zdotdir) = original(spec, "ZDOTDIR") {
                set_env(spec, "JETTY_ZSH_ZDOTDIR", &zdotdir);
            }
            set_env(spec, "ZDOTDIR", &format!("{dir}/{ZSH_DIR}"));
        }
        ShellKind::Fish => {
            let ours = format!("{dir}/{FISH_DATA_DIR}");
            let dirs = original(spec, "XDG_DATA_DIRS").filter(|d| !d.is_empty());
            if dirs.is_none() {
                set_env(spec, "JETTY_FISH_XDG_DATA_DIRS_UNSET", "1");
            }
            let rest = dirs.as_deref().unwrap_or(XDG_DATA_DIRS_DEFAULT);
            set_env(spec, "XDG_DATA_DIRS", &format!("{ours}:{rest}"));
            set_env(spec, "JETTY_FISH_XDG_DATA_DIR", &ours);
        }
    }
    Injected::Yes(kind)
}

/// Sets `key=value` in `spec.env`, removing any earlier entries for `key`.
fn set_env(spec: &mut SpawnSpec, key: &str, value: &str) {
    spec.env.retain(|(k, _)| k != key);
    spec.env.push((key.to_owned(), value.to_owned()));
}

/// Wraps `command` so the user's `shell` starts it as a login shell, picking
/// up the `PATH` its login files set: `<shell> -l -c 'exec "$@"' jetty
/// <command>…` for bash, zsh and sh, `<shell> -l -c 'exec $argv' <command>…`
/// for fish. Arguments pass positionally, never through shell parsing. Any
/// other shell (or an empty `shell` or `command`) gives `command` unchanged.
#[must_use]
pub fn wrap_in_shell(shell: &[String], command: &[String]) -> Vec<String> {
    let Some(program) = shell.first().filter(|_| !command.is_empty()) else {
        return command.to_vec();
    };
    let head: &[&str] = match base_name(program) {
        "bash" | "zsh" | "sh" => &["-l", "-c", "exec \"$@\"", "jetty"],
        "fish" => &["-l", "-c", "exec $argv"],
        _ => return command.to_vec(),
    };
    std::iter::once(program.clone())
        .chain(head.iter().map(|s| (*s).to_owned()))
        .chain(command.iter().cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    fn spec(shell: &[&str]) -> SpawnSpec {
        SpawnSpec {
            shell: s(shell),
            ..SpawnSpec::default()
        }
    }

    fn dir() -> IntegrationDir {
        IntegrationDir(PathBuf::from("/run/j/si"))
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    /// The single value of `key` in `spec.env`; panics on duplicates.
    fn env<'a>(spec: &'a SpawnSpec, key: &str) -> Option<&'a str> {
        let all: Vec<&str> = spec
            .env
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect();
        assert!(all.len() <= 1, "{key} set {} times: {all:?}", all.len());
        all.first().copied()
    }

    fn prepare(spec: &mut SpawnSpec, base: &dyn Fn(&str) -> Option<String>) -> Injected {
        prepare_shell(spec, Some(&dir()), Some(NONCE), true, base)
    }

    #[test]
    fn detect_shell_kinds() {
        assert_eq!(ShellKind::detect("/usr/bin/bash"), Some(ShellKind::Bash));
        assert_eq!(ShellKind::detect("-zsh"), Some(ShellKind::Zsh));
        assert_eq!(ShellKind::detect("fish"), Some(ShellKind::Fish));
        assert_eq!(ShellKind::detect("bash5"), None);
        assert_eq!(ShellKind::detect("/bin/sh"), None);
        assert_eq!(ShellKind::detect("nu"), None);
    }

    #[test]
    fn prepare_injects_bash_rcfile() {
        let mut sp = spec(&["/bin/bash"]);
        assert_eq!(prepare(&mut sp, &no_env), Injected::Yes(ShellKind::Bash));
        assert_eq!(
            sp.shell,
            s(&["/bin/bash", "--rcfile", "/run/j/si/bash/jetty.bash"])
        );
        assert_eq!(env(&sp, "JETTY_BASH_INJECT"), Some("1"));
        assert_eq!(env(&sp, "JETTY_BASH_LOGIN"), None);
        assert_eq!(env(&sp, NONCE_VAR), Some(NONCE));
        assert_eq!(env(&sp, DIR_VAR), Some("/run/j/si"));
    }

    #[test]
    fn prepare_maps_bash_login_flag() {
        for flag in ["-l", "--login"] {
            let mut sp = spec(&["/bin/bash", flag]);
            assert_eq!(prepare(&mut sp, &no_env), Injected::Yes(ShellKind::Bash));
            assert_eq!(
                sp.shell,
                s(&["/bin/bash", "--rcfile", "/run/j/si/bash/jetty.bash"])
            );
            assert_eq!(env(&sp, "JETTY_BASH_INJECT"), Some("1"));
            assert_eq!(env(&sp, "JETTY_BASH_LOGIN"), Some("1"));
        }
    }

    #[test]
    fn prepare_skips_unsafe_args() {
        for shell in [
            &["bash", "-c", "x"][..],
            &["bash", "--norc"],
            &["zsh", "-f"],
            &["fish", "--no-config"],
        ] {
            let mut sp = spec(shell);
            assert_eq!(prepare(&mut sp, &no_env), Injected::No, "{shell:?}");
            assert_eq!(sp.shell, s(shell));
            assert_eq!(env(&sp, NONCE_VAR), Some(NONCE));
            assert_eq!(env(&sp, DIR_VAR), Some("/run/j/si"));
            assert_eq!(sp.env.len(), 2, "{:?}", sp.env);
        }
    }

    #[test]
    fn prepare_zsh_sets_zdotdir_and_remembers_the_original() {
        let base = |k: &str| (k == "ZDOTDIR").then(|| "/h/.zsh".to_string());
        let mut sp = spec(&["/usr/bin/zsh", "-l"]);
        assert_eq!(prepare(&mut sp, &base), Injected::Yes(ShellKind::Zsh));
        assert_eq!(sp.shell, s(&["/usr/bin/zsh", "-l"]));
        assert_eq!(env(&sp, "ZDOTDIR"), Some("/run/j/si/zsh"));
        assert_eq!(env(&sp, "JETTY_ZSH_ZDOTDIR"), Some("/h/.zsh"));

        let mut sp = spec(&["zsh"]);
        assert_eq!(prepare(&mut sp, &no_env), Injected::Yes(ShellKind::Zsh));
        assert_eq!(env(&sp, "ZDOTDIR"), Some("/run/j/si/zsh"));
        assert_eq!(env(&sp, "JETTY_ZSH_ZDOTDIR"), None);

        // A ZDOTDIR the profile sets wins over the inherited one.
        let mut sp = spec(&["zsh"]);
        sp.env.push(("ZDOTDIR".into(), "/p/zsh".into()));
        prepare(&mut sp, &base);
        assert_eq!(env(&sp, "ZDOTDIR"), Some("/run/j/si/zsh"));
        assert_eq!(env(&sp, "JETTY_ZSH_ZDOTDIR"), Some("/p/zsh"));
    }

    #[test]
    fn prepare_fish_prepends_the_data_dir() {
        let mut sp = spec(&["/usr/bin/fish"]);
        assert_eq!(prepare(&mut sp, &no_env), Injected::Yes(ShellKind::Fish));
        assert_eq!(sp.shell, s(&["/usr/bin/fish"]));
        assert_eq!(
            env(&sp, "XDG_DATA_DIRS"),
            Some("/run/j/si/fish:/usr/local/share:/usr/share")
        );
        assert_eq!(env(&sp, "JETTY_FISH_XDG_DATA_DIR"), Some("/run/j/si/fish"));
        assert_eq!(env(&sp, "JETTY_FISH_XDG_DATA_DIRS_UNSET"), Some("1"));

        let base = |k: &str| (k == "XDG_DATA_DIRS").then(|| "/a:/b".to_string());
        let mut sp = spec(&["fish", "-l"]);
        assert_eq!(prepare(&mut sp, &base), Injected::Yes(ShellKind::Fish));
        assert_eq!(env(&sp, "XDG_DATA_DIRS"), Some("/run/j/si/fish:/a:/b"));
        assert_eq!(env(&sp, "JETTY_FISH_XDG_DATA_DIR"), Some("/run/j/si/fish"));
        assert_eq!(env(&sp, "JETTY_FISH_XDG_DATA_DIRS_UNSET"), None);
    }

    #[test]
    fn inject_false_sets_only_the_nonce_and_dir() {
        for shell in [&["bash"][..], &["zsh"], &["fish"]] {
            let mut sp = spec(shell);
            let r = prepare_shell(&mut sp, Some(&dir()), Some(NONCE), false, &no_env);
            assert_eq!(r, Injected::No);
            assert_eq!(sp.shell, s(shell));
            let got: HashMap<_, _> = sp.env.iter().cloned().collect();
            let want: HashMap<_, _> = [
                (NONCE_VAR.to_string(), NONCE.to_string()),
                (DIR_VAR.to_string(), "/run/j/si".to_string()),
            ]
            .into();
            assert_eq!(got, want);
            assert_eq!(sp.env.len(), 2);
        }
        // No directory installed: no injection and no directory variable.
        let mut sp = spec(&["bash"]);
        assert_eq!(
            prepare_shell(&mut sp, None, Some(NONCE), true, &no_env),
            Injected::No
        );
        assert_eq!(sp.env, vec![(NONCE_VAR.to_string(), NONCE.to_string())]);
    }

    #[test]
    fn profile_env_cannot_override_integration_vars() {
        let mut sp = spec(&["bash"]);
        sp.env = vec![
            (NONCE_VAR.into(), "evil".into()),
            ("FOO".into(), "bar".into()),
            (DIR_VAR.into(), "/evil".into()),
            ("JETTY_BASH_INJECT".into(), "0".into()),
            (NONCE_VAR.into(), "evil2".into()),
        ];
        prepare(&mut sp, &no_env);
        assert_eq!(env(&sp, NONCE_VAR), Some(NONCE));
        assert_eq!(env(&sp, DIR_VAR), Some("/run/j/si"));
        assert_eq!(env(&sp, "JETTY_BASH_INJECT"), Some("1"));
        assert_eq!(env(&sp, "FOO"), Some("bar"));
    }

    #[test]
    fn install_writes_every_script_privately() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("si");
        // A wide folder and a wide stale temporary file left by an older build are made private.
        fs::create_dir_all(root.join("bash")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(root.join("bash"), fs::Permissions::from_mode(0o755)).unwrap();
        let stale = root.join(format!("bash/.jetty.bash.{}.tmp", std::process::id()));
        fs::write(&stale, "stale stale stale stale").unwrap();
        fs::set_permissions(&stale, fs::Permissions::from_mode(0o644)).unwrap();
        let installed = install_shell_integration(&root).unwrap();
        assert_eq!(installed.path(), root);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        for (rel, text) in SCRIPTS {
            let path = root.join(rel);
            assert_eq!(&fs::read_to_string(&path).unwrap(), text, "{rel}");
            assert_eq!(mode(&path), 0o600, "{rel}");
            assert_eq!(mode(path.parent().unwrap()), 0o700, "{rel}");
            assert!(!text.is_empty(), "{rel} is empty");
        }
        // Reinstalling restores a modified script, and leaves no temp files.
        let bash = root.join(BASH_RC);
        fs::write(&bash, "tampered").unwrap();
        install_shell_integration(&root).unwrap();
        assert_eq!(fs::read_to_string(&bash).unwrap(), SCRIPTS[0].1);
        let names: Vec<_> = fs::read_dir(root.join("bash"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["jetty.bash"]);
    }

    #[test]
    fn a_linked_stale_temp_file_is_replaced_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("si");
        fs::create_dir_all(root.join("bash")).unwrap();
        fs::create_dir_all(root.join("zsh")).unwrap();
        let temp_of = |rel: &str| {
            let (dir, name) = rel.rsplit_once('/').unwrap();
            root.join(format!("{dir}/.{name}.{}.tmp", std::process::id()))
        };
        // A symlink at one script's temp path and a hard link at another's, both to files the
        // install must not touch.
        let target = tmp.path().join("target");
        fs::write(&target, "keep").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&target, temp_of(BASH_RC)).unwrap();
        let linked = tmp.path().join("linked");
        fs::write(&linked, "keep too").unwrap();
        fs::set_permissions(&linked, fs::Permissions::from_mode(0o644)).unwrap();
        fs::hard_link(&linked, temp_of("zsh/.zshenv")).unwrap();

        install_shell_integration(&root).unwrap();
        for (rel, text) in SCRIPTS {
            assert_eq!(&fs::read_to_string(root.join(rel)).unwrap(), text, "{rel}");
        }
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(mode(&target), 0o644);
        assert_eq!(fs::read_to_string(&linked).unwrap(), "keep too");
        assert_eq!(mode(&linked), 0o644);
        // The installed script is its own file, not the hard link's other name.
        let zshenv = fs::metadata(root.join("zsh/.zshenv")).unwrap();
        assert_eq!(std::os::unix::fs::MetadataExt::nlink(&zshenv), 1);
    }

    #[test]
    fn wrap_in_shell_passes_args_positionally() {
        let cmd = s(&["claude", "--x y"]);
        assert_eq!(
            wrap_in_shell(&s(&["/usr/bin/fish"]), &cmd),
            s(&["/usr/bin/fish", "-l", "-c", "exec $argv", "claude", "--x y"])
        );
        assert_eq!(
            wrap_in_shell(&s(&["/bin/bash"]), &cmd),
            s(&[
                "/bin/bash",
                "-l",
                "-c",
                "exec \"$@\"",
                "jetty",
                "claude",
                "--x y"
            ])
        );
        for posix in ["/usr/bin/zsh", "sh", "-bash"] {
            assert_eq!(
                wrap_in_shell(&s(&[posix]), &cmd)[..5],
                s(&[posix, "-l", "-c", "exec \"$@\"", "jetty"])[..]
            );
        }
        assert_eq!(wrap_in_shell(&s(&["nu"]), &cmd), cmd);
        assert_eq!(wrap_in_shell(&[], &cmd), cmd);
        assert_eq!(wrap_in_shell(&s(&["bash"]), &[]), Vec::<String>::new());
    }

    #[test]
    fn scripts_load_their_siblings_and_document_the_manual_line() {
        for (rel, text) in SCRIPTS {
            if *rel == "zsh/.zshenv" {
                continue;
            }
            assert!(
                text.contains(&format!("$JETTY_SHELL_INTEGRATION_DIR/{rel}")),
                "{rel} lacks its manual-load line"
            );
        }
    }
}
