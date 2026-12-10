//! Lexical path rules shared by the host and the adapters: pure, no filesystem access.

use std::path::{Component, Path, PathBuf};

/// `path` with `.` and `..` resolved without touching the filesystem; `None` for a relative
/// path, a NUL, or a `..` that climbs above `/`.
pub(crate) fn lexical(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if !p.is_absolute() || path.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_dots_and_refuses_the_rest() {
        assert_eq!(lexical("/a/./b/../c"), Some(PathBuf::from("/a/c")));
        assert_eq!(lexical("/a/b/"), Some(PathBuf::from("/a/b")));
        for bad in ["", "a/b", "/..", "/a/../..", "/a\0b"] {
            assert_eq!(lexical(bad), None, "{bad:?}");
        }
    }
}
