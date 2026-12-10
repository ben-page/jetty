//! Glyph atlas: a CPU-side RGBA sheet that starts at 512x512 and doubles up to 4096x4096, a
//! shaping/rasterizing front end built on cosmic-text, and dirty-rect tracking so the GPU copy
//! is updated with sub-rectangle uploads only.
//!
//! [`Sheet`] (packing, growth, dirty rects, eviction; `sheet.rs`) is pure and unit-tested.
//! `raster.rs` turns shaped glyph images into one RGBA bitmap and `families.rs` lists the
//! installed families. [`Atlas`] keeps the cache and the font state. Its unit tests draw with the
//! font bundled for tests (`testdata/fonts/`); the ignored GPU tests (`tests/gpu_smoke.rs`) draw
//! it on a real adapter.
//!
//! Growth keeps every glyph's pixel position, so cached glyph rects stay valid (instances store
//! texel coordinates; the shader normalizes by the texture size). When the sheet is full at the
//! maximum size it is **evicted**: cleared, the glyph cache dropped and [`Atlas::epoch`] bumped,
//! so every grid rebuilds its instances. This never panics; a glyph larger than the maximum sheet
//! is simply not drawn.

use crate::emoji::wants_emoji_font;
use crate::fallback;
use crate::ligature::{MAX_LIGATURE_RUN, RunShaper};
use crate::raster;
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight, Wrap, fontdb,
};
use jetty_config::FontSettings;
use std::collections::HashMap;

pub(crate) use crate::families::FontFamilies;
pub(crate) use crate::sheet::{INITIAL_SIZE, MAX_SIZE, Rect, Sheet};

/// The family an unset `font.family` asks for when the system names no monospace family
/// (cosmic-text's generic monospace, which `FontSystem::new` also names). When it is not
/// installed, cosmic-text's fallback picks a face.
pub(crate) const DEFAULT_MONOSPACE_FAMILY: &str = "Noto Sans Mono";
/// The locale of an atlas built by [`Atlas::with_font_db`].
const FONT_DB_LOCALE: &str = "en-US";

/// Glyph cache entries (blank ones included) before the cache is cleared and the epoch bumped.
pub(crate) const MAX_CACHE_ENTRIES: usize = 65_536;
/// Zero-width chars kept after a cell's base char; the rest are dropped before keying/shaping.
/// The same cap the server applies to rows it sends.
pub(crate) const MAX_ZEROWIDTH_PER_CELL: usize = jetty_protocol::MAX_ZEROWIDTH_PER_CELL;

/// Truncates cell text to the base char plus [`MAX_ZEROWIDTH_PER_CELL`] more chars.
#[must_use]
pub(crate) fn truncate_cell_text(text: &str) -> &str {
    match text.char_indices().nth(1 + MAX_ZEROWIDTH_PER_CELL) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// Largest accepted glyph bitmap edge: below the sheet size and at most 16 cells, but at least
/// 256 px (color emoji bitmaps are ~136 px even in small cells).
#[must_use]
pub(crate) fn max_glyph_edge(cell_w: f32, cell_h: f32) -> u32 {
    let cells = (cell_w.max(cell_h) * 16.0) as u32;
    cells.clamp(256, MAX_SIZE - 2)
}

/// True if a `w` x `h` glyph box may be rasterized (checked before any buffer is allocated).
#[must_use]
pub(crate) fn glyph_box_ok(w: i64, h: i64, cell_w: f32, cell_h: f32) -> bool {
    let max = i64::from(max_glyph_edge(cell_w, cell_h));
    w > 0 && h > 0 && w <= max && h <= max
}

/// Metrics of one cell, in physical pixels (whole numbers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CellMetrics {
    /// Cell width.
    pub w: f32,
    /// Cell height.
    pub h: f32,
    /// Underline/strike thickness.
    pub line_th: f32,
    /// Underline top, from the cell top.
    pub underline_y: f32,
    /// Strike-through top, from the cell top.
    pub strike_y: f32,
}

/// A rasterized glyph: its texel rect and where it sits relative to its cell's top-left.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlyphInfo {
    /// Texels in the sheet.
    pub src: Rect,
    /// Offset of the bitmap's top-left from the cell's top-left, in px.
    pub offset: [f32; 2],
    /// Color bitmap (emoji, premultiplied RGBA) rather than a coverage mask.
    pub color: bool,
}

#[derive(Clone, Copy)]
enum Slot {
    Unknown,
    Blank,
    Glyph(GlyphInfo),
}

/// Shapes and rasterizes cell text into the [`Sheet`], caching by (text, bold, italic).
pub(crate) struct Atlas {
    fonts: FontSystem,
    swash: SwashCache,
    scratch: Buffer,
    family: Option<String>,
    /// The family name the primary font resolved to (see [`fallback::resolve_primary`]); set
    /// by `measure`, so once per font change.
    primary: Option<String>,
    /// The configured fallback list, as last set.
    fallbacks: Vec<String>,
    /// The installed entries of `fallbacks`, in order; missing families are skipped here.
    usable_fallbacks: Vec<String>,
    emoji: String,
    px: f32,
    /// Cell metrics for the current font and scale.
    pub metrics: CellMetrics,
    cache: HashMap<String, [Slot; 4]>,
    /// The packed sheet.
    pub sheet: Sheet,
    epoch: u64,
    tmp: Vec<u8>,
    rasterized: u32,
    #[cfg(test)]
    fallback_trials: u32,
}

