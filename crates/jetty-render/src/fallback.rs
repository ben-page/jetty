//! Font fallback helpers for [`Atlas`](crate::atlas::Atlas): which family a shaped cell's glyphs
//! came from.
//!
//! A glyph "comes from family F" when the face cosmic-text picked for it (`LayoutGlyph::font_id`)
//! lists F among its family names, compared exactly as cosmic-text and fontdb compare them. The
//! test is by family name rather than by one face id, so a bold or italic cell drawn by the
//! primary family's own bold or italic face counts as the primary family's.

use cosmic_text::{Buffer, fontdb};

/// True if any installed face lists `family` among its names.
pub(crate) fn is_installed(db: &fontdb::Database, family: &str) -> bool {
    db.faces().any(|f| in_family(f, family))
}

/// The family name the primary font resolves to: `configured` (the name the attrs asked for,
/// generic families already mapped by [`fontdb::Database::family_name`]) when it is installed,
/// else the first family name of the face that drew `shaped`'s first glyph (the face
/// cosmic-text's own fallback chose for a missing or generic family). `None` if `shaped` holds
/// no glyph.
pub(crate) fn resolve_primary(
    db: &fontdb::Database,
    configured: &str,
    shaped: &Buffer,
) -> Option<String> {
    if is_installed(db, configured) {
        return Some(configured.to_owned());
    }
    let id = shaped.layout_runs().find_map(|r| r.glyphs.first())?.font_id;
    db.face(id)?.families.first().map(|(n, _)| n.clone())
}

/// True if `shaped` holds at least one glyph and every glyph came from `family`.
pub(crate) fn all_from(db: &fontdb::Database, shaped: &Buffer, family: &str) -> bool {
    let mut any = false;
    for run in shaped.layout_runs() {
        for g in run.glyphs {
            if !db.face(g.font_id).is_some_and(|f| in_family(f, family)) {
                return false;
            }
            any = true;
        }
    }
    any
}

fn in_family(face: &fontdb::FaceInfo, family: &str) -> bool {
    face.families.iter().any(|(n, _)| n == family)
}
