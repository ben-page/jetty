//! What a tab shows of its focused terminal's git context: a branch label
//! and a per-repo tint.
//!
//! Pure: the server sends each terminal's context in `WorkspaceView`; the
//! client never reads git or the filesystem. Decorations are computed when a
//! workspace view or the colour scheme arrives, never per frame.

use jetty_config::Rgb;
use jetty_protocol::{BranchView, WorkspaceView};

/// The palette slots a repo tint is drawn from: the 12 chromatic ANSI
/// colours, normal then bright (no black, white or grey).
pub const TINT_SLOTS: [usize; 12] = [1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14];

/// Branch names longer than this many characters are cut with an ellipsis.
pub const MAX_BRANCH_LABEL: usize = 24;

/// Hex digits of a detached commit shown in a label.
const DETACHED_HEX: usize = 7;

/// The 32-bit FNV-1a hash of `s`'s UTF-8 bytes.
#[must_use]
pub fn fnv1a32(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// The palette slot tinting repository `repo`: stable across runs, worktrees
/// and windows.
#[must_use]
pub fn tint_slot(repo: &str) -> usize {
    TINT_SLOTS[fnv1a32(repo) as usize % TINT_SLOTS.len()]
}

/// The label for a branch: the name cut to [`MAX_BRANCH_LABEL`] characters,
/// `@` and 7 hex digits when detached, nothing when unknown.
#[must_use]
pub fn branch_label(b: &BranchView) -> Option<String> {
    match b {
        BranchView::Named(name) => Some(match name.char_indices().nth(MAX_BRANCH_LABEL) {
            Some((cut, _)) => format!("{}…", &name[..cut]),
            None => name.clone(),
        }),
        BranchView::Detached(id) => Some(format!(
            "@{}",
            id.chars().take(DETACHED_HEX).collect::<String>()
        )),
        _ => None,
    }
}

/// What one tab draws beyond its title.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabDeco {
    /// The branch label, if the branch is known.
    pub branch: Option<String>,
    /// The repo tint, if the focused terminal is in a repository.
    pub tint: Option<Rgb>,
}

/// Refills `out` with one [`TabDeco`] per tab of `ws`, from each tab's
/// focused terminal. Reuses `out`'s capacity.
pub fn tab_decos(ws: &WorkspaceView, palette: &[Rgb; 16], out: &mut Vec<TabDeco>) {
    out.clear();
    out.extend(ws.tabs.iter().map(|tab| {
        let ctx = ws
            .terminals
            .iter()
            .find(|t| t.id == tab.focused)
            .and_then(|t| t.context.as_ref());
        match ctx {
            Some(c) => TabDeco {
                branch: branch_label(&c.branch),
                tint: Some(palette[tint_slot(&c.repo)]),
            },
            None => TabDeco::default(),
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{ContextView, TabView, TerminalId, TerminalView};

    fn palette() -> [Rgb; 16] {
        std::array::from_fn(|i| Rgb(u8::try_from(i).unwrap_or(0), 0, 0))
    }

    fn ctx(repo: &str, worktree: Option<&str>, branch: BranchView) -> ContextView {
        let mut c = ContextView::default();
        c.repo = repo.to_owned();
        c.repo_name = format!("name-of-{}", worktree.unwrap_or("main"));
        c.worktree = worktree.map(str::to_owned);
        c.branch = branch;
        c
    }

    fn term(id: u64, context: Option<ContextView>) -> TerminalView {
        let mut t = TerminalView::default();
        t.id = TerminalId::from(id);
        t.context = context;
        t
    }

    fn tab(focused: u64) -> TabView {
        let mut t = TabView::default();
        t.focused = TerminalId::from(focused);
        t
    }

    #[test]
    fn fnv1a_matches_reference_vectors() {
        assert_eq!(fnv1a32(""), 0x811c_9dc5);
        assert_eq!(fnv1a32("a"), 0xe40c_292c);
        assert_eq!(fnv1a32("foobar"), 0xbf9c_f968);
    }

    #[test]
    fn tint_slot_is_stable_and_in_slots() {
        assert_eq!(tint_slot("a"), 5);
        for i in 0..100 {
            assert!(TINT_SLOTS.contains(&tint_slot(&format!("/repo/{i}/.git"))));
        }
    }

    #[test]
    fn branch_labels() {
        assert_eq!(
            branch_label(&BranchView::Named("main".into())).as_deref(),
            Some("main")
        );
        let long = "x".repeat(30);
        let want = format!("{}…", "x".repeat(24));
        assert_eq!(branch_label(&BranchView::Named(long)), Some(want));
        assert_eq!(
            branch_label(&BranchView::Detached("1a2b3c4d5".into())).as_deref(),
            Some("@1a2b3c4")
        );
        assert_eq!(branch_label(&BranchView::Unknown), None);
    }

    #[test]
    fn decos_follow_the_focused_terminal() {
        let repo = "/r/.git";
        let mut ws = WorkspaceView::default();
        ws.terminals = vec![
            term(1, None),
            term(2, Some(ctx(repo, None, BranchView::Named("dev".into())))),
        ];
        ws.tabs = vec![tab(1)];
        let mut out = Vec::new();
        tab_decos(&ws, &palette(), &mut out);
        assert_eq!(out, vec![TabDeco::default()]);
        ws.tabs = vec![tab(2)];
        tab_decos(&ws, &palette(), &mut out);
        assert_eq!(
            out,
            vec![TabDeco {
                branch: Some("dev".into()),
                tint: Some(palette()[tint_slot(repo)]),
            }]
        );
    }

    #[test]
    fn same_repo_tabs_share_a_tint_across_worktrees() {
        let mut ws = WorkspaceView::default();
        ws.terminals = vec![
            term(
                1,
                Some(ctx("/r/.git", None, BranchView::Named("main".into()))),
            ),
            term(
                2,
                Some(ctx(
                    "/r/.git",
                    Some("/wt"),
                    BranchView::Named("feat".into()),
                )),
            ),
        ];
        ws.tabs = vec![tab(1), tab(2)];
        let mut out = Vec::new();
        tab_decos(&ws, &palette(), &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].tint.is_some());
        assert_eq!(out[0].tint, out[1].tint);
    }

    #[test]
    fn no_context_no_deco() {
        let mut ws = WorkspaceView::default();
        ws.terminals = vec![term(1, None)];
        ws.tabs = vec![tab(1), tab(9)];
        let mut out = vec![TabDeco {
            branch: Some("stale".into()),
            tint: None,
        }];
        tab_decos(&ws, &palette(), &mut out);
        assert_eq!(out, vec![TabDeco::default(); 2]);
    }
}
