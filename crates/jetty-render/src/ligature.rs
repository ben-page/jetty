//! Optional programming ligatures (`[font] ligatures`, off by default).
//!
//! Each cell is normally shaped alone. With ligatures on, [`LigaturePlanner::plan`] finds the
//! runs of a row a font draws differently when shaped together (`->`, `=>`, `!=`, `===`, `::`):
//! only runs of 2 to [`MAX_LIGATURE_RUN`] ASCII-punctuation cells with one style are candidates,
//! so letters (`fi`, `www`) are never joined. The grid then draws a joined run as one glyph
//! placed from its first cell, in that cell's glyph slot (ADR-0027), over every background and
//! clipped to the run plus one cell on each side (ADR-0032); every cell keeps its background,
//! underline and strike.
//!
//! Whether a candidate joins is a font question ([`RunShaper`]); the answers are cached by text,
//! so a steady screen shapes nothing.

use crate::boxdraw::box_segments;
use crate::color::Palette;
use jetty_config::Rgb;
use jetty_protocol::{DecodedCell, flags};
use std::collections::HashMap;

/// Longest run of cells shaped as one (longer punctuation runs are split).
pub(crate) const MAX_LIGATURE_RUN: usize = 16;
/// Cached answers before the cache is cleared.
pub(crate) const LIGATURE_CACHE_MAX: usize = 4096;

// A joined run's text is rasterized through `Atlas::glyph`, which keeps a base char plus
// `MAX_ZEROWIDTH_PER_CELL` more: a run must never be longer, or it would draw truncated.
const _: () = assert!(MAX_LIGATURE_RUN <= 1 + crate::atlas::MAX_ZEROWIDTH_PER_CELL);

/// Whether shaping `text` as one run draws differently from shaping each char alone (a ligature
/// or contextual alternate): some glyph id differs from the char's own glyph id.
pub(crate) trait RunShaper {
    /// True if `text` (in the bold/italic face) draws differently as one run.
    fn joins(&mut self, text: &str, bold: bool, italic: bool) -> bool;
}

/// A run of cells drawn as one glyph: `first` column, `len` cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JoinedRun {
    /// Column of the run's first cell.
    pub first: u16,
    /// Cells in the run (2 to [`MAX_LIGATURE_RUN`]).
    pub len: u8,
}

/// Finds the joined runs of a row and caches the font's answers by text.
///
/// Ownership: the renderer's shared state owns one while ligatures are on; it is dropped when
/// they are turned off. The runs buffer is reused, so a plan allocates only on a cache miss.
#[derive(Debug, Default)]
pub(crate) struct LigaturePlanner {
    /// `[regular, bold, italic, bold italic]` answers per candidate text.
    cache: HashMap<String, [Option<bool>; 4]>,
    runs: Vec<JoinedRun>,
}

impl LigaturePlanner {
    /// An empty planner.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Drops every cached answer (the font changed).
    pub(crate) fn clear(&mut self) {
        self.cache.clear();
    }

    /// The joined runs of one row, in column order. Candidates are maximal runs of
    /// 2..=[`MAX_LIGATURE_RUN`] cells that are each one ASCII punctuation char
    /// (`char::is_ascii_punctuation`), not wide, not hidden, not box drawing, with the same fg
    /// color and bold/italic flags. Only candidates the shaper `joins` are returned.
    pub(crate) fn plan(
        &mut self,
        cells: &[DecodedCell],
        palette: &Palette,
        shaper: &mut dyn RunShaper,
    ) -> &[JoinedRun] {
        self.runs.clear();
        let mut c = 0;
        while c < cells.len() {
            let Some(key) = candidate_key(&cells[c], palette) else {
                c += 1;
                continue;
            };
            let mut end = c + 1;
            while end < cells.len()
                && end - c < MAX_LIGATURE_RUN
                && candidate_key(&cells[end], palette) == Some(key)
            {
                end += 1;
            }
            let run = &cells[c..end];
            let mut buf = [0; MAX_LIGATURE_RUN];
            if let (Ok(first), Ok(len), Some(text)) = (
                u16::try_from(c),
                u8::try_from(run.len()),
                run_text(run, &mut buf),
            ) && len >= 2
            {
                let (bold, italic) = (key.1 & flags::BOLD != 0, key.1 & flags::ITALIC != 0);
                if self.joins(text, bold, italic, shaper) {
                    self.runs.push(JoinedRun { first, len });
                }
            }
            c = end;
        }
        &self.runs
    }

