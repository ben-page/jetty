//! Pure parsers for what git prints and stores: the discovery call's output,
//! a `HEAD` file, and a repo's display name.

use std::path::Path;

use crate::git::MAX_HEAD_BYTES;

/// Where a folder sits in git: what the discovery call found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Discovery {
    /// The folder's git dir (a linked worktree has its own), absolute.
    pub(crate) git_dir: String,
    /// The repo's common git dir, shared by all its worktrees, absolute.
    pub(crate) common_dir: String,
    /// The worktree root; `None` in a bare repo or inside a git dir.
    pub(crate) worktree: Option<String>,
}

/// What a `HEAD` file holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HeadRef {
    /// A symbolic ref: the branch's short name (`refs/heads/` stripped), or any
    /// other ref without its leading `refs/`.
    Branch(String),
    /// Reftable's placeholder `ref: refs/heads/.invalid`; the real `HEAD` is
    /// in the reftable stack, so ask git.
    Placeholder,
    /// A detached `HEAD`: the full object id (40 or 64 hex digits).
    Detached(String),
    /// Anything else, or too long.
    Unknown,
}

/// The discovery call's output: the git dir, the common dir, `true|false`
/// bare, `true|false` inside a work tree, then the toplevel when inside a
/// work tree. Exactly those lines and no others: a path holding a newline
/// shifts the lines, so any other count is not understood. `None` if a flag
/// is not `true` or `false` or a path is not absolute. Lines split as
/// [`output_lines`] does.
pub(crate) fn parse_rev_parse(stdout: &str) -> Option<Discovery> {
    let lines: Vec<&str> = output_lines(stdout).collect();
    let (&[git_dir, common_dir, bare, inside], top) = match lines.as_slice() {
        [a, b, c, d] => (&[*a, *b, *c, *d], None),
        [a, b, c, d, top] => (&[*a, *b, *c, *d], Some(*top)),
        _ => return None,
    };
    let git_dir = absolute(git_dir)?;
    let common_dir = absolute(common_dir)?;
    let bare = flag(bare)?;
    let worktree = match (flag(inside)?, top) {
        (true, Some(top)) => Some(absolute(top)?),
        (false, None) => None,
        _ => return None,
    };
    Some(Discovery {
        git_dir,
        common_dir,
        worktree: if bare { None } else { worktree },
    })
}

/// git's output lines: split on `\n` only, without the one empty piece after
/// the final `\n`. A `\r` stays in its line (`str::lines` would strip it, so
/// a path ending in `\r` would read as another path).
pub(crate) fn output_lines(stdout: &str) -> std::str::SplitTerminator<'_, char> {
    stdout.split_terminator('\n')
}

fn absolute(line: &str) -> Option<String> {
    Path::new(line).is_absolute().then(|| line.to_owned())
}

fn flag(line: &str) -> Option<bool> {
    match line {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// The ref a `HEAD` file holds. More than [`MAX_HEAD_BYTES`] bytes, or
/// anything that is not one `ref: <name>` or object-id line, is
/// [`HeadRef::Unknown`].
pub(crate) fn parse_head(bytes: &[u8]) -> HeadRef {
    if bytes.len() > MAX_HEAD_BYTES {
        return HeadRef::Unknown;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return HeadRef::Unknown;
    };
    let line = text.strip_suffix('\n').unwrap_or(text);
    if let Some(name) = line.strip_prefix("ref: ") {
        if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return HeadRef::Unknown;
        }
        return match name.strip_prefix("refs/heads/") {
            Some(".invalid") => HeadRef::Placeholder,
            Some(branch) if !branch.is_empty() => HeadRef::Branch(branch.to_owned()),
            Some(_) => HeadRef::Unknown,
            None => HeadRef::Branch(name.strip_prefix("refs/").unwrap_or(name).to_owned()),
        };
    }
    if matches!(line.len(), 40 | 64) && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return HeadRef::Detached(line.to_owned());
    }
    HeadRef::Unknown
}

