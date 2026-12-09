//! Recording shell marks on rows.

use crate::event::{MarkProtocol, ShellMark};
use crate::grid::MarkKinds;
use crate::ops::Ctx;

/// What a recognised mark does to the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MarkAction {
    kinds: MarkKinds,
    /// Whether to start a fresh line first, so the mark begins a row.
    fresh_line: bool,
    exit_status: Option<i32>,
}

impl MarkAction {
    fn new(kinds: MarkKinds) -> Self {
        Self {
            kinds,
            fresh_line: false,
            exit_status: None,
        }
    }
}

/// The action of `mark`, or `None` for a mark that changes no row.
fn classify(mark: &ShellMark) -> Option<MarkAction> {
    let action = match (mark.protocol, mark.kind) {
        (MarkProtocol::Osc133, b'A' | b'N') => MarkAction {
            fresh_line: true,
            ..MarkAction::new(MarkKinds::PROMPT)
        },
        (MarkProtocol::Osc133, b'P') => match mark.option(b"k") {
            None | Some(b"i") => MarkAction::new(MarkKinds::PROMPT),
            Some(_) => return None,
        },
        (MarkProtocol::Osc633, b'A') => MarkAction::new(MarkKinds::PROMPT),
        (_, b'B') => MarkAction::new(MarkKinds::INPUT),
        (_, b'C') => MarkAction::new(MarkKinds::OUTPUT),
        (protocol, b'D') => MarkAction {
            exit_status: exit_status(protocol, mark),
            ..MarkAction::new(MarkKinds::COMMAND_END)
        },
        _ => return None,
    };
    Some(action)
}

/// The exit status a command-end mark reports.
///
/// OSC 133 lets an `err=` option take precedence over the exit-code field: empty means success, any other
/// value reports an error, so a status of zero is never taken from an `err=` that names one.
fn exit_status(protocol: MarkProtocol, mark: &ShellMark) -> Option<i32> {
    let code = mark.fields.first().and_then(|field| parse_status(field));
    if protocol == MarkProtocol::Osc633 {
        return code;
    }
    match mark.option(b"err") {
        None => code,
        Some(b"") => Some(0),
        Some(err) => parse_status(err)
            .filter(|&status| status != 0)
            .or(code.filter(|&status| status != 0)),
    }
}

fn parse_status(field: &[u8]) -> Option<i32> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// Records `mark` on the cursor's row, after a fresh line for the marks that start a prompt.
pub(crate) fn record(ctx: &mut Ctx<'_>, mark: &ShellMark) {
    let Some(action) = classify(mark) else {
        return;
    };
    let cwd = ctx.state.cwd.clone();
    let screen = ctx.screen();
    if action.fresh_line && (screen.cursor.col() != 0 || screen.cursor.pending_wrap()) {
        screen.carriage_return();
        screen.linefeed();
    }
    let row = screen.grid.row_mut(screen.cursor.row());
    row.set_marks(row.marks() | action.kinds);
    row.set_cwd(cwd);
    if action.kinds.contains(MarkKinds::COMMAND_END) {
        row.set_exit_status(action.exit_status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::MarkProtocol;

    fn mark(protocol: MarkProtocol, kind: u8, fields: &[&str]) -> ShellMark {
        ShellMark {
            protocol,
            kind,
            fields: fields.iter().map(|f| f.as_bytes().to_vec()).collect(),
        }
    }

    fn kinds(protocol: MarkProtocol, kind: u8, fields: &[&str]) -> Option<(MarkKinds, bool)> {
        classify(&mark(protocol, kind, fields)).map(|a| (a.kinds, a.fresh_line))
    }

    fn status(protocol: MarkProtocol, fields: &[&str]) -> Option<i32> {
        classify(&mark(protocol, b'D', fields)).and_then(|a| a.exit_status)
    }

    const P133: MarkProtocol = MarkProtocol::Osc133;
    const P633: MarkProtocol = MarkProtocol::Osc633;

    #[test]
    fn prompt_kinds() {
        let prompt = |fresh| Some((MarkKinds::PROMPT, fresh));
        assert_eq!(kinds(P133, b'A', &[]), prompt(true));
        assert_eq!(kinds(P133, b'N', &[]), prompt(true));
        assert_eq!(kinds(P633, b'A', &[]), prompt(false));
        assert_eq!(kinds(P133, b'P', &[]), prompt(false));
        assert_eq!(kinds(P133, b'P', &["k=i"]), prompt(false));
        for k in ["k=c", "k=r", "k=s"] {
            assert_eq!(kinds(P133, b'P', &[k]), None, "{k}");
        }
    }

    #[test]
    fn input_output_and_end() {
        for protocol in [P133, P633] {
            assert_eq!(kinds(protocol, b'B', &[]), Some((MarkKinds::INPUT, false)));
            assert_eq!(kinds(protocol, b'C', &[]), Some((MarkKinds::OUTPUT, false)));
            assert_eq!(
                kinds(protocol, b'D', &[]),
                Some((MarkKinds::COMMAND_END, false))
            );
        }
    }

    #[test]
    fn exit_status() {
        let cases: [(&[&str], Option<i32>); 10] = [
            (&["0"], Some(0)),
            (&["127"], Some(127)),
            (&[], None),
            (&["abc"], None),
            (&["1", "err="], Some(0)),
            (&["0", "err=2"], Some(2)),
            (&["3", "err=oops"], Some(3)),
            (&["0", "err=oops"], None),
            (&["0", "err=0"], None),
            (&["aid=1"], None),
        ];
        for (fields, expected) in cases {
            assert_eq!(status(P133, fields), expected, "133 {fields:?}");
        }
        assert_eq!(status(P633, &["2"]), Some(2));
        assert_eq!(status(P633, &[]), None);
    }

    #[test]
    fn other_kinds_record_nothing() {
        for &kind in b"LIZ" {
            assert_eq!(kinds(P133, kind, &[]), None);
        }
        for &kind in b"EP" {
            assert_eq!(kinds(P633, kind, &[]), None);
        }
    }
}