impl Atlas {
    /// Creates an atlas on the system's fonts for `font` at `scale` (pixels per point) using
    /// `emoji` for emoji. `system_monospace` is called once, here, whether or not `font.family`
    /// is set; an unset family, now or after [`Atlas::set_font`], asks for the first installed
    /// family it names (see [`Atlas::monospace_family`]).
    #[must_use]
    pub(crate) fn new(
        font: &FontSettings,
        emoji: &str,
        scale: f32,
        system_monospace: impl FnOnce() -> Vec<String>,
    ) -> Self {
        // cosmic-text's own loader: the system's fonts and the system's locale (which picks its
        // per-script fallbacks). Building the second `FontSystem` below only filters faces
        // already in memory.
        let (locale, db) = FontSystem::new().into_locale_and_db();
        Self::with_locale_and_db(locale, db, font, emoji, scale, system_monospace)
    }

    /// Creates an atlas that draws with the faces in `db` alone (no system font is read) for
    /// `font` at `scale` using `emoji` for emoji. An unset `font.family` asks for
    /// [`DEFAULT_MONOSPACE_FAMILY`], as [`Atlas::new`] does with no system answer. cosmic-text's
    /// per-script fallbacks use the locale `en-US`, so the result does not depend on the
    /// machine's.
    #[must_use]
    pub(crate) fn with_font_db(
        db: fontdb::Database,
        font: &FontSettings,
        emoji: &str,
        scale: f32,
    ) -> Self {
        Self::with_locale_and_db(FONT_DB_LOCALE.to_owned(), db, font, emoji, scale, Vec::new)
    }

    fn with_locale_and_db(
        locale: String,
        mut db: fontdb::Database,
        font: &FontSettings,
        emoji: &str,
        scale: f32,
        system_monospace: impl FnOnce() -> Vec<String>,
    ) -> Self {
        let monospace = Self::monospace_family(&db, system_monospace);
        db.set_monospace_family(monospace);
        let mut fonts = FontSystem::new_with_locale_and_db(locale, db);
        let px = (font.size_px * scale).max(1.0);
        let mut scratch = Buffer::new(&mut fonts, Metrics::new(px, (px * 1.3).ceil()));
        // A ligature run (up to `MAX_LIGATURE_RUN` cells) is wider than the scratch buffer and
        // must stay on one line; a single cell never reaches the edge either way.
        scratch.set_wrap(Wrap::None);
        let mut a = Self {
            fonts,
            swash: SwashCache::new(),
            scratch,
            family: font.family.clone(),
            primary: None,
            fallbacks: font.fallbacks.clone(),
            usable_fallbacks: Vec::new(),
            emoji: emoji.to_owned(),
            px,
            metrics: CellMetrics {
                w: 1.0,
                h: 1.0,
                line_th: 1.0,
                underline_y: 0.0,
                strike_y: 0.0,
            },
            cache: HashMap::new(),
            sheet: Sheet::with_limits(INITIAL_SIZE, MAX_SIZE),
            epoch: 0,
            tmp: Vec::new(),
            rasterized: 0,
            #[cfg(test)]
            fallback_trials: 0,
        };
        a.resolve_fallbacks();
        a.measure();
        a
    }

    /// The family an unset `font.family` asks for in `db`: the first of the families
    /// `system_monospace` names (the system's monospace font, in the order to try them) that
    /// `db` holds, else [`DEFAULT_MONOSPACE_FAMILY`]. A name `db` does not hold (a font
    /// fontconfig reads and fontdb cannot, such as a bitmap font, or a desktop's family name
    /// with a style word in it) counts as no answer, and the next name is tried. Asked once,
    /// whether or not `font.family` is set, so a family cleared later ([`Atlas::set_font`])
    /// gets the same answer without asking again.
    fn monospace_family(
        db: &fontdb::Database,
        system_monospace: impl FnOnce() -> Vec<String>,
    ) -> String {
        system_monospace()
            .into_iter()
            .find(|name| fallback::is_installed(db, name))
            .unwrap_or_else(|| DEFAULT_MONOSPACE_FAMILY.to_owned())
    }

    /// Switches font/scale and the fallback list: drops cached glyphs, re-measures, bumps the
    /// epoch.
    pub(crate) fn set_font(&mut self, font: &FontSettings, scale: f32) {
        self.family.clone_from(&font.family);
        self.px = (font.size_px * scale).max(1.0);
        if self.fallbacks != font.fallbacks {
            self.fallbacks.clone_from(&font.fallbacks);
            self.resolve_fallbacks();
        }
        self.clear();
        self.measure();
    }

    /// Switches the fallback families (tried in order for text the primary family cannot
    /// draw): a different list drops cached glyphs and bumps the epoch; the same list changes
    /// nothing. Families that are not installed are skipped, with a warning naming each.
    #[cfg(test)]
    fn set_fallbacks(&mut self, families: &[String]) {
        if self.fallbacks != families {
            self.fallbacks = families.to_vec();
            self.resolve_fallbacks();
            self.clear();
        }
    }

