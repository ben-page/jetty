//! Selected text bigger than one frame. A `SelectedText` over the protocol's
//! frame cap cannot be written; the answer is empty, with a notice.

use jetty_protocol::{MAX_FRAME, ServerMsg};

/// Largest selection answered in full: a frame's room, less 1 MiB for the
/// message's own framing.
pub const MAX_SELECTION_BYTES: usize = MAX_FRAME - 1024 * 1024;

/// What a client is told when its selection is over the limit.
const TOO_LARGE: &str = "The selection is larger than 63 MiB and was not copied.";

/// The answer to one selection: the `SelectedText` (empty when `text` is
/// longer than `limit` bytes) and, in that case, the `Notice` to show.
/// Every request is answered by exactly one `SelectedText`: the client
/// queues one copy target per request.
pub(crate) fn selected_text_reply(text: String, limit: usize) -> (ServerMsg, Option<ServerMsg>) {
    if text.len() > limit {
        return (
            ServerMsg::SelectedText {
                text: String::new(),
            },
            Some(ServerMsg::Notice {
                text: TOO_LARGE.to_owned(),
            }),
        );
    }
    (ServerMsg::SelectedText { text }, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_of_the_limit_frames_under_the_frame_cap() {
        let (m, n) = selected_text_reply("x".repeat(MAX_SELECTION_BYTES), MAX_SELECTION_BYTES);
        assert_eq!(n, None);
        let mut sink = std::io::sink();
        jetty_protocol::write_msg(&mut sink, &m).expect("frames under MAX_FRAME");
    }

    #[test]
    fn under_the_cap_answers_the_text() {
        let (m, n) = selected_text_reply("abc".into(), 3);
        assert_eq!(m, ServerMsg::SelectedText { text: "abc".into() });
        assert_eq!(n, None);
    }

    #[test]
    fn over_the_cap_answers_empty_with_a_notice() {
        let (m, n) = selected_text_reply("abcd".into(), 3);
        assert_eq!(
            m,
            ServerMsg::SelectedText {
                text: String::new()
            }
        );
        assert_eq!(
            n,
            Some(ServerMsg::Notice {
                text: "The selection is larger than 63 MiB and was not copied.".into()
            })
        );
    }
}
