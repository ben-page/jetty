//! The link under a position: found in one query step under the terminal's lock, resolved after the lock is
//! released, when the session writes the answer.

use jetty_core::links::{self, Base, LinkTarget, Refusal};
use jetty_protocol::{LinkTargetView, LinkView, MAX_LINK_BYTES, MAX_LINK_RANGES, Pos};
use jetty_term::{LineText, RawHit, TermState};

/// Programs whose output comes from another machine: in their foreground, plain-text paths are not links.
const REMOTE_PROGRAMS: [&str; 4] = ["ssh", "mosh-client", "mosh", "et"];

/// What the router knows about a terminal when it hands a link query over.
#[derive(Debug, Default)]
pub(crate) struct LinkContext {
    /// The terminal's known folder: the base of a relative path printed where no mark knew one.
    pub(crate) known_cwd: Option<String>,
    /// Whether the terminal's latest OSC 7 named another host.
    pub(crate) remote_cwd: bool,
    /// The terminal's foreground process; its name is read only once a link is found.
    pub(crate) foreground: Option<u32>,
    /// The server's home folder, for `~/` paths.
    pub(crate) home: Option<String>,
    /// This machine's host name; empty when unknown, so only an empty host or `localhost` is local.
    pub(crate) local_host: String,
}

impl LinkContext {
    /// Bytes of text the context holds, for the window's queue budget.
    pub(super) fn held(&self) -> usize {
        self.known_cwd.as_ref().map_or(0, String::len)
            + self.home.as_ref().map_or(0, String::len)
            + self.local_host.len()
    }
}

/// A link found under the terminal's lock, not yet resolved.
#[derive(Debug, PartialEq)]
pub(crate) struct Found {
    hit: RawHit,
    /// The folder (host, empty for none; path) current at the nearest shell mark at or above the link.
    cwd: Option<(String, String)>,
}

/// The link at `at` in `state` (one read, reusing `scratch`), with the folder at the nearest mark above it.
pub(super) fn find(state: &TermState, at: Pos, scratch: &mut LineText) -> Option<Found> {
    let hit = state.link_at(at, scratch).ok().flatten()?;
    let cwd = state.cwd_at(at).ok().flatten();
    Some(Found { hit, cwd })
}

/// `found` resolved against the folder current where it was printed, else the terminal's known folder. Paths are
/// off when the mark's host or the terminal's latest OSC 7 host is another machine, or when a program that
/// reaches another machine is in the foreground. `None` when nothing opens or a string in the target is over
/// [`MAX_LINK_BYTES`]; ranges past [`MAX_LINK_RANGES`] are cut.
pub(super) fn resolve(found: Found, context: &LinkContext) -> Option<LinkView> {
    let Found { hit, cwd } = found;
    let (host, dir) = match &cwd {
        Some((host, path)) => (host.as_str(), Some(path.as_str())),
        None => ("", context.known_cwd.as_deref()),
    };
    let remote = host_is_remote(host, &context.local_host)
        || context.remote_cwd
        || foreground_is_remote(context.foreground);
    let base = Base { dir, remote };
    let target = links::resolve(
        &hit.raw,
        &base,
        context.home.as_deref(),
        &context.local_host,
    )?;
    let mut ranges = hit.ranges;
    ranges.truncate(MAX_LINK_RANGES);
    Some(LinkView::new(ranges, target_view(target)?))
}

/// Whether process `pid` reaches another machine, so the paths printed while it is in the foreground are not
/// ours.
fn foreground_is_remote(pid: Option<u32>) -> bool {
    pid.and_then(jetty_platform::process_name)
        .is_some_and(|name| REMOTE_PROGRAMS.contains(&name.as_str()))
}

/// Whether `host`, from an OSC 7 or `file://` URL, names another machine: not empty, not `localhost`, not
/// `local_host`. The same test as [`links::resolve`] makes.
pub(crate) fn host_is_remote(host: &str, local_host: &str) -> bool {
    !(host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == local_host)
}

/// `target` for the wire; `None` when a string in it is over [`MAX_LINK_BYTES`], which the client would refuse.
fn target_view(target: LinkTarget) -> Option<LinkTargetView> {
    let (LinkTarget::Url(text)
    | LinkTarget::File { path: text, .. }
    | LinkTarget::Refused(Refusal::Scheme(text) | Refusal::RemoteHost(text))) = &target;
    if text.len() > MAX_LINK_BYTES {
        return None;
    }
    Some(match target {
        LinkTarget::Url(url) => LinkTargetView::Url(url),
        LinkTarget::File { path, line, col } => LinkTargetView::File { path, line, col },
        LinkTarget::Refused(Refusal::Scheme(scheme)) => LinkTargetView::RefusedScheme(scheme),
        LinkTarget::Refused(Refusal::RemoteHost(host)) => LinkTargetView::RefusedHost(host),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_machine_is_remote() {
        assert!(!host_is_remote("", "box"));
        assert!(!host_is_remote("localhost", "box"));
        assert!(!host_is_remote("LocalHost", "box"));
        assert!(!host_is_remote("box", "box"));
        assert!(host_is_remote("elsewhere", "box"));
        // An unknown local name: only an empty host or localhost is local.
        assert!(host_is_remote("box", ""));
        assert!(!host_is_remote("", ""));
    }

    #[test]
    fn every_target_maps_to_its_view() {
        assert_eq!(
            target_view(LinkTarget::Url("https://a".into())),
            Some(LinkTargetView::Url("https://a".into()))
        );
        assert_eq!(
            target_view(LinkTarget::File {
                path: "/a".into(),
                line: Some(3),
                col: Some(4),
            }),
            Some(LinkTargetView::File {
                path: "/a".into(),
                line: Some(3),
                col: Some(4),
            })
        );
        assert_eq!(
            target_view(LinkTarget::Refused(Refusal::Scheme("ssh".into()))),
            Some(LinkTargetView::RefusedScheme("ssh".into()))
        );
        assert_eq!(
            target_view(LinkTarget::Refused(Refusal::RemoteHost("h".into()))),
            Some(LinkTargetView::RefusedHost("h".into()))
        );
    }

    #[test]
    fn a_target_over_the_wire_cap_is_dropped() {
        let file = |len| LinkTarget::File {
            path: "/".repeat(len),
            line: None,
            col: None,
        };
        assert!(target_view(file(MAX_LINK_BYTES)).is_some());
        assert_eq!(target_view(file(MAX_LINK_BYTES + 1)), None);
    }
}