    /// Recomputes `usable_fallbacks`; runs once per list change, so each warning is logged
    /// once per change. Names are compared exactly (case included), as fontdb does.
    fn resolve_fallbacks(&mut self) {
        let db = self.fonts.db();
        self.usable_fallbacks.clear();
        for name in &self.fallbacks {
            if fallback::is_installed(db, name) {
                self.usable_fallbacks.push(name.clone());
            } else {
                tracing::warn!(
                    "font fallback {name:?} is not installed (family names are case-sensitive); \
                     skipped"
                );
            }
        }
    }

    /// Switches the emoji font: a different name drops cached glyphs and bumps the epoch; the
    /// same name changes nothing.
    pub(crate) fn set_emoji_font(&mut self, emoji: &str) {
        if self.emoji != emoji {
            emoji.clone_into(&mut self.emoji);
            self.clear();
        }
    }

    /// Increments whenever previously returned glyph rects became invalid (eviction or font
    /// change). Consumers must rebuild their instances when it changes.
    #[must_use]
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The fallback family a cache miss for regular `text` is shaped with; `None` when the
    /// primary shaping stands (the primary family, or cosmic-text's own fallback).
    #[cfg(test)]
    fn family_used(&mut self, text: &str) -> Option<String> {
        self.family_used_styled(text, false, false)
    }

    #[cfg(test)]
    fn family_used_styled(&mut self, text: &str, bold: bool, italic: bool) -> Option<String> {
        let i = self.shape_cell(truncate_cell_text(text), bold, italic)?;
        Some(self.usable_fallbacks[i].clone())
    }

    #[cfg(test)]
    fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// The installed font families, read from the font database already in memory (no file
    /// I/O): each face's first family name.
    #[must_use]
    pub(crate) fn font_families(&self) -> FontFamilies {
        FontFamilies::from_faces(
            self.fonts
                .db()
                .faces()
                .filter_map(|f| f.families.first().map(|(n, _)| (n.as_str(), f.monospaced))),
        )
    }

    /// Glyphs rasterized since the last call.
    pub(crate) fn take_rasterized(&mut self) -> u32 {
        std::mem::take(&mut self.rasterized)
    }

    fn clear(&mut self) {
        self.cache.clear();
        self.sheet.evict();
        self.epoch += 1;
    }

    fn measure(&mut self) {
        let line = (self.px * 1.3).ceil();
        self.scratch.set_metrics(Metrics::new(self.px, line));
        self.scratch.set_size(None, Some(line * 2.0));
        let family = self
            .family
            .as_deref()
            .map_or(Family::Monospace, Family::Name);
        self.scratch
            .set_text("M", &Attrs::new().family(family), Shaping::Advanced, None);
        self.scratch.shape_until_scroll(&mut self.fonts, false);
        let db = self.fonts.db();
        self.primary = fallback::resolve_primary(db, db.family_name(&family), &self.scratch);
        let (mut w, mut baseline) = ((self.px * 0.6).ceil(), self.px);
        if let Some(run) = self.scratch.layout_runs().next() {
            baseline = run.line_y;
            if let Some(g) = run.glyphs.first() {
                w = g.w.ceil().max(1.0);
            }
        }
        let th = (self.px / 14.0).round().max(1.0);
        self.metrics = CellMetrics {
            w,
            h: line,
            line_th: th,
            underline_y: (baseline + (line - baseline) * 0.5).round().min(line - th),
            strike_y: (baseline - self.px * 0.3).round().max(0.0),
        };
    }

    /// The glyph for `text` (a cell's base char plus zero-width chars), rasterizing on first
    /// use. `None` for blank text or a glyph that cannot fit the sheet.
    pub(crate) fn glyph(&mut self, text: &str, bold: bool, italic: bool) -> Option<GlyphInfo> {
        let text = truncate_cell_text(text);
        let v = usize::from(bold) | (usize::from(italic) << 1);
        if let Some(slots) = self.cache.get(text) {
            match slots[v] {
                Slot::Glyph(g) => return Some(g),
                Slot::Blank => return None,
                Slot::Unknown => {}
            }
        }
        if self.cache.len() >= MAX_CACHE_ENTRIES {
            self.clear();
        }
        let slot = self.rasterize(text, bold, italic);
        self.cache
            .entry(text.to_owned())
            .or_insert([Slot::Unknown; 4])[v] = slot;
        match slot {
            Slot::Glyph(g) => Some(g),
            _ => None,
        }
    }