    /// The cached answer for `text`, asking `shaper` on a miss (the only allocation: the new
    /// key).
    fn joins(&mut self, text: &str, bold: bool, italic: bool, shaper: &mut dyn RunShaper) -> bool {
        let face = usize::from(bold) | (usize::from(italic) << 1);
        if let Some(Some(known)) = self.cache.get(text).map(|answers| answers[face]) {
            return known;
        }
        let joins = shaper.joins(text, bold, italic);
        if let Some(answers) = self.cache.get_mut(text) {
            answers[face] = Some(joins);
        } else {
            if self.cache.len() >= LIGATURE_CACHE_MAX {
                self.cache.clear();
            }
            let mut answers = [None; 4];
            answers[face] = Some(joins);
            self.cache.insert(text.to_owned(), answers);
        }
        joins
    }

    #[cfg(test)]
    fn cache_len(&self) -> usize {
        self.cache.len()
    }
}

/// Fg color and bold/italic bits of a cell that may be part of a run, or `None` for a cell that
/// may not: one ASCII punctuation char, not wide, not hidden, not box drawing.
fn candidate_key(cell: &DecodedCell, palette: &Palette) -> Option<(Rgb, u16)> {
    let &[b] = cell.text.as_bytes() else {
        return None;
    };
    let ch = char::from(b);
    if cell.wide_spacer
        || cell.style.flags & (flags::WIDE | flags::HIDDEN) != 0
        || !ch.is_ascii_punctuation()
        || box_segments(ch).is_some()
    {
        return None;
    }
    let (fg, _) = palette.resolve(&cell.style);
    Some((fg, cell.style.flags & (flags::BOLD | flags::ITALIC)))
}

