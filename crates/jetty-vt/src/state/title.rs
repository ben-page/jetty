//! `TitleState`: the window title, the icon name and the title stack.

use std::collections::VecDeque;

/// A title or icon name is truncated to this many bytes, at a character boundary.
pub(crate) const MAX_TITLE_BYTES: usize = 1024;

/// How many pushed titles are kept; the oldest is dropped past this (xterm's `MAX_SAVED_TITLES`).
pub(crate) const TITLE_STACK_DEPTH: usize = 10;

/// The window title and icon name, with the stack `CSI 22 t` and `CSI 23 t` save them on.
///
/// `None` is the host's default.
#[derive(Debug, Default)]
pub(crate) struct TitleState {
    title: Option<String>,
    icon_name: Option<String>,
    stack: VecDeque<SavedTitles>,
}

/// One entry of the title stack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedTitles {
    pub(crate) title: Option<String>,
    pub(crate) icon_name: Option<String>,
}

impl TitleState {
    /// Sets the title; `None` is the host's default.
    pub(crate) fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    /// Sets the icon name; `None` is the host's default.
    pub(crate) fn set_icon_name(&mut self, name: Option<String>) {
        self.icon_name = name;
    }

    /// Saves both names, dropping the oldest entry when the stack is full.
    pub(crate) fn push(&mut self) {
        if self.stack.len() == TITLE_STACK_DEPTH {
            self.stack.pop_front();
        }
        self.stack.push_back(SavedTitles {
            title: self.title.clone(),
            icon_name: self.icon_name.clone(),
        });
    }

    /// Takes the newest saved entry, or `None` when the stack is empty.
    #[must_use]
    pub(crate) fn pop(&mut self) -> Option<SavedTitles> {
        self.stack.pop_back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_drops_the_oldest_past_the_depth() {
        let mut titles = TitleState::default();
        for n in 0..=TITLE_STACK_DEPTH {
            titles.set_title(Some(n.to_string()));
            titles.push();
        }
        assert_eq!(titles.stack.len(), TITLE_STACK_DEPTH);
        assert_eq!(titles.stack[0].title.as_deref(), Some("1"));
    }

    #[test]
    fn pop_returns_the_newest_first() {
        let mut titles = TitleState::default();
        for name in ["a", "b"] {
            titles.set_title(Some(name.to_string()));
            titles.push();
        }
        assert_eq!(
            titles.pop().and_then(|saved| saved.title).as_deref(),
            Some("b")
        );
        assert_eq!(
            titles.pop().and_then(|saved| saved.title).as_deref(),
            Some("a")
        );
        assert_eq!(titles.pop(), None);
    }
}
