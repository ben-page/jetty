//! The current user's entry in the user database.

use nix::unistd::{Uid, User};

/// The current user's login shell from the user database (`getpwuid`, so
/// `/etc/passwd` and NSS sources such as LDAP alike). `None` when there is no
/// entry, the lookup fails, or the shell field is empty or not valid UTF-8.
#[must_use]
pub fn login_shell() -> Option<String> {
    let user = User::from_uid(Uid::current()).ok()??;
    let shell = user.shell.into_os_string().into_string().ok()?;
    (!shell.is_empty()).then_some(shell)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// The shell field `getent passwd <uid>` reports, if `getent` is available.
    fn getent_shell() -> Option<String> {
        let uid = Uid::current().as_raw().to_string();
        let out = Command::new("getent")
            .args(["passwd", &uid])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let line = String::from_utf8(out.stdout).ok()?;
        let shell = line.trim_end().rsplit(':').next()?.to_owned();
        (!shell.is_empty()).then_some(shell)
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
}