    /// Shapes `text` into the scratch buffer (runs on cache misses only).
    ///
    /// Emoji use the emoji font. Other text is shaped with the primary family; if any glyph
    /// came from another family, each installed fallback is tried in order and the first that
    /// draws every glyph itself wins (its index is returned). If none does, the primary shaping
    /// (with cosmic-text's own fallback) stands.
    fn shape_cell(&mut self, text: &str, bold: bool, italic: bool) -> Option<usize> {
        let attrs = Attrs::new()
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal });
        let emoji = wants_emoji_font(text);
        let primary = if emoji {
            Family::Name(&self.emoji)
        } else {
            self.family
                .as_deref()
                .map_or(Family::Monospace, Family::Name)
        };
        let shape = |scratch: &mut Buffer, fonts: &mut FontSystem, family: Family<'_>| {
            scratch.set_text(text, &attrs.clone().family(family), Shaping::Advanced, None);
            scratch.shape_until_scroll(fonts, false);
        };
        shape(&mut self.scratch, &mut self.fonts, primary);
        if emoji || self.usable_fallbacks.is_empty() {
            return None;
        }
        let db = self.fonts.db();
        if self
            .primary
            .as_deref()
            .is_some_and(|p| fallback::all_from(db, &self.scratch, p))
        {
            return None;
        }
        for (i, name) in self.usable_fallbacks.iter().enumerate() {
            #[cfg(test)]
            {
                self.fallback_trials += 1;
            }
            shape(&mut self.scratch, &mut self.fonts, Family::Name(name));
            if fallback::all_from(self.fonts.db(), &self.scratch, name) {
                return Some(i);
            }
        }
        shape(&mut self.scratch, &mut self.fonts, primary);
        None
    }

    fn rasterize(&mut self, text: &str, bold: bool, italic: bool) -> Slot {
        if text.chars().all(|c| c.is_whitespace() || c == '\0') {
            return Slot::Blank;
        }
        self.shape_cell(text, bold, italic);

        let parts = raster::collect_parts(&self.scratch, &mut self.swash, &mut self.fonts);
        let Some(bounds) = raster::bounds(&parts) else {
            return Slot::Blank;
        };
        let (bw, bh) = bounds.size();
        if !glyph_box_ok(bw, bh, self.metrics.w, self.metrics.h) {
            return Slot::Blank;
        }
        let (w, h) = (bw as u32, bh as u32);
        let Some(color) = raster::paint(&parts, bounds, &mut self.tmp) else {
            return Slot::Blank;
        };
        let rect = if let Some(r) = self.sheet.alloc(w, h) {
            r
        } else {
            // Full at the maximum size: evict everything and retry once.
            self.clear();
            let Some(r) = self.sheet.alloc(w, h) else {
                return Slot::Blank;
            };
            r
        };
        self.sheet.write(rect, &self.tmp);
        self.rasterized += 1;
        Slot::Glyph(GlyphInfo {
            src: rect,
            offset: [bounds.x0 as f32, bounds.y0 as f32],
            color,
        })
    }
}

impl RunShaper for Atlas {
    /// Shapes each char of `text` alone, then `text` as one run, exactly as
    /// [`glyph`](Atlas::glyph) would (fallbacks included), and compares the glyphs (font and id)
    /// in order. Runs only on the ligature planner's cache misses; allocates nothing.
    fn joins(&mut self, text: &str, bold: bool, italic: bool) -> bool {
        type Shaped = Option<(cosmic_text::fontdb::ID, u16)>;
        fn only_glyph(scratch: &Buffer) -> Shaped {
            let mut glyphs = scratch.layout_runs().flat_map(|r| r.glyphs.iter());
            match (glyphs.next(), glyphs.next()) {
                (Some(g), None) => Some((g.font_id, g.glyph_id)),
                _ => None,
            }
        }
        let mut own: [Shaped; MAX_LIGATURE_RUN] = [None; MAX_LIGATURE_RUN];
        let mut n = 0;
        let mut utf8 = [0; 4];
        for ch in text.chars() {
            let Some(slot) = own.get_mut(n) else {
                // Longer than any run the planner asks about.
                return false;
            };
            self.shape_cell(ch.encode_utf8(&mut utf8), bold, italic);
            *slot = only_glyph(&self.scratch);
            n += 1;
        }
        self.shape_cell(text, bold, italic);
        let mut i = 0;
        for g in self.scratch.layout_runs().flat_map(|r| r.glyphs.iter()) {
            if i >= n || own[i] != Some((g.font_id, g.glyph_id)) {
                return true;
            }
            i += 1;
        }
        i != n
    }
}

/// The family of the font bundled for tests: Liberation Mono Regular, in `testdata/fonts/`
/// (ADR-0024). It draws Latin and Hebrew and has no programming ligatures.
#[cfg(test)]
pub(crate) const TEST_FAMILY: &str = "Liberation Mono";

/// The font bundled for tests, as its file's bytes.
#[cfg(test)]
pub(crate) const TEST_FONT_DATA: &[u8] =
    include_bytes!("../testdata/fonts/LiberationMono-Regular.ttf");

/// A font database holding only the font bundled for tests.
#[cfg(test)]
pub(crate) fn test_font_db() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_font_data(TEST_FONT_DATA.to_vec());
    db
}

