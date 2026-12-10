//! Titles, icon names and the title stack.

use crate::event::Event;
use crate::ops::Ctx;
use crate::state::{MAX_TITLE_BYTES, SavedTitles};

/// Which names a title pop restores: the selector of `CSI 23 t`. Dispatch decodes it for `CSI 22 t` too, to reject an
/// unknown selector, but a push saves both names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleParts {
    Both,
    IconName,
    Title,
}

impl TitleParts {
    fn icon_name(self) -> bool {
        matches!(self, Self::Both | Self::IconName)
    }

    fn title(self) -> bool {
        matches!(self, Self::Both | Self::Title)
    }
}

/// Sets the icon name and the title (`OSC 0`), reporting the icon name first.
pub(crate) fn set_icon_and_title(ctx: &mut Ctx<'_>, payload: &[u8]) {
    let name = label(payload);
    apply_icon_name(ctx, name.clone());
    apply_title(ctx, name);
}

/// Sets the title (`OSC 2`); an empty payload resets it.
pub(crate) fn set_title(ctx: &mut Ctx<'_>, payload: &[u8]) {
    apply_title(ctx, label(payload));
}

/// Sets the icon name (`OSC 1`); an empty payload resets it.
pub(crate) fn set_icon_name(ctx: &mut Ctx<'_>, payload: &[u8]) {
    apply_icon_name(ctx, label(payload));
}

/// Pushes the icon name and the title onto the title stack (`CSI 22 t`). Both are saved whichever names the
/// selector picks.
pub(crate) fn push_titles(ctx: &mut Ctx<'_>) {
    ctx.state.title.push();
}

/// Pops the title stack (`CSI 23 t`) and restores the names in `parts`; an empty stack changes nothing.
pub(crate) fn pop_titles(ctx: &mut Ctx<'_>, parts: TitleParts) {
    if let Some(saved) = ctx.state.title.pop() {
        restore(ctx, saved, parts);
    }
}

fn restore(ctx: &mut Ctx<'_>, saved: SavedTitles, parts: TitleParts) {
    if parts.icon_name() {
        apply_icon_name(ctx, saved.icon_name);
    }
    if parts.title() {
        apply_title(ctx, saved.title);
    }
}

fn apply_title(ctx: &mut Ctx<'_>, title: Option<String>) {
    ctx.state.title.set_title(title.clone());
    ctx.emit(title.map_or(Event::TitleReset, Event::Title));
}

fn apply_icon_name(ctx: &mut Ctx<'_>, name: Option<String>) {
    ctx.state.title.set_icon_name(name.clone());
    ctx.emit(name.map_or(Event::IconNameReset, Event::IconName));
}

/// The text of a title payload, or `None` for an empty one. Invalid UTF-8 is replaced; the text is cut at
/// [`MAX_TITLE_BYTES`] on a character boundary. Only the bytes that can survive the cut are decoded.
fn label(payload: &[u8]) -> Option<String> {
    if payload.is_empty() {
        return None;
    }
    // A UTF-8 character is at most 4 bytes and lossy decoding never shortens the text, so any character that
    // starts inside the kept prefix ends inside this slice.
    let head = &payload[..payload.len().min(MAX_TITLE_BYTES + 3)];
    let mut text = String::from_utf8_lossy(head).into_owned();
    text.truncate(text.floor_char_boundary(MAX_TITLE_BYTES));
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_decodes_truncates_and_resets() {
        assert_eq!(label(b""), None);
        assert_eq!(label(b"a\xffb").as_deref(), Some("a\u{FFFD}b"));
        assert_eq!(label(&[b'a'; 2000]).map(|text| text.len()), Some(1024));
        let mut payload = vec![b'a'; 1023];
        payload.extend("é".as_bytes());
        assert_eq!(label(&payload), Some("a".repeat(1023)));
    }
}
