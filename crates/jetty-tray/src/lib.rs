//! The decisions of the tray helper: which desktop notifications to show, what the tray menu lists and what the
//! badge looks like. Everything here is pure: no I/O, and time arrives as `Instant` arguments.

pub mod badge;
pub mod menu;
pub mod policy;

pub use badge::badge_argb;
pub use menu::{MenuState, TrayAction, needs_you_count, tray_model};

pub use policy::{NotifyAction, NotifyPolicy, notification_text};

#[cfg(test)]
mod fixtures {
    use jetty_protocol::{
        AttentionView, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace, StatusView,
        TabId, TerminalId, WindowId, WorkspaceId,
    };

    pub fn tid(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// A terminal titled `t<n>` in `status`, not looked at, attention normal.
    pub fn term(n: u64, status: StatusView) -> OverviewTerminal {
        let mut t = OverviewTerminal::default();
        t.view.id = tid(n);
        t.view.status = status;
        t.title = format!("t{n}");
        t
    }

    pub fn tab(terms: Vec<OverviewTerminal>) -> OverviewTab {
        let mut t = OverviewTab::default();
        t.id = TabId::from(1);
        t.title = "tab".into();
        t.terminals = terms;
        t
    }

    pub fn ws(
        id: u64,
        name: &str,
        window: Option<u64>,
        terms: Vec<OverviewTerminal>,
    ) -> OverviewWorkspace {
        let mut w = OverviewWorkspace::default();
        w.id = WorkspaceId::from(id);
        w.name = name.into();
        w.window = window.map(WindowId::from);
        w.tabs = vec![tab(terms)];
        w
    }

    pub fn view(workspaces: Vec<OverviewWorkspace>) -> OverviewView {
        let mut v = OverviewView::default();
        v.workspaces = workspaces;
        v
    }

    /// One workspace `w` with the given terminals.
    pub fn one(terms: Vec<OverviewTerminal>) -> OverviewView {
        view(vec![ws(1, "w", Some(1), terms)])
    }

    pub fn with(
        mut t: OverviewTerminal,
        f: impl FnOnce(&mut OverviewTerminal),
    ) -> OverviewTerminal {
        f(&mut t);
        t
    }

    pub fn muted() -> impl FnOnce(&mut OverviewTerminal) {
        |t| t.attention = AttentionView::Muted
    }
}
