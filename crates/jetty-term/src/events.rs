//! The engine's events, turned into [`TermEvent`]s under Jetty's policies.

use jetty_core::MAX_COMMAND_LEN;
use jetty_protocol::MAX_TITLE;
use jetty_vt::{Event, Notification, NotifySource, Sink};

use crate::decode::percent_decode;
use crate::marks::push_shell_marks;
use crate::notify::{Osc99, osc9, osc777};
use crate::program_status::{CAPABILITY_REPLY, parse_program_status};
use crate::term::TermEvent;

/// The longest OSC 7 URL accepted; longer ones are dropped.
const MAX_CWD_URL_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024;

/// A [`Sink`] that appends the [`TermEvent`]s the engine's events stand for, in order.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into TermState in Task 4")
)]
pub(crate) struct Events<'a> {
    out: &'a mut Vec<TermEvent>,
    osc99: &'a mut Osc99,
}

impl<'a> Events<'a> {
    /// A sink appending to `out`, assembling OSC 99 chunks in `osc99`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "wired into TermState in Task 4")
    )]
    #[must_use]
    pub(crate) fn new(out: &'a mut Vec<TermEvent>, osc99: &'a mut Osc99) -> Self {
        Self { out, osc99 }
    }
}

impl Sink for Events<'_> {
    fn event(&mut self, event: Event) {
        match event {
            Event::Reply(bytes) => self.out.push(TermEvent::PtyWrite(bytes)),
            Event::ProgramStatusQuery => self
                .out
                .push(TermEvent::PtyWrite(CAPABILITY_REPLY.to_vec())),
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
            Event::Cwd(url) => self.out.extend(cwd(&url).map(TermEvent::Cwd)),
            Event::ShellMark(mark) => push_shell_marks(&mark, self.out),
            Event::ProgramStatus(payload) => self
                .out
                .extend(parse_program_status(&payload).map(TermEvent::ProgramStatus)),
            Event::Notification(Notification {
                source,
                title,
                body,
            }) => {
                let parsed = match source {
                    NotifySource::Osc9 => osc9(&body),
                    NotifySource::Osc777 => osc777(&title, &body),
                };
                self.out.extend(parsed.map(TermEvent::Notification));
            }
            Event::KittyNotification { metadata, payload } => self.out.extend(
                self.osc99
                    .feed(&metadata, &payload)
                    .map(TermEvent::Notification),
            ),
            // Progress is shown with #63; the icon name is never shown. Events added later are
            // ignored until Jetty has a use for them.
            _ => {}
        }
    }
}

/// Accepts `file://<host>/<percent-encoded absolute path>`; the host is ignored.
pub(crate) fn cwd(url: &[u8]) -> Option<String> {
    if url.len() > MAX_CWD_URL_BYTES {
        return None;
    }
    let rest = url.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let path = String::from_utf8(percent_decode(&rest[slash..])?).ok()?;
    (!path.chars().any(char::is_control)).then_some(path)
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

    use super::{Events, MAX_CWD_URL_BYTES};
    use crate::TermEvent;
    use crate::notify::Osc99;
    use crate::program_status::CAPABILITY_REPLY;

    fn run(events: impl IntoIterator<Item = Event>) -> Vec<TermEvent> {
        let mut out = Vec::new();
        let mut osc99 = Osc99::default();
        let mut sink = Events::new(&mut out, &mut osc99);
        for e in events {
            sink.event(e);
        }
        out
    }

    #[test]
    fn replies_and_the_status_query_answer_keep_their_order() {
        assert_eq!(
            run([
                Event::Reply(b"\x1b[0n".to_vec()),
                Event::ProgramStatusQuery,
                Event::Reply(b"\x1b[1;1R".to_vec()),
            ]),
            [
                TermEvent::PtyWrite(b"\x1b[0n".to_vec()),
                TermEvent::PtyWrite(CAPABILITY_REPLY.to_vec()),
                TermEvent::PtyWrite(b"\x1b[1;1R".to_vec()),
            ]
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

    #[test]
    fn cwd_takes_the_path_of_a_file_url_from_any_host() {
        let cwd = |u: &[u8]| run([Event::Cwd(u.to_vec())]);
        assert_eq!(
            cwd(b"file://h/home/u/my%20dir"),
            [TermEvent::Cwd("/home/u/my dir".into())]
        );
        assert_eq!(cwd(b"file:///tmp/a"), [TermEvent::Cwd("/tmp/a".into())]);
        assert_eq!(cwd(b"http://h/x"), []);
        assert_eq!(cwd(b"file://h"), []);
        assert_eq!(cwd(b"file://h/a%zz"), []);
        assert_eq!(cwd(b"file://h/a%00b"), []);
        let mut long = b"file:///".to_vec();
        long.resize(long.len() + MAX_CWD_URL_BYTES, b'a');
        assert_eq!(cwd(&long), []);
    }

    #[test]
    fn status_reports_are_validated_here() {
        let status = |p: &[u8]| run([Event::ProgramStatus(p.to_vec())]);
        assert_eq!(
            status(b"state=working:progress=40"),
            [TermEvent::ProgramStatus(StatusReport {
                state: ReportState::Working,
                id: None,
                kind: None,
                progress: Some(40),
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
