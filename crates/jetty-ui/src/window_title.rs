//! The window's title: `"<workspace name> | Jetty"`, or `"Jetty"` while no
//! workspace is shown. Taskbars, Alt+Tab and task-manager previews tell
//! windows apart by it.

/// The title of a window showing no workspace (also the title it opens with).
pub const APP_TITLE: &str = "Jetty";

/// The title of a window showing the workspace named `name` (`None`: none
/// shown). A blank name gives [`APP_TITLE`].
#[must_use]
pub fn window_title(name: Option<&str>) -> String {
    match name.map(str::trim) {
        Some(name) if !name.is_empty() => format!("{name} | {APP_TITLE}"),
        _ => APP_TITLE.to_owned(),
    }
}

/// Tracks the title last given to the window, so a new one is built and sent
/// only when the shown workspace's name changes (never once per frame).
#[derive(Debug, Default)]
pub struct WindowTitle {
    /// The workspace name the window's title was last built from; `None`:
    /// [`APP_TITLE`], which the window opens with.
    shown_for: Option<String>,
}

impl WindowTitle {
    /// The title to give the window now that it shows the workspace named
    /// `name` (`None`: none), or `None` when its title is already right.
    pub fn update(&mut self, name: Option<&str>) -> Option<String> {
        if self.shown_for.as_deref() == name {
            return None;
        }
        self.shown_for = name.map(str::to_owned);
        Some(window_title(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_window_is_titled_by_its_workspace_name() {
        assert_eq!(window_title(Some("api")), "api | Jetty");
    }

    #[test]
    fn a_window_without_a_workspace_or_with_a_blank_name_is_titled_jetty() {
        assert_eq!(window_title(None), "Jetty");
        assert_eq!(window_title(Some("")), "Jetty");
        assert_eq!(window_title(Some("  ")), "Jetty");
    }

    #[test]
    fn the_title_is_sent_once_per_name_change() {
        let mut t = WindowTitle::default();
        // The window opens titled "Jetty": nothing to send until a workspace shows.
        assert_eq!(t.update(None), None);
        assert_eq!(t.update(Some("api")), Some("api | Jetty".to_owned()));
        assert_eq!(t.update(Some("api")), None);
        // Renamed, or switched to another workspace.
        assert_eq!(t.update(Some("web")), Some("web | Jetty".to_owned()));
        // Disconnected: back to the app's own title.
        assert_eq!(t.update(None), Some("Jetty".to_owned()));
        assert_eq!(t.update(None), None);
    }
}
