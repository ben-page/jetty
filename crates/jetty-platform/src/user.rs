//! The current user's entry in the user database.

use nix::unistd::{Uid, User};
use std::path::PathBuf;

/// The current user's login shell from the user database (`getpwuid`, so
/// `/etc/passwd` and NSS sources such as LDAP alike). `None` when there is no
/// entry, the lookup fails, or the shell field is empty or not valid UTF-8.
#[must_use]
pub fn login_shell() -> Option<String> {
    let user = User::from_uid(Uid::current()).ok()??;
    let shell = user.shell.into_os_string().into_string().ok()?;
    (!shell.is_empty()).then_some(shell)
}

/// The current user's home folder from the user database (`getpwuid`). `None` when there is no
/// entry, the lookup fails, or the home field is empty or not absolute.
#[must_use]
pub fn passwd_home() -> Option<PathBuf> {
    let user = User::from_uid(Uid::current()).ok()??;
    user.dir.is_absolute().then_some(user.dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    /// The `index`th field of `getent passwd <uid>`, if `getent` is available and the field is not empty.
    fn getent_field(index: usize) -> Option<String> {
        let uid = Uid::current().as_raw().to_string();
        let out = Command::new("getent")
            .args(["passwd", &uid])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let line = String::from_utf8(out.stdout).ok()?;
        let field = line.trim_end().split(':').nth(index)?.to_owned();
        (!field.is_empty()).then_some(field)
    }

    /// The shell field (the last, seventh).
    fn getent_shell() -> Option<String> {
        getent_field(6)
    }

    /// The home field (the sixth).
    fn getent_home() -> Option<String> {
        getent_field(5)
    }

    #[test]
    fn login_shell_matches_the_user_database() {
        let Some(expected) = getent_shell() else {
            // No getent or no entry (some containers): the lookup must then
            // not invent a shell either way, and must not panic.
            let _ = login_shell();
            return;
        };
        assert_eq!(login_shell(), Some(expected));
    }

    #[test]
    fn passwd_home_matches_the_user_database() {
        let Some(expected) = getent_home() else {
            // No getent or no entry: the lookup must not invent a home, and must not panic.
            let _ = passwd_home();
            return;
        };
        // An empty or relative database value is refused, so the lookup reports no home.
        let expected = Path::new(&expected)
            .is_absolute()
            .then(|| PathBuf::from(&expected));
        assert_eq!(passwd_home(), expected);
    }
}
