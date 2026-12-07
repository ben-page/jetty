//! The consent dialog's pure parts: its copy, what each answer sends, and
//! the queue of requests that arrive while another dialog is open.

use jetty_protocol::{ClientMsg, ConsentChoice, ConsentView};

/// The dialog's heading and its whole body as plain text: the introduction
/// naming the path, then the exact addition, then the closing notes. (The
/// window draws the addition in its own monospace box between the parts
/// [`intro`] and [`outro`].)
#[must_use]
pub fn dialog_text(v: &ConsentView) -> (String, String) {
    (
        heading(v),
        format!("{}\n\n{}\n\n{}", intro(v), v.addition, outro()),
    )
}

/// The heading.
#[must_use]
pub fn heading(v: &ConsentView) -> String {
    format!("Turn on instant activity updates for {}?", v.agent_name)
}

/// The body above the addition: names the agent and the exact path.
#[must_use]
pub fn intro(v: &ConsentView) -> String {
    format!(
        "Jetty can add hooks to your {} settings so the activity panel updates as soon as a \
         command starts or ends. This adds the following to {}:",
        v.agent_name, v.path
    )
}

/// The body below the addition.
#[must_use]
pub fn outro() -> &'static str {
    "A backup of the current file is saved next to it. Jetty never changes this file without \
     asking. The activity panel keeps working without these hooks."
}

/// Where the user stands with an open consent dialog this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentPick {
    /// No answer yet.
    Open,
    /// Add button.
    Add,
    /// Not now button, Escape, or closing the window.
    NotNow,
    /// Never button.
    Never,
}

/// The answer from this frame's input: the button clicked, if any, or
/// Escape (Not now).
#[must_use]
pub fn pick(button: Option<ConsentPick>, escape: bool) -> ConsentPick {
    match button {
        Some(p) => p,
        None if escape => ConsentPick::NotNow,
        None => ConsentPick::Open,
    }
}

/// The message that answers `adapter`'s request; `None` while still open.
#[must_use]
pub fn reply(adapter: &str, pick: ConsentPick) -> Option<ClientMsg> {
    let choice = match pick {
        ConsentPick::Open => return None,
        ConsentPick::Add => ConsentChoice::Add,
        ConsentPick::NotNow => ConsentChoice::NotNow,
        ConsentPick::Never => ConsentChoice::Never,
    };
    Some(ClientMsg::Consent {
        adapter: adapter.to_owned(),
        choice,
    })
}

/// What closing the window with the dialog open sends: Not now.
#[must_use]
pub fn close_reply(adapter: &str) -> ClientMsg {
    ClientMsg::Consent {
        adapter: adapter.to_owned(),
        choice: ConsentChoice::NotNow,
    }
}

/// Requests waiting for the open dialog to close: at most one per adapter,
/// the latest winning, oldest adapter first.
#[derive(Debug, Default)]
pub struct ConsentQueue {
    waiting: Vec<ConsentView>,
}

impl ConsentQueue {
    /// Queues `v`, replacing a waiting request of the same adapter.
    pub fn push(&mut self, v: ConsentView) {
        match self.waiting.iter_mut().find(|w| w.adapter == v.adapter) {
            Some(w) => *w = v,
            None => self.waiting.push(v),
        }
    }

    /// The next request to show.
    pub fn pop(&mut self) -> Option<ConsentView> {
        (!self.waiting.is_empty()).then(|| self.waiting.remove(0))
    }

    /// How many are waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// Whether none are waiting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(adapter: &str, addition: &str) -> ConsentView {
        let mut v = ConsentView::default();
        v.adapter = adapter.into();
        v.agent_name = "Claude Code".into();
        v.path = "/home/u/.claude/settings.json".into();
        v.addition = addition.into();
        v
    }

    #[test]
    fn dialog_text_names_path_and_shows_exact_addition() {
        let add = "{\n  \"hooks\": {\"Stop\": []}\n}";
        let (h, b) = dialog_text(&view("claude-code", add));
        assert_eq!(h, "Turn on instant activity updates for Claude Code?");
        assert_eq!(
            b,
            format!(
                "Jetty can add hooks to your Claude Code settings so the activity panel updates \
                 as soon as a command starts or ends. This adds the following to \
                 /home/u/.claude/settings.json:\n\n{add}\n\nA backup of the current file is \
                 saved next to it. Jetty never changes this file without asking. The activity \
                 panel keeps working without these hooks."
            )
        );
    }

    #[test]
    fn escape_means_not_now() {
        let p = pick(None, true);
        assert_eq!(p, ConsentPick::NotNow);
        assert_eq!(
            reply("claude-code", p),
            Some(ClientMsg::Consent {
                adapter: "claude-code".into(),
                choice: ConsentChoice::NotNow
            })
        );
        assert_eq!(close_reply("claude-code"), reply("claude-code", p).unwrap());
        assert_eq!(reply("a", pick(None, false)), None);
    }

    #[test]
    fn buttons_map_to_their_choice() {
        let c = |p| match reply("a", p) {
            Some(ClientMsg::Consent { choice, .. }) => choice,
            _ => panic!("no consent"),
        };
        assert_eq!(c(pick(Some(ConsentPick::Add), false)), ConsentChoice::Add);
        assert_eq!(
            c(pick(Some(ConsentPick::NotNow), false)),
            ConsentChoice::NotNow
        );
        assert_eq!(
            c(pick(Some(ConsentPick::Never), false)),
            ConsentChoice::Never
        );
    }

    #[test]
    fn queue_keeps_the_latest_per_adapter_in_arrival_order() {
        let mut q = ConsentQueue::default();
        q.push(view("a", "1"));
        q.push(view("b", "2"));
        q.push(view("a", "3"));
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop().unwrap().addition, "3");
        assert_eq!(q.pop().unwrap().adapter, "b");
        assert!(q.pop().is_none() && q.is_empty());
    }
}
