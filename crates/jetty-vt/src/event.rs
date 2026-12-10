//! What a terminal reports to its embedder while it consumes bytes.

/// Something the terminal reports while it consumes bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// Bytes for the PTY, already filtered by [`Config::replies`](crate::Config::replies).
    Reply(Vec<u8>),
    /// The bell rang.
    Bell,
    /// The window title changed. Truncated; invalid UTF-8 is replaced.
    Title(String),
    /// The window title was reset.
    TitleReset,
    /// The icon name changed.
    IconName(String),
    /// The icon name was reset.
    IconNameReset,
    /// The working directory changed (OSC 7). The payload is raw; the host parses the URL.
    Cwd(Vec<u8>),
    /// A shell integration mark (OSC 133 or 633).
    ShellMark(ShellMark),
    /// A program status payload (OSC 7501), raw, after the `7501;`.
    ProgramStatus(Vec<u8>),
    /// A program status query (`OSC 7501;?`); the host answers with a reply of its own, in order.
    ProgramStatusQuery,
    /// A desktop notification (OSC 9 or OSC 777).
    Notification(Notification),
    /// One chunk of a kitty notification (OSC 99), raw.
    KittyNotification {
        /// The `key=value` metadata before the `;`.
        metadata: Vec<u8>,
        /// The payload after the `;`.
        payload: Vec<u8>,
    },
    /// A progress report (OSC 9;4).
    Progress(ProgressReport),
}

/// A shell integration mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellMark {
    /// The protocol the mark arrived on.
    pub protocol: MarkProtocol,
    /// The byte after `133;` or `633;`.
    pub kind: u8,
    /// The rest of the payload split on `;`, raw. At most 16 fields: a mark with more is dropped, not truncated, and
    /// reaches neither a row nor an event.
    pub fields: Vec<Vec<u8>>,
}

impl ShellMark {
    /// The value of the first field of the form `key=value`.
    #[must_use]
    pub fn option(&self, key: &[u8]) -> Option<&[u8]> {
        self.fields.iter().find_map(|field| {
            field
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix(b"="))
        })
    }
}

/// The escape sequence a [`ShellMark`] arrived on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkProtocol {
    /// OSC 133.
    Osc133,
    /// OSC 633.
    Osc633,
}

/// A desktop notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// The sequence it arrived on.
    pub source: NotifySource,
    /// The title; empty for OSC 9.
    pub title: Vec<u8>,
    /// The body.
    pub body: Vec<u8>,
}

/// The escape sequence a [`Notification`] arrived on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifySource {
    /// OSC 9.
    Osc9,
    /// OSC 777.
    Osc777,
}

/// A progress report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgressReport {
    /// What the progress indicator should show.
    pub state: ProgressState,
    /// The percentage, when the state carries one.
    pub percent: Option<u8>,
}

/// The state of a [`ProgressReport`], numbered 0 to 4 on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    /// Hide the indicator.
    Remove,
    /// Show a percentage.
    Set,
    /// Show an error.
    Error,
    /// Show an indicator with no percentage.
    Indeterminate,
    /// Show a paused indicator.
    Paused,
}

/// Receives every event of a feed, synchronously, in the byte order of what caused them. Must not block.
pub trait Sink {
    /// Handles one event.
    fn event(&mut self, event: Event);
}

impl Sink for Vec<Event> {
    fn event(&mut self, event: Event) {
        self.push(event);
    }
}

/// A [`Sink`] that drops every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct Discard;

impl Sink for Discard {
    fn event(&mut self, _event: Event) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_mark_option_finds_the_first_key() {
        let mark = ShellMark {
            protocol: MarkProtocol::Osc133,
            kind: b'A',
            fields: vec![b"0".to_vec(), b"aid=1".to_vec(), b"aid=2".to_vec()],
        };
        assert_eq!(mark.option(b"aid"), Some(&b"1"[..]));
        assert_eq!(mark.option(b"jetty"), None);
    }

    #[test]
    fn vec_is_a_sink() {
        let mut events = Vec::new();
        events.event(Event::Bell);
        assert_eq!(events, [Event::Bell]);
    }
}
