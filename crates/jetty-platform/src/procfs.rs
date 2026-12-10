//! Processes as `/proc` describes them: a process's identity, the members of a process group and
//! one environment variable. Every read goes through a [`ProcFs`] rooted at `/proc`, or at a
//! fixture tree in tests.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use crate::proc::{
    CMDLINE_MAX_BYTES, PROC_LINE_MAX_BYTES, ProcIdentity, open_proc_dir_in, parse_cmdline,
    parse_stat_field, read_comm, read_proc_file,
};

/// Most bytes of `/proc/<pid>/environ` read.
const ENVIRON_MAX_BYTES: u64 = 256 * 1024;
/// Most members of a process group returned; a pipeline or a launcher chain has a handful.
pub const MAX_GROUP_MEMBERS: usize = 64;

/// A `/proc` tree: the system's, or a fixture laid out the same way.
#[derive(Clone, Debug)]
pub struct ProcFs {
    root: PathBuf,
}

impl ProcFs {
    /// The system's `/proc`.
    #[must_use]
    pub fn system() -> Self {
        Self::at("/proc")
    }

    /// The tree at `root`, laid out as `/proc` (`<root>/<pid>/stat` and so on).
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The identity of process `pid`. `None` if the process is gone or its `comm`, `cmdline`
    /// or `stat` is unreadable or malformed; an unreadable `exe` is only `exe: None`. Reads from
    /// one opened `<root>/<pid>` folder, so every part describes the same process; call it from a
    /// thread that may block briefly, not per frame.
    #[must_use]
    pub fn identity(&self, pid: u32) -> Option<ProcIdentity> {
        let dir = open_proc_dir_in(&self.root, pid)?;
        let name = read_comm(&dir)?;
        let argv = parse_cmdline(&read_proc_file(&dir, "cmdline", CMDLINE_MAX_BYTES)?);
        let stat = String::from_utf8(read_proc_file(&dir, "stat", PROC_LINE_MAX_BYTES)?).ok()?;
        Some(ProcIdentity {
            name,
            argv,
            start_ticks: parse_stat_field(&stat, 22)?,
            exe: rustix::fs::readlinkat(&dir, "exe", Vec::new())
                .ok()
                .and_then(|p| p.into_string().ok()),
        })
    }

    /// The processes in process group `pgid` (`stat` field 5), the leader (`pgid` itself)
    /// first, then the others by pid; at most [`MAX_GROUP_MEMBERS`]. Lists the whole tree, so
    /// call it when the foreground changes, not on every poll.
    #[must_use]
    pub fn group(&self, pgid: u32) -> Vec<u32> {
        let Ok(dir) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut members: Vec<u32> = dir
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&pid| self.pgrp(pid) == Some(pgid))
            .collect();
        members.sort_unstable_by_key(|&pid| (pid != pgid, pid));
        members.truncate(MAX_GROUP_MEMBERS);
        members
    }

    fn pgrp(&self, pid: u32) -> Option<u32> {
        let dir = open_proc_dir_in(&self.root, pid)?;
        let stat = String::from_utf8(read_proc_file(&dir, "stat", PROC_LINE_MAX_BYTES)?).ok()?;
        parse_stat_field(&stat, 5)
    }

    /// The value of environment variable `name` in process `pid` as it started
    /// (`/proc/<pid>/environ`, first 256 KiB); `None` when it is not set, not UTF-8, or the file
    /// is unreadable (another user's process).
    #[must_use]
    pub fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        let dir = open_proc_dir_in(&self.root, pid)?;
        let raw = read_proc_file(&dir, "environ", ENVIRON_MAX_BYTES)?;
        raw.split(|&b| b == 0)
            .find_map(|kv| kv.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
            .and_then(|v| String::from_utf8(v.to_vec()).ok())
    }
}

/// Writes a fixture process `pid` under `root`.
#[cfg(test)]
fn write_fixture_process(
    root: &Path,
    pid: u32,
    fixture: &FixtureProcess<'_>,
) -> std::io::Result<()> {
    let dir = root.join(pid.to_string());
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("comm"), format!("{}\n", fixture.comm))?;
    let mut cmdline = Vec::new();
    for a in fixture.argv {
        cmdline.extend_from_slice(a.as_bytes());
        cmdline.push(0);
    }
    std::fs::write(dir.join("cmdline"), cmdline)?;
    // Fields 3 to 21 are placeholders but for field 5 (the process group).
    let mut fields = vec!["0".to_owned(); 19];
    fields[0] = "S".to_owned();
    fields[2] = fixture.pgrp.to_string();
    std::fs::write(
        dir.join("stat"),
        format!(
            "{pid} ({}) {} {} 0 0\n",
            fixture.comm,
            fields.join(" "),
            fixture.start_ticks
        ),
    )?;
    let mut environ = Vec::new();
    for (k, v) in fixture.env {
        environ.extend_from_slice(format!("{k}={v}").as_bytes());
        environ.push(0);
    }
    std::fs::write(dir.join("environ"), environ)?;
    if let Some(exe) = fixture.exe {
        std::os::unix::fs::symlink(exe, dir.join("exe"))?;
    }
    Ok(())
}

