//! The link under a position: found in one query step under the terminal's lock, resolved after the lock is
//! released, when the session writes the answer.

use jetty_core::links::{self, Base, DetectedKind, LinkTarget, RawLink, Refusal};
use jetty_protocol::{LinkTargetView, LinkView, MAX_LINK_BYTES, MAX_LINK_RANGES, Pos, PosRange};
use jetty_term::{LineText, RawHit, TermState};

/// Programs whose output comes from another machine: in their foreground, plain-text paths are not links.
const REMOTE_PROGRAMS: [&str; 4] = ["ssh", "mosh-client", "mosh", "et"];

/// What the router knows about a terminal when it hands a link query over.
#[derive(Debug, Default)]
pub(crate) struct LinkContext {
    /// The terminal's known folder: the base of a relative path printed where no mark knew one. Read when the
    /// query is handed over, for any link; used only for a relative path.
    pub(crate) known_cwd: Option<String>,
    /// Whether the terminal's latest OSC 7 named another host.
    pub(crate) remote_cwd: bool,
    /// The terminal's foreground process; its name is read only once a link is found.
    pub(crate) foreground: Option<u32>,
    /// The server's home folder, for `~/` paths.
    pub(crate) home: Option<String>,
    /// This machine's host name, read when the query is handed over; empty when unknown, so only an empty host or
    /// `localhost` is local.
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

/// The link at `at` in `state` (one read, reusing `scratch`), with the folder at the nearest mark above it only for a
/// hit that needs it ([`needs_mark_folder`]).
pub(super) fn find(state: &TermState, at: Pos, scratch: &mut LineText) -> Option<Found> {
    let hit = state.link_at(at, scratch).ok().flatten()?;
    let cwd = if needs_mark_folder(&hit.raw) {
        state.cwd_at(at).ok().flatten()
    } else {
        None
    };
    Some(Found { hit, cwd })
}

/// `found` resolved against the folder current where it was printed, else the terminal's known folder. Paths are
/// off when the mark's host or the terminal's latest OSC 7 host is another machine, or when a program that
/// reaches another machine is in the foreground. `None` when nothing opens or a string in the target is over
/// [`MAX_LINK_BYTES`]; ranges past [`MAX_LINK_RANGES`] are cut, keeping the one under `at`.
pub(super) fn resolve(found: Found, at: Pos, context: &LinkContext) -> Option<LinkView> {
    let Found { hit, cwd } = found;
    let (host, dir) = match &cwd {
        Some((host, path)) => (host.as_str(), Some(path.as_str())),
        None if needs_folder(&hit.raw) => ("", context.known_cwd.as_deref()),
        None => ("", None),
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
    cap_ranges(&mut ranges, at);
    Some(LinkView::new(ranges, target_view(target)?))
}

/// Whether resolving `raw` needs the folder stored at the nearest mark above it: its path for a relative path,
/// its host for any plain-text path or `file:` URL (a path printed while on another machine is not ours). A web
/// URL needs neither, so its lookup never walks the scrollback for a mark.
fn needs_mark_folder(raw: &RawLink) -> bool {
    match raw {
        RawLink::Text(DetectedKind::Path { .. }) => true,
        RawLink::Uri(uri) | RawLink::Text(DetectedKind::Url(uri)) => uri
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:")),
    }
}

/// Whether resolving `raw` needs a folder at all: only a relative plain-text path does (as [`links::resolve`]
/// reads it: not `/…` or `~/…`).
fn needs_folder(raw: &RawLink) -> bool {
    matches!(raw, RawLink::Text(DetectedKind::Path { path, .. })
        if !path.starts_with('/') && !path.starts_with("~/"))
}

/// Cuts `ranges` (text order) to [`MAX_LINK_RANGES`], keeping the one holding `at`: the first 63 and it, still in
/// text order, when it is past the cap.
fn cap_ranges(ranges: &mut Vec<PosRange>, at: Pos) {
    if ranges.len() <= MAX_LINK_RANGES {
        return;
    }
    if let Some(i) = ranges
        .iter()
        .position(|r| r.start <= at && at <= r.end)
        .filter(|&i| i >= MAX_LINK_RANGES)
    {
        ranges.swap(MAX_LINK_RANGES - 1, i);
    }
    ranges.truncate(MAX_LINK_RANGES);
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
    use jetty_protocol::ScreenView;

    use super::*;

    #[test]
    fn only_a_path_or_a_file_url_asks_for_the_marks_folder() {
        let path = |p: &str| {
            RawLink::Text(DetectedKind::Path {
                path: p.into(),
                line: None,
                col: None,
            })
        };
        // A web URL needs neither the folder nor the host: no walk.
        assert!(!needs_mark_folder(&RawLink::Uri(
            "https://a.example".into()
        )));
        assert!(!needs_mark_folder(&RawLink::Text(DetectedKind::Url(
            "https://a.example".into()
        ))));
        assert!(!needs_mark_folder(&RawLink::Uri("ssh://box".into())));
        // A relative path needs the folder; any path and a file URL need the host the mark knew.
        assert!(needs_mark_folder(&path("src/a.rs")));
        assert!(needs_mark_folder(&path("/etc/hosts")));
        assert!(needs_mark_folder(&path("~/a")));
        assert!(needs_mark_folder(&RawLink::Uri("file:///etc/hosts".into())));
        assert!(needs_mark_folder(&RawLink::Uri("FILE:///etc/hosts".into())));
        // Only a relative path needs a folder at all.
        assert!(needs_folder(&path("src/a.rs")));
        assert!(!needs_folder(&path("/etc/hosts")));
        assert!(!needs_folder(&path("~/a")));
        assert!(!needs_folder(&RawLink::Uri("file:///etc/hosts".into())));
    }

    #[test]
    fn the_range_under_the_pointer_survives_the_cap() {
        let range = |line: u64| {
            PosRange::new(
                Pos::new(ScreenView::Primary, line, 0),
                Pos::new(ScreenView::Primary, line, 3),
            )
        };
        let mut ranges: Vec<PosRange> = (0..70).map(range).collect();
        cap_ranges(&mut ranges, Pos::new(ScreenView::Primary, 68, 2));
        assert_eq!(ranges.len(), MAX_LINK_RANGES);
        assert_eq!(
            ranges[..MAX_LINK_RANGES - 1],
            (0..63).map(range).collect::<Vec<_>>()
        );
        assert_eq!(
            ranges[MAX_LINK_RANGES - 1],
            range(68),
            "kept, last: text order holds"
        );
        // Under the cap, or the pointer on an early run: the first 64.
        let mut ranges: Vec<PosRange> = (0..70).map(range).collect();
        cap_ranges(&mut ranges, Pos::new(ScreenView::Primary, 3, 0));
        assert_eq!(ranges, (0..64).map(range).collect::<Vec<_>>());
    }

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
