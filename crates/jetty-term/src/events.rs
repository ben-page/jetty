//! The engine's events, turned into [`TermEvent`]s under Jetty's policies.

use jetty_core::MAX_COMMAND_LEN;
use jetty_protocol::MAX_TITLE;
use jetty_vt::{Event, Notification, NotifySource, Sink};

use crate::batch::EventBatch;
use crate::decode::percent_decode;
use crate::marks::push_shell_marks;
use crate::notify::{Osc99, osc9, osc777};
use crate::program_status::{CAPABILITY_REPLY, parse_program_status};
use crate::term::TermEvent;

/// The longest OSC 7 URL accepted; longer ones are dropped.
const MAX_CWD_URL_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024;

/// A [`Sink`] that writes the [`TermEvent`]s and replies the engine's events stand for into an
/// [`EventBatch`], in order.
pub(crate) struct Events<'a> {
    out: &'a mut EventBatch,
    osc99: &'a mut Osc99,
}

impl<'a> Events<'a> {
    /// A sink writing into `out`, assembling OSC 99 chunks in `osc99`.
    #[must_use]
    pub(crate) fn new(out: &'a mut EventBatch, osc99: &'a mut Osc99) -> Self {
        Self { out, osc99 }
    }
}

impl Sink for Events<'_> {
    fn event(&mut self, event: Event) {
        match event {
            Event::Reply(bytes) => self.out.reply(&bytes),
            Event::ProgramStatusQuery => self.out.reply(CAPABILITY_REPLY),
            Event::Bell => self.out.push(TermEvent::Bell),
            Event::Title(title) => {
                let title = sanitize_title(&title);
                self.out.push(if title.is_empty() {
                    TermEvent::ResetTitle
                } else {
                    TermEvent::Title(title)
                });
            }
            Event::TitleReset => self.out.push(TermEvent::ResetTitle),
            Event::Cwd(url) => {
                if let Some((host, path)) = cwd(&url) {
                    self.out.push(TermEvent::Cwd { host, path });
                }
            }
            Event::ShellMark(mark) => push_shell_marks(&mark, |e| self.out.push(e)),
            Event::ProgramStatus(payload) => {
                if let Some(report) = parse_program_status(&payload) {
                    self.out.push(TermEvent::ProgramStatus(report));
                }
            }
            Event::Notification(Notification {
                source,
                title,
                body,
            }) => {
                let parsed = match source {
                    NotifySource::Osc9 => osc9(&body),
                    NotifySource::Osc777 => osc777(&title, &body),
                };
                if let Some(n) = parsed {
                    self.out.push(TermEvent::Notification(n));
                }
            }
            Event::KittyNotification { metadata, payload } => {
                if let Some(n) = self.osc99.feed(&metadata, &payload) {
                    self.out.push(TermEvent::Notification(n));
                }
            }
            // Progress is shown with #63; the icon name is never shown. Events added later are
            // ignored until Jetty has a use for them.
            _ => {}
        }
    }
}

/// Accepts `file://<host>/<percent-encoded absolute path>`, returning the host and the path.
/// Neither may contain a control character.
pub(crate) fn cwd(url: &[u8]) -> Option<(String, String)> {
    if url.len() > MAX_CWD_URL_BYTES {
        return None;
    }
    let rest = url.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let host = String::from_utf8(rest[..slash].to_vec()).ok()?;
    let path = String::from_utf8(percent_decode(&rest[slash..])?).ok()?;
    let clean = |s: &str| !s.chars().any(char::is_control);
    (clean(&host) && clean(&path)).then_some((host, path))
}

/// Whether an OSC 7 host names this machine: empty, `localhost`, or `this_host` (the machine's
/// host name, `None` when unknown), ignoring ASCII case. A folder reported from any other host
/// (a shell over ssh) is not a local folder.
#[must_use]
pub fn is_local_host(host: &str, this_host: Option<&str>) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || this_host.is_some_and(|h| !h.is_empty() && host.eq_ignore_ascii_case(h))
}

/// Strips C0 (including ESC and DEL) and C1 control characters and caps the title at
/// [`MAX_TITLE`] characters.
#[must_use]
pub fn sanitize_title(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
}

#[cfg(test)]
mod tests {
    use jetty_core::{NotifySource as Source, ReportState, StatusReport};
    use jetty_protocol::MAX_TITLE;
    use jetty_vt::{Event, Notification, NotifySource, ProgressReport, ProgressState, Sink};

    use super::{Events, MAX_CWD_URL_BYTES, is_local_host};
    use crate::EventBatch;
    use crate::TermEvent;
    use crate::notify::Osc99;
    use crate::program_status::CAPABILITY_REPLY;

    fn batch(events: impl IntoIterator<Item = Event>) -> EventBatch {
        let mut out = EventBatch::new();
        let mut osc99 = Osc99::default();
        let mut sink = Events::new(&mut out, &mut osc99);
        for e in events {
            sink.event(e);
        }
        out
    }

    fn run(events: impl IntoIterator<Item = Event>) -> Vec<TermEvent> {
        batch(events).events().to_vec()
    }