/// One process of a fixture `/proc` tree ([`write_fixture_process`]).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct FixtureProcess<'a> {
    /// `comm`.
    comm: &'a str,
    /// `cmdline`.
    argv: &'a [&'a str],
    /// `stat` field 5.
    pgrp: u32,
    /// `stat` field 22.
    start_ticks: u64,
    /// `environ`.
    env: &'a [(&'a str, &'a str)],
    /// Where `exe` points, if anywhere.
    exe: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, ProcFs) {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs = ProcFs::at(dir.path());
        let p = |pid, f: FixtureProcess<'_>| {
            write_fixture_process(dir.path(), pid, &f).expect("fixture");
        };
        // npx: npm leads group 40; claude is its grandchild in the same group.
        p(
            40,
            FixtureProcess {
                comm: "npm exec @anthr",
                argv: &["npm exec @anthropic-ai/claude-code"],
                pgrp: 40,
                start_ticks: 100,
                ..FixtureProcess::default()
            },
        );
        p(
            41,
            FixtureProcess {
                comm: "sh",
                argv: &["sh", "-c", "claude"],
                pgrp: 40,
                start_ticks: 101,
                ..FixtureProcess::default()
            },
        );
        p(
            52,
            FixtureProcess {
                comm: "claude",
                argv: &["claude"],
                pgrp: 40,
                start_ticks: 102,
                env: &[("HOME", "/home/u"), ("CLAUDE_CONFIG_DIR", "/cfg")],
                exe: Some("/home/u/.local/share/claude/versions/2.1.341"),
            },
        );
        // The shell, in its own group.
        p(
            30,
            FixtureProcess {
                comm: "bash",
                argv: &["bash"],
                pgrp: 30,
                start_ticks: 90,
                ..FixtureProcess::default()
            },
        );
        (dir, fs)
    }

    #[test]
    fn a_group_lists_its_leader_first_then_the_rest() {
        let (_d, fs) = tree();
        assert_eq!(fs.group(40), [40, 41, 52]);
        assert_eq!(fs.group(30), [30]);
        assert_eq!(fs.group(99), Vec::<u32>::new());
        assert_eq!(ProcFs::at("/no/such/proc").group(1), Vec::<u32>::new());
    }

    #[test]
    fn identity_reads_name_argv_start_and_exe() {
        let (_d, fs) = tree();
        let id = fs.identity(52).expect("identity");
        assert_eq!(id.name, "claude");
        assert_eq!(id.argv, ["claude"]);
        assert_eq!(id.start_ticks, 102);
        assert_eq!(
            id.exe.as_deref(),
            Some("/home/u/.local/share/claude/versions/2.1.341")
        );
        // A name with spaces and no exe link.
        let npm = fs.identity(40).expect("identity");
        assert_eq!(npm.name, "npm exec @anthr");
        assert_eq!(npm.exe, None);
        assert_eq!(fs.identity(7), None);
    }

    #[test]
    fn env_var_finds_one_variable() {
        let (_d, fs) = tree();
        assert_eq!(fs.env_var(52, "CLAUDE_CONFIG_DIR").as_deref(), Some("/cfg"));
        assert_eq!(fs.env_var(52, "HOME").as_deref(), Some("/home/u"));
        // A prefix of another name is not that name.
        assert_eq!(fs.env_var(52, "HOM"), None);
        assert_eq!(fs.env_var(41, "HOME"), None);
        assert_eq!(fs.env_var(7, "HOME"), None);
    }

    #[test]
    fn the_system_tree_has_this_process_in_its_group() {
        let me = std::process::id();
        let fs = ProcFs::system();
        let id = fs.identity(me).expect("own identity");
        assert_eq!(Some(id.clone()), crate::proc_identity(me));
        assert!(id.exe.is_some());
        let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).expect("stat");
        let pgrp = parse_stat_field(&stat, 5).expect("pgrp");
        assert!(fs.group(pgrp).contains(&me));
    }
}
