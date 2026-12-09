//! The workspace cards of the Overview's workspace grouping: which part of
//! its workspace's card each row is, and painting one row's share of it.
//! The rows stay one virtualised list with a height each; a card is painted
//! row by row (a rounded top on its header, a rounded bottom on its last
//! row, a plain fill between), and spaced from the next by a gap that is
//! part of the next header's height but not of its hit area (the list lays
//! it out as bare space). Fills and space only, no lines.

use egui::{Color32, CornerRadius, Painter, Rect, vec2};

use super::model::Row;
use crate::chrome::ChromeColors;

/// The space before each card but the first (and before Recently closed
/// when a card is above it), in points.
pub(crate) const CARD_GAP: f32 = 8.0;
/// How far a card's rows sit in from its sides, and the room under its last
/// row, in points.
pub(super) const CARD_PAD: f32 = 4.0;
/// A card's corner radius, in points.
const CARD_R: u8 = 8;
/// A selected or hovered row's corner radius inside a card: the card's less
/// its inset, so the corners stay concentric.
const ROW_R: u8 = 4;
/// How much of `tab_active` a hovered header takes on.
const HEADER_HOVER: f32 = 0.3;

/// Where a row sits in its workspace's card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CardPart {
    /// In no card: notices, Recently closed, and the status grouping.
    #[default]
    None,
    /// The header of a workspace with rows under it.
    Header,
    /// The header of a collapsed or empty workspace: the whole card.
    HeaderOnly,
    /// A row under the header that is not the last.
    Body,
    /// The card's last row.
    Last,
}

impl CardPart {
    /// A workspace's header.
    pub(super) fn is_header(self) -> bool {
        matches!(self, Self::Header | Self::HeaderOnly)
    }
}

/// Each row's card part, and whether a gap ([`CARD_GAP`]) goes before it:
/// before every card but the first, and before Recently closed when a card
/// is above it.
pub(super) fn card_parts(rows: &[Row]) -> Vec<(CardPart, bool)> {
    let in_card = |r: Option<&Row>| matches!(r, Some(Row::Group { .. } | Row::Terminal { .. }));
    let mut out = Vec::with_capacity(rows.len());
    let mut card_open = false;
    let mut had_card = false;
    for (i, row) in rows.iter().enumerate() {
        let more = in_card(rows.get(i + 1));
        let entry = match row {
            Row::Workspace { .. } => {
                let gap = had_card;
                had_card = true;
                card_open = more;
                let part = if more {
                    CardPart::Header
                } else {
                    CardPart::HeaderOnly
                };
                (part, gap)
            }
            Row::Group { .. } | Row::Terminal { .. } if card_open => {
                card_open = more;
                let part = if more { CardPart::Body } else { CardPart::Last };
                (part, false)
            }
            Row::ClosedHeader { .. } => {
                card_open = false;
                (CardPart::None, had_card)
            }
            _ => {
                card_open = false;
                (CardPart::None, false)
            }
        };
        out.push(entry);
    }
    out
}

/// The colour of de-emphasised text on a row in `part`: `card_dim` inside a
/// card (where `dim` is not readable), `dim` elsewhere.
pub(super) fn dim(part: CardPart, c: &ChromeColors) -> Color32 {
    if part == CardPart::None {
        c.dim
    } else {
        c.card_dim
    }
}

/// How a row is drawn: at rest, under the pointer, or selected.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowLook {
    /// Neither hovered nor selected.
    Rest,
    /// Under the pointer.
    Hovered,
    /// Selected, with the list focused or not.
    Selected {
        /// The list has the keyboard.
        focused: bool,
    },
}

/// Paints `part` of a card in `rect` (the row less any gap before it) with
/// the selection or hover fill, and returns where the row's content goes:
/// `rect` in from the card's sides by [`CARD_PAD`], less the room under a
/// last row.
///
/// The header is a `card_header` band (`tab_active` when selected, half of
/// it with the list unfocused, a little of it hovered: the band is already
/// the shade body rows select with). Body rows lie on `card`; a selected one
/// is `card_header` (half of it unfocused), a hovered one `tab_hover`.
pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    part: CardPart,
    look: RowLook,
    c: &ChromeColors,
) -> Rect {
    let r = CARD_R;
    let radius = match part {
        CardPart::Header => CornerRadius {
            nw: r,
            ne: r,
            sw: 0,
            se: 0,
        },
        CardPart::HeaderOnly => CornerRadius::same(r),
        CardPart::Last => CornerRadius {
            nw: 0,
            ne: 0,
            sw: r,
            se: r,
        },
        CardPart::Body | CardPart::None => CornerRadius::ZERO,
    };
    let inset = rect.shrink2(vec2(CARD_PAD, 0.0));
    if part.is_header() {
        painter.rect_filled(rect, radius, c.card_header);
        let over = match look {
            RowLook::Selected { focused: true } => Some(c.tab_active),
            RowLook::Selected { focused: false } => Some(c.tab_active.gamma_multiply(0.5)),
            RowLook::Hovered => Some(c.tab_active.gamma_multiply(HEADER_HOVER)),
            RowLook::Rest => None,
        };
        if let Some(fill) = over {
            painter.rect_filled(rect, radius, fill);
        }
        return inset;
    }
    painter.rect_filled(rect, radius, c.card);
    let content = if part == CardPart::Last {
        Rect::from_min_max(inset.min, inset.max - vec2(0.0, CARD_PAD))
    } else {
        inset
    };
    let fill = match look {
        RowLook::Selected { focused: true } => Some(c.card_header),
        RowLook::Selected { focused: false } => Some(c.card_header.gamma_multiply(0.5)),
        RowLook::Hovered => Some(c.tab_hover),
        RowLook::Rest => None,
    };
    if let Some(fill) = fill {
        painter.rect_filled(content, CornerRadius::same(ROW_R), fill);
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::chrome_colors;

    #[test]
    fn dim_text_inside_a_card_is_card_dim() {
        let c = chrome_colors(&jetty_config::scheme("crisp-dark").unwrap());
        assert_ne!(c.dim, c.card_dim);
        for part in [
            CardPart::Header,
            CardPart::HeaderOnly,
            CardPart::Body,
            CardPart::Last,
        ] {
            assert_eq!(dim(part, &c), c.card_dim, "{part:?}");
        }
        assert_eq!(dim(CardPart::None, &c), c.dim);
    }
}
