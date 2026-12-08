//! jetty-vt events as the case format's output entries.

use jetty_vt::{Event, MarkProtocol, NotifySource, ProgressState};

use crate::engine::Output;
use crate::spec::escape;

/// The output entry for an event: a reply, or the event's canonical text.
pub(super) fn output(event: Event) -> Output {
    match event {
        Event::Reply(bytes) => Output::Reply(bytes),
        other => Output::Event(text(&other)),
    }
}

fn text(event: &Event) -> String {
    let text = |bytes: &[u8]| escape(bytes);
    match event {
        Event::Bell => "bell".into(),
        Event::Title(title) => format!("title {}", text(title.as_bytes())),
        Event::TitleReset => "title-reset".into(),
        Event::IconName(name) => format!("icon-name {}", text(name.as_bytes())),
        Event::IconNameReset => "icon-name-reset".into(),
        Event::Cwd(payload) => format!("cwd {}", text(payload)),
        Event::ShellMark(mark) => {
            let protocol = match mark.protocol {
                MarkProtocol::Osc133 => "133",
                MarkProtocol::Osc633 => "633",
            };
            let mut out = format!("shell-mark {protocol};{}", text(&[mark.kind]));
            for field in &mark.fields {
                out.push(';');
                out.push_str(&text(field));
            }
            out
        }
        Event::ProgramStatus(payload) => format!("program-status {}", text(payload)),
        Event::ProgramStatusQuery => "program-status-query".into(),
        Event::Notification(note) => match note.source {
            NotifySource::Osc9 => format!("notify-9 {}", text(&note.body)),
            NotifySource::Osc777 => {
                format!("notify-777 {};{}", text(&note.title), text(&note.body))
            }
        },
        Event::KittyNotification { metadata, payload } => {
            format!("notify-99 {};{}", text(metadata), text(payload))
        }
        Event::Progress(report) => {
            let state = match report.state {
                ProgressState::Remove => "remove",
                ProgressState::Set => "set",
                ProgressState::Error => "error",
                ProgressState::Indeterminate => "indeterminate",
                ProgressState::Paused => "paused",
            };
            let percent = report
                .percent
                .map_or_else(|| "-".to_owned(), |p| p.to_string());
            format!("progress {state} {percent}")
        }
        other => format!("unknown {other:?}"),
    }
}