    #[test]
    fn replies_and_the_status_query_answer_keep_their_order() {
        let b = batch([
            Event::Reply(b"\x1b[0n".to_vec()),
            Event::ProgramStatusQuery,
            Event::Reply(b"\x1b[1;1R".to_vec()),
        ]);
        assert_eq!(b.events(), []);
        assert_eq!(
            b.replies(),
            [b"\x1b[0n".as_slice(), CAPABILITY_REPLY, b"\x1b[1;1R"].concat()
        );
    }

    #[test]
    fn titles_are_sanitised_and_an_empty_one_resets() {
        let title = |t: &str| run([Event::Title(t.to_owned())]);
        assert_eq!(title("a\u{85}b"), [TermEvent::Title("ab".into())]);
        assert_eq!(title(""), [TermEvent::ResetTitle]);
        assert_eq!(title("\u{7}"), [TermEvent::ResetTitle]);
        assert_eq!(run([Event::TitleReset]), [TermEvent::ResetTitle]);
        assert_eq!(
            title(&"t".repeat(1000)),
            [TermEvent::Title("t".repeat(MAX_TITLE))]
        );
    }

    fn cwd_of(host: &str, path: &str) -> TermEvent {
        TermEvent::Cwd {
            host: host.into(),
            path: path.into(),
        }
    }

    #[test]
    fn cwd_keeps_the_host_and_the_path_of_a_file_url() {
        let cwd = |u: &[u8]| run([Event::Cwd(u.to_vec())]);
        assert_eq!(
            cwd(b"file://h/home/u/my%20dir"),
            [cwd_of("h", "/home/u/my dir")]
        );
        assert_eq!(cwd(b"file:///tmp/a"), [cwd_of("", "/tmp/a")]);
        assert_eq!(cwd(b"http://h/x"), []);
        assert_eq!(cwd(b"file://h"), []);
        assert_eq!(cwd(b"file://h/a%zz"), []);
        assert_eq!(cwd(b"file://h/a%00b"), []);
        assert_eq!(cwd(b"file://h\x01/a"), []);
        assert_eq!(cwd(b"file://\xff/a"), []);
        let mut long = b"file:///".to_vec();
        long.resize(long.len() + MAX_CWD_URL_BYTES, b'a');
        assert_eq!(cwd(&long), []);
    }

    #[test]
    fn a_host_is_local_when_empty_localhost_or_this_machine() {
        assert!(is_local_host("", Some("box")));
        assert!(is_local_host("localhost", Some("box")));
        assert!(is_local_host("LocalHost", None));
        assert!(is_local_host("box", Some("box")));
        assert!(is_local_host("BOX", Some("box")));
        assert!(is_local_host("", None));
        assert!(!is_local_host("far", Some("box")));
        assert!(!is_local_host("box.example.org", Some("box")));
        assert!(!is_local_host("box", None));
        assert!(!is_local_host("box", Some("")));
    }

    #[test]
    fn status_reports_are_validated_here() {
        let status = |p: &[u8]| run([Event::ProgramStatus(p.to_vec())]);
        assert_eq!(
            status(b"state=working:progress=40"),
            [TermEvent::ProgramStatus(StatusReport {
                state: ReportState::Working,
                id: None,
                app: None,
                title: None,
                msg: None,
            })]
        );
        assert_eq!(status(b"state=nope"), []);
    }

    fn notification(source: NotifySource, title: &[u8], body: &[u8]) -> Event {
        Event::Notification(Notification {
            source,
            title: title.to_vec(),
            body: body.to_vec(),
        })
    }

    fn only_notification(events: Vec<TermEvent>) -> jetty_core::TerminalNotification {
        match <[TermEvent; 1]>::try_from(events) {
            Ok([TermEvent::Notification(n)]) => n,
            other => panic!("expected one notification, got {other:?}"),
        }
    }

    #[test]
    fn notifications_map_by_source() {
        let n = only_notification(run([notification(
            NotifySource::Osc9,
            b"",
            b"Build finished",
        )]));
        assert_eq!(
            (n.source, n.title, n.body.as_str()),
            (Source::Osc9, None, "Build finished")
        );

        let n = only_notification(run([notification(NotifySource::Osc777, b"T", b"B")]));
        assert_eq!(
            (n.source, n.title.as_deref(), n.body.as_str()),
            (Source::Osc777, Some("T"), "B")
        );
    }

    #[test]
    fn kitty_chunks_assemble_across_events() {
        let chunk = |metadata: &[u8], payload: &[u8]| Event::KittyNotification {
            metadata: metadata.to_vec(),
            payload: payload.to_vec(),
        };
        assert_eq!(run([chunk(b"i=1:d=0", b"Hi")]), []);
        let n = only_notification(run([
            chunk(b"i=1:d=0", b"Hi"),
            chunk(b"i=1:p=body", b"there"),
        ]));
        assert_eq!(
            (n.source, n.title.as_deref(), n.body.as_str()),
            (Source::Osc99, Some("Hi"), "there")
        );
    }

    #[test]
    fn progress_and_icon_names_are_not_forwarded() {
        assert_eq!(
            run([
                Event::Progress(ProgressReport {
                    state: ProgressState::Set,
                    percent: Some(50),
                }),
                Event::IconName("x".into()),
                Event::IconNameReset,
                Event::Bell,
            ]),
            [TermEvent::Bell]
        );
    }
}