/// The text of `run` (cells of one ASCII char each, at most [`MAX_LIGATURE_RUN`]) written into
/// `buf`; `None` if a cell is not one ASCII char or the run is too long. Never allocates.
pub(crate) fn run_text<'b>(
    run: &[DecodedCell],
    buf: &'b mut [u8; MAX_LIGATURE_RUN],
) -> Option<&'b str> {
    if run.len() > MAX_LIGATURE_RUN {
        return None;
    }
    for (slot, cell) in buf.iter_mut().zip(run) {
        match cell.text.as_bytes() {
            &[b] if b.is_ascii() => *slot = b,
            _ => return None,
        }
    }
    std::str::from_utf8(&buf[..run.len()]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{Color, Style};

    /// Joins `->`, `=>` and `!=` only (or everything with `all`), counting calls.
    #[derive(Default)]
    struct FakeShaper {
        calls: usize,
        all: bool,
        longest: usize,
    }

    impl RunShaper for FakeShaper {
        fn joins(&mut self, text: &str, _bold: bool, _italic: bool) -> bool {
            self.calls += 1;
            self.longest = self.longest.max(text.chars().count());
            self.all || matches!(text, "->" | "=>" | "!=")
        }
    }

    fn palette() -> Palette {
        Palette::new(&jetty_config::ColorScheme::default())
    }

    fn cell(text: &str, fg: Color, flags: u16) -> DecodedCell {
        let mut style = Style::default();
        style.fg = fg;
        style.flags = flags;
        DecodedCell {
            text: text.to_owned(),
            style,
            wide_spacer: false,
        }
    }

    fn row(text: &str) -> Vec<DecodedCell> {
        text.chars()
            .map(|c| cell(&c.to_string(), Color::Default, 0))
            .collect()
    }

    fn plan(cells: &[DecodedCell], shaper: &mut FakeShaper) -> Vec<JoinedRun> {
        LigaturePlanner::new()
            .plan(cells, &palette(), shaper)
            .to_vec()
    }

    #[test]
    fn runs_split_at_style_wide_and_non_punctuation() {
        let mut shaper = FakeShaper::default();
        assert_eq!(
            plan(&row("a->b"), &mut shaper),
            [JoinedRun { first: 1, len: 2 }]
        );
        assert_eq!(
            plan(&row("x => y != z"), &mut shaper),
            [
                JoinedRun { first: 2, len: 2 },
                JoinedRun { first: 7, len: 2 }
            ]
        );

        // A fg change between the two chars: no candidate.
        let mut cells = row("->");
        cells[1].style.fg = Color::Indexed(2);
        assert_eq!(plan(&cells, &mut shaper), []);
        // Bold or italic on one of them: no candidate.
        for f in [flags::BOLD, flags::ITALIC] {
            let mut cells = row("->");
            cells[0].style.flags = f;
            assert_eq!(plan(&cells, &mut shaper), [], "flag {f}");
        }
        // Both bold: still a candidate.
        let mut cells = row("->");
        for c in &mut cells {
            c.style.flags = flags::BOLD;
        }
        assert_eq!(plan(&cells, &mut shaper), [JoinedRun { first: 0, len: 2 }]);

        // `-` next to a wide char (and its spacer): no run.
        let mut wide = cell(">", Color::Default, flags::WIDE);
        let mut cells = row("-");
        cells.push(wide.clone());
        wide.text.clear();
        wide.wide_spacer = true;
        cells.push(wide);
        assert_eq!(plan(&cells, &mut shaper), []);
        // A hidden cell breaks the run.
        let mut cells = row("->");
        cells[1].style.flags = flags::HIDDEN;
        assert_eq!(plan(&cells, &mut shaper), []);
        // Letters and digits are never candidates, even when the font would join them.
        let mut all = FakeShaper {
            all: true,
            ..FakeShaper::default()
        };
        assert_eq!(plan(&row("fi www 0x"), &mut all), []);
        assert_eq!(all.calls, 0);
        // Box drawing and other non-ASCII symbols are not candidates.
        assert_eq!(plan(&row("\u{2500}\u{2500}\u{2192}\u{2192}"), &mut all), []);
        // A cell with combining marks is not one char.
        let mut cells = row("->");
        cells[0].text.push('\u{301}');
        assert_eq!(plan(&cells, &mut all), []);
    }

    #[test]
    fn unjoined_runs_draw_per_cell() {
        let mut shaper = FakeShaper::default();
        assert_eq!(plan(&row("+-"), &mut shaper), []);
        assert_eq!(shaper.calls, 1, "the candidate was asked about");
        // A lone punctuation char is never asked about.
        assert_eq!(plan(&row("a-b"), &mut shaper), []);
        assert_eq!(shaper.calls, 1);
    }

    #[test]
    fn long_runs_are_capped() {
        let mut shaper = FakeShaper {
            all: true,
            ..FakeShaper::default()
        };
        let runs = plan(&row(&"=".repeat(20)), &mut shaper);
        assert!(shaper.longest <= MAX_LIGATURE_RUN, "{}", shaper.longest);
        assert_eq!(
            runs,
            [
                JoinedRun {
                    first: 0,
                    len: MAX_LIGATURE_RUN as u8
                },
                JoinedRun { first: 16, len: 4 }
            ]
        );
        assert!(runs.iter().all(|r| usize::from(r.len) <= MAX_LIGATURE_RUN));
        // A capped remainder of one cell is not a run.
        let runs = plan(&row(&"=".repeat(17)), &mut shaper);
        assert_eq!(runs, [JoinedRun { first: 0, len: 16 }]);
    }

    #[test]
    fn cache_hits_do_not_call_the_shaper() {
        let mut shaper = FakeShaper::default();
        let mut planner = LigaturePlanner::new();
        let cells = row("a -> b -> c += d");
        let palette = palette();
        let first = planner.plan(&cells, &palette, &mut shaper).to_vec();
        assert_eq!(
            shaper.calls, 2,
            "one call per distinct candidate: `->` and `+=`"
        );
        let again = planner.plan(&cells, &palette, &mut shaper).to_vec();
        assert_eq!(again, first);
        assert_eq!(shaper.calls, 2, "the second plan hit the cache");
        assert_eq!(first.len(), 2);
        // The bold face is a separate answer.
        let mut bold = row("->");
        for c in &mut bold {
            c.style.flags = flags::BOLD;
        }
        planner.plan(&bold, &palette, &mut shaper);
        assert_eq!(shaper.calls, 3);
        assert_eq!(planner.cache_len(), 2, "same text, one entry");
        // A font change drops the answers.
        planner.clear();
        planner.plan(&cells, &palette, &mut shaper);
        assert_eq!(shaper.calls, 5);
    }

    #[test]
    fn cache_is_bounded() {
        let mut shaper = FakeShaper::default();
        let mut planner = LigaturePlanner::new();
        let palette = palette();
        let marks: Vec<char> = (0u8..128)
            .map(char::from)
            .filter(char::is_ascii_punctuation)
            .collect();
        let mut distinct = 0;
        'outer: for a in &marks {
            for b in &marks {
                for c in &marks {
                    let cells = row(&format!("{a}{b}{c}"));
                    planner.plan(&cells, &palette, &mut shaper);
                    assert!(planner.cache_len() <= LIGATURE_CACHE_MAX);
                    distinct += 1;
                    if distinct > LIGATURE_CACHE_MAX + 10 {
                        break 'outer;
                    }
                }
            }
        }
        assert_eq!(shaper.calls, distinct, "every text was new");
        assert!(
            planner.cache_len() < LIGATURE_CACHE_MAX,
            "the cache was cleared"
        );
    }
}