/// The test atlas: [`test_font_db`] alone (no system font is read), `family` as the primary,
/// the default size at scale 1. Panics, naming it, when `family` is not in that database.
#[cfg(test)]
pub(crate) fn test_atlas(family: &str) -> Atlas {
    let db = test_font_db();
    assert!(
        fallback::is_installed(&db, family),
        "font family {family:?} is not in the test font database (it holds {TEST_FAMILY:?})"
    );
    let mut font = FontSettings::default();
    font.family = Some(family.to_owned());
    Atlas::with_font_db(db, &font, "Noto Color Emoji", 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zerowidth_flood_is_truncated() {
        let flood = format!("a{}", "\u{301}".repeat(1000));
        let t = truncate_cell_text(&flood);
        assert_eq!(t.chars().count(), 1 + MAX_ZEROWIDTH_PER_CELL);
        assert!(t.starts_with('a'));
        assert_eq!(truncate_cell_text("e\u{301}"), "e\u{301}");
        assert_eq!(truncate_cell_text(""), "");
    }

    #[test]
    fn oversized_glyph_box_is_rejected_before_alloc() {
        assert!(glyph_box_ok(136, 128, 9.0, 18.0), "color emoji bitmap fits");
        assert!(
            !glyph_box_ok(4095, 10, 9.0, 18.0),
            "wider than sheet minus gutter"
        );
        assert!(!glyph_box_ok(10, 100_000, 9.0, 18.0));
        assert!(!glyph_box_ok(
            i64::from(i32::MAX),
            i64::from(i32::MAX),
            9.0,
            18.0
        ));
        assert!(!glyph_box_ok(0, 5, 9.0, 18.0));
        assert!(max_glyph_edge(1000.0, 2000.0) <= MAX_SIZE - 2);
    }

    /// Whether `names` is in strictly increasing case-insensitive order (exact order breaking
    /// ties), so sorted and without duplicates.
    fn sorted_unique(names: &[String]) -> bool {
        names.windows(2).all(|w| {
            let key = |s: &String| (s.to_lowercase(), s.clone());
            key(&w[0]) < key(&w[1])
        })
    }

    #[test]
    fn font_families_are_sorted_unique_and_monospace_is_a_subset() {
        let faces = [
            ("Noto Sans", false),
            ("DejaVu Sans Mono", true),
            ("noto sans", false),
            ("DejaVu Sans Mono", true),
            ("Noto Sans", false),
            (".Hidden", true),
            ("Fira Code", true),
            ("Fira Code", false),
        ];
        let f = FontFamilies::from_faces(faces);
        assert_eq!(
            f.all,
            ["DejaVu Sans Mono", "Fira Code", "Noto Sans", "noto sans"]
        );
        assert_eq!(f.monospace, ["DejaVu Sans Mono", "Fira Code"]);

        // A real database with the bundled face loaded twice lists its family once.
        let mut db = test_font_db();
        db.load_font_data(TEST_FONT_DATA.to_vec());
        assert_eq!(db.len(), 2);
        let atlas = Atlas::with_font_db(db, &FontSettings::default(), "Noto Color Emoji", 1.0);
        let f = atlas.font_families();
        assert_eq!(f.all, [TEST_FAMILY]);
        assert!(sorted_unique(&f.all), "{:?}", f.all);
        assert!(sorted_unique(&f.monospace), "{:?}", f.monospace);
        assert!(f.monospace.iter().all(|m| f.all.contains(m)));
    }

    #[test]
    fn the_test_atlas_holds_only_the_bundled_family() {
        let atlas = test_atlas(TEST_FAMILY);
        let f = atlas.font_families();
        assert_eq!(f.all, [TEST_FAMILY], "no system font was read");
        assert_eq!(f.monospace, [TEST_FAMILY]);
    }

    /// An atlas on [`test_font_db`] for `family` that asks `system_monospace` for the system's
    /// monospace family, as [`Atlas::new`] does. The tests that use it check the database's
    /// monospace family, not `primary`: the database holds one family, so `primary` resolves
    /// to it whatever is asked for.
    fn atlas_asking(family: Option<&str>, system_monospace: impl FnOnce() -> Vec<String>) -> Atlas {
        let mut font = FontSettings::default();
        font.family = family.map(str::to_owned);
        Atlas::with_locale_and_db(
            FONT_DB_LOCALE.to_owned(),
            test_font_db(),
            &font,
            "Noto Color Emoji",
            1.0,
            system_monospace,
        )
    }

    #[test]
    fn with_no_system_answer_an_unset_family_asks_for_the_documented_font() {
        // The name the settings texts give (docs/user/settings.md, the `family` rustdoc and hint).
        let atlas = atlas_asking(None, Vec::new);
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            "Noto Sans Mono"
        );
        assert_eq!(DEFAULT_MONOSPACE_FAMILY, "Noto Sans Mono");
    }

    #[test]
    fn an_unset_family_asks_for_the_system_monospace_family() {
        let atlas = atlas_asking(None, || vec![TEST_FAMILY.to_owned()]);
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            TEST_FAMILY
        );
    }

    #[test]
    fn a_family_cleared_after_a_set_start_asks_for_the_system_monospace_family() {
        let mut asked = 0;
        let mut atlas = atlas_asking(Some(TEST_FAMILY), || {
            asked += 1;
            vec![TEST_FAMILY.to_owned()]
        });
        assert_eq!(asked, 1, "asked once, at start, with the family set");
        // A live clear (the settings dialog's preview) does not ask again: it reuses the answer.
        atlas.set_font(&FontSettings::default(), 1.0);
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            TEST_FAMILY
        );
    }

    #[test]
    fn a_system_family_that_is_not_installed_is_no_answer() {
        let atlas = atlas_asking(None, || vec!["No Such Family 7f3a".to_owned()]);
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            DEFAULT_MONOSPACE_FAMILY
        );
    }

    #[test]
    fn a_system_family_that_is_not_installed_falls_through_to_the_next() {
        // The desktop's family with its style word, not installed, then without it, installed.
        let styled = format!("{TEST_FAMILY} Bold");
        let atlas = atlas_asking(None, || {
            vec![
                styled,
                TEST_FAMILY.to_owned(),
                "No Such Family 7f3a".to_owned(),
            ]
        });
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            TEST_FAMILY
        );
    }

    #[test]
    fn no_installed_system_family_asks_for_the_documented_font() {
        let atlas = atlas_asking(None, || {
            vec![
                "No Such Family 7f3a".to_owned(),
                "No Such Family 9c1e".to_owned(),
            ]
        });
        assert_eq!(
            atlas.fonts.db().family_name(&Family::Monospace),
            DEFAULT_MONOSPACE_FAMILY
        );
    }

    #[test]
    #[should_panic(expected = "\"No Such Family 7f3a\" is not in the test font database")]
    fn a_missing_family_fails_the_test() {
        let _ = test_atlas("No Such Family 7f3a");
    }

    #[test]
    fn changing_the_emoji_font_drops_cached_glyphs() {
        // The emoji font is not in the test database; the cache and the epoch are what is tested.
        let mut atlas = test_atlas(TEST_FAMILY);
        atlas.glyph("😀", false, false);
        assert!(atlas.cache_len() > 0, "the emoji glyph was cached");
        let before = atlas.epoch();
        atlas.set_emoji_font("Other");
        assert_eq!(atlas.cache_len(), 0);
        assert_eq!(atlas.epoch(), before + 1);
    }

    #[test]
    fn a_right_to_left_glyph_sits_in_its_cell() {
        // The test font draws Hebrew; it lacks Arabic, whose letter draws the font's missing-glyph
        // box, still laid out right to left.
        let mut atlas = test_atlas(TEST_FAMILY);
        let cell = atlas.metrics.w;
        for (text, bold, italic) in [
            ("\u{5d0}", false, false),
            ("\u{5d0}\u{5b8}", false, false),
            ("\u{627}", false, false),
            ("\u{5d0}", true, false),
            ("\u{5d0}", false, true),
            ("\u{627}", true, true),
            ("a", false, false),
            ("M", false, false),
        ] {
            let g = atlas
                .glyph(text, bold, italic)
                .unwrap_or_else(|| panic!("no font draws {text:?}"));
            let (left, right) = (g.offset[0], g.offset[0] + g.src.w as f32);
            // The one regular face's synthetic italic leans a pixel past the right edge; the bug
            // put the glyph about 7 em to the right.
            let lean = if italic { 1.0 } else { 0.0 };
            assert!(
                left >= 0.0 && right <= cell + lean,
                "{text:?} bold={bold} italic={italic}: [{left}, {right}] outside cell width {cell}"
            );
        }
        // Left-to-right offsets are as they were before the fix.
        assert_eq!(
            atlas.glyph("a", false, false).map(|g| g.offset),
            Some([0.0, 6.0])
        );
        assert_eq!(
            atlas.glyph("M", false, false).map(|g| g.offset),
            Some([0.0, 4.0])
        );
    }

    #[test]
    fn bold_and_italic_draw_from_the_one_regular_face() {
        // The test font has no bold or italic face: every style still draws, in its cell, and
        // italic is the regular face leaned (cosmic-text's synthetic italic).
        let mut atlas = test_atlas(TEST_FAMILY);
        let cell = atlas.metrics.w;
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            let g = atlas
                .glyph("d", bold, italic)
                .unwrap_or_else(|| panic!("bold={bold} italic={italic}: no glyph"));
            let (left, right) = (g.offset[0], g.offset[0] + g.src.w as f32);
            assert!(
                left >= 0.0 && right <= cell + 2.0,
                "bold={bold} italic={italic}: [{left}, {right}] in a {cell} px cell"
            );
        }
        assert_eq!(atlas.cache_len(), 1, "one entry, four styles");
        assert_eq!(atlas.take_rasterized(), 4);
        let pixels = |atlas: &mut Atlas, italic: bool| {
            let g = atlas.glyph("d", false, italic).expect("a glyph");
            let rows = (g.src.y..g.src.y + g.src.h).map(|y| {
                (g.src.x..g.src.x + g.src.w)
                    .map(|x| atlas.sheet.pixel(x, y)[3])
                    .collect::<Vec<_>>()
            });
            (g.offset, rows.collect::<Vec<_>>())
        };
        assert_ne!(
            pixels(&mut atlas, false),
            pixels(&mut atlas, true),
            "italic leans"
        );
    }

    #[test]
    fn a_character_the_font_lacks_draws_the_missing_glyph_box() {
        // Neither the test font nor a fallback draws these: each gets the font's missing-glyph
        // box, inside its cell, and a cache entry of its own.
        let mut atlas = test_atlas(TEST_FAMILY);
        let cell = atlas.metrics;
        let boxes: Vec<GlyphInfo> = ["中", "\u{627}", "\u{10ffff}"]
            .iter()
            .map(|t| {
                atlas
                    .glyph(t, false, false)
                    .unwrap_or_else(|| panic!("{t:?}: no glyph"))
            })
            .collect();
        for g in &boxes {
            assert_eq!(
                (g.src.w, g.src.h),
                (boxes[0].src.w, boxes[0].src.h),
                "{g:?}"
            );
            assert_eq!(g.offset, boxes[0].offset, "{g:?}");
            assert!(
                g.offset[0] >= 0.0 && g.offset[0] + g.src.w as f32 <= cell.w,
                "{g:?}"
            );
            assert!(
                g.offset[1] >= 0.0 && g.offset[1] + g.src.h as f32 <= cell.h,
                "{g:?}"
            );
        }
        assert_eq!(atlas.cache_len(), 3);
    }

    #[test]
    fn same_emoji_font_changes_nothing() {
        let mut atlas = test_atlas(TEST_FAMILY);
        atlas.glyph("😀", false, false);
        let (len, before) = (atlas.cache_len(), atlas.epoch());
        atlas.set_emoji_font("Noto Color Emoji");
        assert_eq!(atlas.cache_len(), len);
        assert_eq!(atlas.epoch(), before);
    }

    /// An atlas on the system's fonts with primary `DejaVu Sans Mono` and `fallbacks`; fails the
    /// test, naming the family, when it or a family in `needs` is not installed. Only tests
    /// marked `#[ignore = "needs <family>"]` use it: the gate reads no system font.
    fn atlas_with(fallbacks: &[&str], needs: &[&str]) -> Atlas {
        let dejavu = "DejaVu Sans Mono";
        let needs: Vec<&str> = std::iter::once(dejavu)
            .chain(needs.iter().copied())
            .collect();
        atlas_for(dejavu, fallbacks, &needs)
    }

    /// An atlas on the system's fonts with primary `primary` and `fallbacks`; fails the test,
    /// naming the family, when a family in `needs` is not installed (`#[ignore]`d tests only).
    fn atlas_for(primary: &str, fallbacks: &[&str], needs: &[&str]) -> Atlas {
        let mut font = FontSettings::default();
        font.family = Some(primary.to_owned());
        font.fallbacks = fallbacks.iter().map(|&f| f.to_owned()).collect();
        let atlas = Atlas::new(&font, "Noto Color Emoji", 1.0, Vec::new);
        for family in needs {
            assert!(
                fallback::is_installed(atlas.fonts.db(), family),
                "font family {family:?} is not installed"
            );
        }
        atlas
    }

    #[test]
    #[ignore = "needs JetBrains Mono"]
    fn jetbrains_mono_joins_arrows() {
        let jb = "JetBrains Mono";
        let mut atlas = atlas_for(jb, &[], &[jb]);
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(
                atlas.joins("->", bold, italic),
                "bold {bold} italic {italic}"
            );
        }
        assert!(atlas.joins("=>", false, false));
        assert!(atlas.joins("!=", false, false));
        assert!(!atlas.joins("+-", false, false));
        assert!(!atlas.joins(",.", false, false));
        // The joined run rasterizes as one glyph about two cells wide.
        let g = atlas.glyph("->", false, false).expect("a glyph");
        assert!(g.src.w as f32 > atlas.metrics.w, "{g:?}");
        assert!(g.src.w as f32 <= 2.0 * atlas.metrics.w + 2.0, "{g:?}");
        // A 16-char run shapes on one line (the scratch buffer must not wrap it).
        let long = "=".repeat(crate::ligature::MAX_LIGATURE_RUN);
        let g = atlas.glyph(&long, false, false).expect("a glyph");
        assert!(g.src.h as f32 <= atlas.metrics.h, "one line: {g:?}");
    }

    #[test]
    fn a_font_without_ligatures_joins_nothing() {
        let mut atlas = test_atlas(TEST_FAMILY);
        for run in ["->", "=>", "!=", "===", "<=", "::", "+-"] {
            assert!(!atlas.joins(run, false, false), "{run}");
        }
        let long = "=".repeat(crate::ligature::MAX_LIGATURE_RUN);
        assert!(!atlas.joins(&long, false, false));
        let g = atlas.glyph(&long, false, false).expect("a glyph");
        assert!(
            g.src.h as f32 <= atlas.metrics.h,
            "one line, not wrapped: {g:?}"
        );
    }

    #[test]
    #[ignore = "needs Noto Sans Mono CJK SC"]
    fn missing_primary_resolves_to_the_face_that_draws_latin() {
        let (missing, cjk) = ("No Such Family 7f3a", "Noto Sans Mono CJK SC");
        let mut atlas = atlas_for(missing, &[cjk], &[cjk]);
        assert_eq!(
            atlas.family_used("a"),
            None,
            "Latin stays with the face cosmic-text chose for the missing primary"
        );
        assert_eq!(atlas.family_used("中").as_deref(), Some(cjk));
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono and Noto Sans Mono CJK SC"]
    fn fallback_family_draws_a_char_the_primary_lacks() {
        let cjk = "Noto Sans Mono CJK SC";
        let mut atlas = atlas_with(&[cjk], &[cjk]);
        assert_eq!(atlas.family_used("中").as_deref(), Some(cjk));
        assert!(atlas.glyph("中", false, false).is_some());
        assert_eq!(atlas.family_used("a"), None, "the primary draws Latin");

        let before = atlas.epoch();
        atlas.set_fallbacks(&[cjk.to_owned()]);
        assert_eq!(atlas.epoch(), before, "the same list changes nothing");
        assert!(atlas.cache_len() > 0);
        atlas.set_fallbacks(&[]);
        assert_eq!(atlas.epoch(), before + 1, "a new list bumps the epoch");
        assert_eq!(atlas.cache_len(), 0, "and drops cached glyphs");
        assert_eq!(atlas.family_used("中"), None);
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono, Noto Sans CJK JP and Noto Sans Mono CJK SC"]
    fn fallbacks_are_tried_in_order_and_missing_ones_skipped() {
        let (jp, sc) = ("Noto Sans CJK JP", "Noto Sans Mono CJK SC");
        let mut atlas = atlas_with(&["No Such Family 7f3a", jp, sc], &[jp, sc]);
        assert_eq!(atlas.family_used("中").as_deref(), Some(jp));
        atlas.set_fallbacks(&[sc.to_owned(), jp.to_owned()]);
        assert_eq!(atlas.family_used("中").as_deref(), Some(sc));
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono and Noto Sans Mono CJK SC"]
    fn bold_and_italic_primary_faces_do_not_fall_back() {
        let cjk = "Noto Sans Mono CJK SC";
        let mut atlas = atlas_with(&[cjk], &[cjk]);
        for (bold, italic) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                atlas.family_used_styled("a", bold, italic),
                None,
                "bold {bold} italic {italic} Latin comes from DejaVu Sans Mono's own faces"
            );
        }
        assert_eq!(
            atlas.family_used_styled("中", true, false).as_deref(),
            Some(cjk)
        );
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono and Noto Sans Mono CJK SC"]
    fn cache_hits_never_reach_the_fallback_logic() {
        let cjk = "Noto Sans Mono CJK SC";
        let mut atlas = atlas_with(&[cjk], &[cjk]);
        atlas.glyph("中", false, false);
        let trials = atlas.fallback_trials;
        assert!(trials > 0, "the miss consulted the fallbacks");
        for _ in 0..10 {
            atlas.glyph("中", false, false);
        }
        assert_eq!(atlas.fallback_trials, trials, "hits never shape again");
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono and Noto Sans Mono CJK SC"]
    fn emoji_keep_the_emoji_font() {
        let cjk = "Noto Sans Mono CJK SC";
        let mut atlas = atlas_with(&[cjk], &[cjk]);
        assert_eq!(atlas.family_used("😀"), None);
        assert_eq!(atlas.fallback_trials, 0, "emoji never try the fallbacks");
    }

    #[test]
    #[ignore = "needs DejaVu Sans Mono and Noto Sans Mono CJK SC"]
    fn set_font_applies_the_fallback_list() {
        let cjk = "Noto Sans Mono CJK SC";
        let mut atlas = atlas_with(&[], &[cjk]);
        assert_eq!(atlas.family_used("中"), None);
        let mut font = FontSettings::default();
        font.family = Some("DejaVu Sans Mono".to_owned());
        font.fallbacks = vec![cjk.to_owned()];
        atlas.set_font(&font, 1.0);
        assert_eq!(atlas.family_used("中").as_deref(), Some(cjk));
    }

    #[test]
    fn glyph_cache_is_bounded() {
        let mut atlas = test_atlas(TEST_FAMILY);
        let epoch = atlas.epoch();
        // Distinct all-blank keys (NUL / space mixes) cost no rasterization.
        for i in 0..(MAX_CACHE_ENTRIES + 100) {
            let key: String = (0..18)
                .map(|b| if i >> b & 1 == 1 { ' ' } else { '\0' })
                .collect();
            assert!(atlas.glyph(&key, false, false).is_none());
            assert!(atlas.cache_len() <= MAX_CACHE_ENTRIES);
        }
        assert!(
            atlas.epoch() > epoch,
            "overflow cleared the cache through the epoch"
        );
    }

    #[test]
    fn cache_holds_a_large_screen_of_distinct_glyphs() {
        // The test font lacks these, so each draws its missing-glyph box: one cache entry and
        // one sheet allocation per char all the same.
        let mut atlas = test_atlas(TEST_FAMILY);
        let epoch = atlas.epoch();
        for i in 0..20_000u32 {
            let c = char::from_u32(0x4E00 + i).unwrap();
            atlas.glyph(&c.to_string(), false, false);
        }
        assert_eq!(atlas.cache_len(), 20_000);
        assert_eq!(atlas.epoch(), epoch, "no eviction below the sheet limit");
    }
}
