//! A notification a terminal program asked for (OSC 9, 99 or 777), as a value type.

/// The longest notification title kept, in characters.
pub const MAX_NOTIFY_TITLE: usize = 256;
/// The longest notification body kept, in characters.
pub const MAX_NOTIFY_BODY: usize = 2048;

/// Which escape sequence carried the notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifySource {
    /// `OSC 9`.
    Osc9,
    /// `OSC 99` (kitty).
    Osc99,
    /// `OSC 777;notify` (urxvt).
    Osc777,
}

/// How urgent the program says the notification is (OSC 99's `u`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    /// Low.
    Low,
    /// Normal.
    Normal,
    /// Critical.
    Critical,
}

/// When the program wants the notification shown (OSC 99's `o`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occasion {
    /// Always.
    Always,
    /// Only while the window is unfocused.
    Unfocused,
    /// Only while the terminal is not visible.
    Invisible,
}

/// A sanitized notification from a terminal program. The router adds the terminal id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalNotification {
    /// The sequence that carried it.
    pub source: NotifySource,
    /// The title, when the program gave one.
    pub title: Option<String>,
    /// The body.
    pub body: String,
    /// The urgency, when given.
    pub urgency: Option<Urgency>,
    /// The occasion, when given.
    pub occasion: Option<Occasion>,
}

/// Removes control characters, then keeps at most `max` characters.
fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

impl TerminalNotification {
    /// Builds a notification: control characters are removed, the title is capped at
    /// [`MAX_NOTIFY_TITLE`] and the body at [`MAX_NOTIFY_BODY`] characters. `None` when both
    /// end up empty.
    pub fn new(
        source: NotifySource,
        title: Option<&str>,
        body: &str,
        urgency: Option<Urgency>,
        occasion: Option<Occasion>,
    ) -> Option<Self> {
        let title = title
            .map(|t| clean(t, MAX_NOTIFY_TITLE))
            .filter(|t| !t.is_empty());
        let body = clean(body, MAX_NOTIFY_BODY);
        if title.is_none() && body.is_empty() {
            return None;
        }
        Some(Self {
            source,
            title,
            body,
            urgency,
            occasion,
        })
    }

    /// The one-line text for a status message: `"title: body"`, or the body alone.
    pub fn status_text(&self) -> String {
        match (&self.title, self.body.is_empty()) {
            (Some(t), false) => format!("{t}: {}", self.body),
            (Some(t), true) => t.clone(),
            (None, _) => self.body.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_caps_and_strips_controls() {
        let title = "t".repeat(300);
        let body = "é€".repeat(1500);
        let n = TerminalNotification::new(NotifySource::Osc99, Some(&title), &body, None, None)
            .unwrap();
        assert_eq!(
            n.title.as_deref().unwrap().chars().count(),
            MAX_NOTIFY_TITLE
        );
        assert_eq!(n.body.chars().count(), MAX_NOTIFY_BODY);
        assert!(n.body.starts_with("é€"));

        let n = TerminalNotification::new(
            NotifySource::Osc9,
            Some("a\x1bb"),
            "x\ny\x1b[31m",
            Some(Urgency::Low),
            Some(Occasion::Unfocused),
        )
        .unwrap();
        assert_eq!(n.title.as_deref(), Some("ab"));
        assert_eq!(n.body, "xy[31m");
        assert_eq!(n.status_text(), "ab: xy[31m");
        assert_eq!(n.urgency, Some(Urgency::Low));
        assert_eq!(n.occasion, Some(Occasion::Unfocused));
    }

    #[test]
    fn empty_notification_is_none() {
        assert!(TerminalNotification::new(NotifySource::Osc9, None, "", None, None).is_none());
        assert!(
            TerminalNotification::new(NotifySource::Osc9, Some("\x1b"), "\n", None, None).is_none()
        );
        let n = TerminalNotification::new(NotifySource::Osc9, None, "hi", None, None).unwrap();
        assert_eq!(n.status_text(), "hi");
    }
}