/// A repo's display name from its common dir: the parent folder's name when
/// the common dir is called `.git`, otherwise the common dir's own name
/// without a `.git` suffix (`proj.git` is `proj`; a submodule's
/// `.git/modules/sub` is `sub`). A path with no name (`/`) is itself.
pub(crate) fn repo_name(common_dir: &str) -> String {
    let path = Path::new(common_dir);
    let base = match path.file_name() {
        Some(n) if n == ".git" => path.parent().unwrap_or(path),
        _ => path,
    };
    let Some(name) = base.file_name().and_then(|n| n.to_str()) else {
        return base.to_str().unwrap_or(common_dir).to_owned();
    };
    match name.strip_suffix(".git") {
        Some(stem) if !stem.is_empty() => stem.to_owned(),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rev_parse_output_parses() {
        let five = "/r/.git/worktrees/wt\n/r/.git\nfalse\ntrue\n/wt\n";
        let d = parse_rev_parse(five).unwrap();
        assert_eq!(d.git_dir, "/r/.git/worktrees/wt");
        assert_eq!(d.common_dir, "/r/.git");
        assert_eq!(d.worktree.as_deref(), Some("/wt"));

        let bare = "/x/proj.git\n/x/proj.git\ntrue\nfalse\n";
        let d = parse_rev_parse(bare).unwrap();
        assert_eq!(d.git_dir, "/x/proj.git");
        assert_eq!(d.common_dir, "/x/proj.git");
        assert_eq!(d.worktree, None);

        assert_eq!(parse_rev_parse("/r/.git\n/r/.git\nfalse\n"), None);
        // Inside a work tree but no toplevel line.
        assert_eq!(parse_rev_parse("/r/.git\n/r/.git\nfalse\ntrue\n"), None);
        // Not booleans, relative paths, empty output.
        assert_eq!(parse_rev_parse("/r/.git\n/r/.git\nyes\ntrue\n/r\n"), None);
        assert_eq!(parse_rev_parse("r/.git\n/r/.git\nfalse\ntrue\n/r\n"), None);
        assert_eq!(parse_rev_parse("/r/.git\n/r/.git\nfalse\ntrue\nr\n"), None);
        assert_eq!(parse_rev_parse(""), None);
    }

    #[test]
    fn a_newline_in_a_path_is_not_understood() {
        let five = "/r/.git\n/r/.git\nfalse\ntrue\n/r\n";
        assert!(parse_rev_parse(five).is_some());
        // An extra line before, between and after the expected ones.
        for shifted in [
            "/x\n/r/.git\n/r/.git\nfalse\ntrue\n/r\n",
            "/r/.git\n/x\n/r/.git\nfalse\ntrue\n/r\n",
            "/r/.git\n/r/.git\nfalse\ntrue\n/r\n/x\n",
            "/r/.git\n/r/.git\nfalse\ntrue\n/r\njunk\n",
        ] {
            assert_eq!(parse_rev_parse(shifted), None, "{shifted:?}");
        }
        // A trailing blank line, a short output.
        assert_eq!(parse_rev_parse(&format!("{five}\n")), None);
        assert_eq!(parse_rev_parse("/r/.git\n/r/.git\nfalse\n"), None);
        // A bare repository has four lines; a fifth is shifted.
        assert!(parse_rev_parse("/x\n/x\ntrue\nfalse\n").is_some());
        assert_eq!(parse_rev_parse("/x\n/x\ntrue\nfalse\n/x\n"), None);
        // A work tree flag with no toplevel, or a toplevel with no flag.
        assert_eq!(
            parse_rev_parse("/r/.git\n/r/.git\nfalse\nfalse\n/r\n"),
            None
        );
        // Lines end at `\n` only: a `\r` is part of the line, so a path ending in one is that
        // path, and a flag followed by one is not a flag. CRLF output is not git's.
        let cr = parse_rev_parse("/x/foo\r\n/x/foo\r\nfalse\ntrue\n/r\r\n").unwrap();
        assert_eq!(cr.git_dir, "/x/foo\r");
        assert_eq!(cr.common_dir, "/x/foo\r");
        assert_eq!(cr.worktree.as_deref(), Some("/r\r"));
        assert_eq!(
            parse_rev_parse("/r/.git\n/r/.git\nfalse\r\ntrue\n/r\n"),
            None
        );
        assert_eq!(
            parse_rev_parse("/r/.git\r\n/r/.git\r\nfalse\r\ntrue\r\n/r\r\n"),
            None
        );
    }

    #[test]
    fn head_parses() {
        assert_eq!(
            parse_head(b"ref: refs/heads/main\n"),
            HeadRef::Branch("main".into())
        );
        assert_eq!(
            parse_head(b"ref: refs/heads/feat/x"),
            HeadRef::Branch("feat/x".into())
        );
        assert_eq!(
            parse_head(b"ref: refs/remotes/origin/main\n"),
            HeadRef::Branch("remotes/origin/main".into())
        );
        assert_eq!(
            parse_head(b"ref: refs/heads/.invalid\n"),
            HeadRef::Placeholder
        );
        let sha1 = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            parse_head(format!("{sha1}\n").as_bytes()),
            HeadRef::Detached(sha1.into())
        );
        let sha256 = "0123456789abcdef".repeat(4);
        assert_eq!(
            parse_head(sha256.as_bytes()),
            HeadRef::Detached(sha256.clone())
        );
        assert_eq!(parse_head(b"junk"), HeadRef::Unknown);
        assert_eq!(parse_head(b""), HeadRef::Unknown);
        assert_eq!(parse_head(b"ref: \n"), HeadRef::Unknown);
        assert_eq!(parse_head(b"ref: refs/heads/a b\n"), HeadRef::Unknown);
        assert_eq!(parse_head(&sha1.as_bytes()[..39]), HeadRef::Unknown);
        assert_eq!(parse_head(b"\xff\xfe"), HeadRef::Unknown);
        let mut big = b"ref: refs/heads/main\n".to_vec();
        big.resize(5000, b' ');
        assert_eq!(parse_head(&big), HeadRef::Unknown);
    }

    #[test]
    fn repo_names() {
        assert_eq!(repo_name("/x/jetty/.git"), "jetty");
        assert_eq!(repo_name("/x/jetty/.git/"), "jetty");
        assert_eq!(repo_name("/x/proj.git"), "proj");
        assert_eq!(repo_name("/x/proj"), "proj");
        assert_eq!(repo_name("/x/jetty/.git/modules/sub"), "sub");
        assert_eq!(repo_name("/"), "/");
        assert_eq!(repo_name("/.git"), "/");
    }
}
