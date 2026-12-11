//! The command palette: a filter-and-rank model over entries from
//! [`PaletteSource`]s, and the modal that shows it.

use egui::{Align2, FontId, Id, Key, Modal, Modifiers, Sense, TextEdit, Vec2};
use jetty_config::{Action, Chord, Settings};
use jetty_protocol::TerminalId;

use crate::menus::{Command, chord_label};
use crate::shortcuts::chord_matches;
use crate::workspaces::SwitcherEntry;

/// Rows shown at once.
pub const MAX_ROWS: usize = 12;

/// What choosing an entry does.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PaletteTarget {
    /// Run a shortcut action.
    Action(Action),
    /// Run a menu command.
    Command(Command),
}

/// One row of the palette.
#[derive(Clone, Debug)]
pub struct PaletteEntry {
    /// The text shown.
    pub label: String,
    /// Extra words the query can match.
    pub keywords: String,
    /// The shortcut shown on the right.
    pub shortcut: Option<String>,
    /// What choosing the row does.
    pub target: PaletteTarget,
}

/// What a source may consult.
pub struct PaletteContext<'a> {
    /// The settings.
    pub settings: &'a Settings,
    /// The shortcut bindings.
    pub bindings: &'a [(Chord, Action)],
    /// Every workspace, as the switcher lists them.
    pub workspaces: &'a [SwitcherEntry],
    /// The active tab's index, if any.
    pub active_tab: Option<usize>,
    /// The focused terminal, if any: what a split splits.
    pub focused: Option<TerminalId>,
    /// The focused pane, unless it is its workspace's only terminal (which
    /// cannot move): Move Pane to Workspace's subject.
    pub movable_pane: Option<TerminalId>,
}

/// Contributes palette entries.
pub trait PaletteSource {
    /// Appends this source's entries.
    fn entries(&self, cx: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>);
}

/// One entry per [`Action`], in declaration order, with its bound shortcut.
/// Single window mode leaves out New Window and Move Tab to New Window.
pub struct ActionSource;

impl PaletteSource for ActionSource {
    fn entries(&self, cx: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>) {
        let opens_windows = crate::workspaces::opens_windows(cx.settings.workspaces.window_mode);
        let offered = |a: &&Action| {
            opens_windows || !matches!(a, Action::NewWindow | Action::MoveTabToNewWindow)
        };
        out.extend(Action::ALL.iter().filter(offered).map(|&a| PaletteEntry {
            label: action_label(a).to_owned(),
            keywords: a.name().replace('_', " "),
            shortcut: chord_label(cx.bindings, a),
            target: PaletteTarget::Action(a),
        }));
    }
}

/// The words the palette shows for an action.
#[must_use]
pub fn action_label(a: Action) -> &'static str {
    match a {
        Action::NewTab => "New Tab",
        Action::NewWindow => "New Window",
        Action::ClosePane => "Close Pane",
        Action::SplitRight => "Split Right",
        Action::SplitDown => "Split Down",
        Action::FocusLeft => "Focus Left",
        Action::FocusRight => "Focus Right",
        Action::FocusUp => "Focus Up",
        Action::FocusDown => "Focus Down",
        Action::NextTab => "Next Tab",
        Action::PrevTab => "Previous Tab",
        Action::Copy => "Copy",
        Action::Paste => "Paste",
        Action::ScrollPageUp => "Scroll Page Up",
        Action::ScrollPageDown => "Scroll Page Down",
        Action::FontBigger => "Font Bigger",
        Action::FontSmaller => "Font Smaller",
        Action::FontReset => "Font Reset",
        Action::SelectAll => "Select All",
        Action::CommandPalette => "Command Palette",
        Action::OpenSettings => "Open Settings",
        Action::ToggleScratch => "Toggle Scratch Terminal",
        Action::PromoteScratch => "Promote Scratch to Tab",
        Action::PromotePane => "Promote Pane to Tab",
        Action::MoveTabToNewWindow => "Move Tab to New Window",
        Action::CloseWindow => "Close Window",
        Action::QuitAll => "Quit and End Everything",
        Action::ResizeMode => "Resize Panes",
        Action::ResizeLeft => "Resize Pane Left",
        Action::ResizeRight => "Resize Pane Right",
        Action::ResizeUp => "Resize Pane Up",
        Action::ResizeDown => "Resize Pane Down",
        Action::MenuMode => "Menu Mode",
        Action::CloseTab => "Close Tab",
        Action::RenameTab => "Rename Tab",
        Action::ReopenClosed => "Reopen Last Closed",
        Action::GoToTab1 => "Go to Tab 1",
        Action::GoToTab2 => "Go to Tab 2",
        Action::GoToTab3 => "Go to Tab 3",
        Action::GoToTab4 => "Go to Tab 4",
        Action::GoToTab5 => "Go to Tab 5",
        Action::GoToTab6 => "Go to Tab 6",
        Action::GoToTab7 => "Go to Tab 7",
        Action::GoToTab8 => "Go to Tab 8",
        Action::GoToLastTab => "Go to Last Tab",
        Action::MoveTabLeft => "Move Tab Left",
        Action::MoveTabRight => "Move Tab Right",
        Action::NewWorkspace => "New Workspace…",
        Action::RenameWorkspace => "Rename Workspace",
        Action::EndWorkspace => "End Workspace",
        Action::ToggleActivityPanel => "Toggle Activity Panel",
        Action::OpenOverview => "Open Overview",
        Action::Find => "Find",
        Action::SelectMode => "Select Mode",
        _ => a.name(),
    }
}

/// The query as matched: lowercase, `_` as a space, spaces removed.
fn normalize(q: &str) -> Vec<char> {
    q.chars()
        .map(|c| if c == '_' { ' ' } else { c })
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

const WORD_START: i32 = 16;
const FIRST_CHAR: i32 = 8;
const ADJACENT: i32 = 8;
const SCATTERED: i32 = 1;
/// "No alignment": far below any real score, far from overflow.
const NONE: i32 = i32::MIN / 2;

/// Best alignment of `q` (normalized) in `hay` (lowercased), or `None`.
fn score_chars(q: &[char], hay: &[char]) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    if q.len() > hay.len() {
        return None;
    }
    let gain = |j: usize, adjacent: bool| {
        if j == 0 {
            WORD_START + FIRST_CHAR
        } else if !hay[j - 1].is_alphanumeric() {
            WORD_START
        } else if adjacent {
            ADJACENT
        } else {
            SCATTERED
        }
    };
    // prev[j]: best score with the previous query char matched at hay[j].
    let mut prev = vec![NONE; hay.len()];
    let mut cur = vec![NONE; hay.len()];
    for (j, &h) in hay.iter().enumerate() {
        if h == q[0] {
            prev[j] = gain(j, false);
        }
    }
    for &qc in &q[1..] {
        // Best of prev[k] + k over k <= j - 2: the non-adjacent origins,
        // each costing one point per skipped char (j - k - 1).
        let mut far = NONE;
        for j in 0..hay.len() {
            cur[j] = NONE;
            if j >= 2 {
                far = far.max(prev[j - 2].saturating_add(i32::try_from(j - 2).unwrap_or(0)));
            }
            if hay[j] != qc {
                continue;
            }
            let mut best = NONE;
            if j >= 1 && prev[j - 1] > NONE {
                best = prev[j - 1] + gain(j, true);
            }
            if far > NONE {
                let skipped = i32::try_from(j).unwrap_or(0) - 1;
                best = best.max(far - skipped + gain(j, false));
            }
            cur[j] = best;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev.into_iter().filter(|&s| s > NONE / 2).max()
}

/// How well `query` matches `haystack` (higher is better), or `None` when
/// some query char does not appear in order.
#[must_use]
pub fn score(query: &str, haystack: &str) -> Option<i32> {
    let hay: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    score_chars(&normalize(query), &hay)
}

/// The palette's state: the entries, the query and the ranked matches.
pub struct Palette {
    query: String,
    entries: Vec<PaletteEntry>,
    /// Each entry's lowercased `label + " " + keywords`.
    haystacks: Vec<Vec<char>>,
    /// Indices into `entries`, best first.
    matches: Vec<usize>,
    selected: usize,
    /// Not yet shown: the frame that opened the palette may still hold the
    /// toggle chord's press, which must not close it again.
    fresh: bool,
}

impl Palette {
    /// A palette listing `entries`, every one matching the empty query.
    #[must_use]
    pub fn new(entries: Vec<PaletteEntry>) -> Self {
        let haystacks = entries
            .iter()
            .map(|e| {
                let mut h = String::with_capacity(e.label.len() + 1 + e.keywords.len());
                h.push_str(&e.label);
                h.push(' ');
                h.push_str(&e.keywords);
                h.chars().flat_map(char::to_lowercase).collect()
            })
            .collect();
        let matches = (0..entries.len()).collect();
        Self {
            query: String::new(),
            entries,
            haystacks,
            matches,
            selected: 0,
            fresh: true,
        }
    }

    /// Re-ranks for a new query and selects the first match.
    pub fn set_query(&mut self, q: &str) {
        self.query.clear();
        self.query.push_str(q);
        self.selected = 0;
        let nq = normalize(q);
        if nq.is_empty() {
            // Everything matches with score 0: registration order.
            self.matches.clear();
            self.matches.extend(0..self.entries.len());
            return;
        }
        let mut scored: Vec<(i32, usize)> = self
            .haystacks
            .iter()
            .enumerate()
            .filter_map(|(i, h)| score_chars(&nq, h).map(|s| (s, i)))
            .collect();
        // Best score first; equal scores keep declaration order.
        scored.sort_by(|(sa, ia), (sb, ib)| sb.cmp(sa).then_with(|| ia.cmp(ib)));
        self.matches.clear();
        self.matches.extend(scored.into_iter().map(|(_, i)| i));
    }

    /// Moves the selection, staying within the matches.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.matches.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    /// The selected entry, if anything matches.
    #[must_use]
    pub fn chosen(&self) -> Option<&PaletteEntry> {
        self.matches.get(self.selected).map(|&i| &self.entries[i])
    }

    /// The rows to draw: at most [`MAX_ROWS`], keeping the selection in
    /// view. Each item is `(position among the matches, entry)`.
    pub fn visible(&self) -> impl Iterator<Item = (usize, &PaletteEntry)> {
        let start = (self.selected + 1).saturating_sub(MAX_ROWS);
        self.matches
            .iter()
            .enumerate()
            .skip(start)
            .take(MAX_ROWS)
            .map(|(pos, &i)| (pos, &self.entries[i]))
    }
}

/// What the palette wants after a frame.
#[derive(Debug, PartialEq)]
pub enum PaletteOutcome {
    /// Keep it open.
    Open,
    /// Close it.
    Close,
    /// Close it, then do this.
    Run(PaletteTarget),
}

/// Rows one page key moves.
const PAGE: isize = 12;
const WIDTH: f32 = 560.0;
const ROW_HEIGHT: f32 = 24.0;

/// The shortcut text's colour: weak on a plain row, strong on the
/// highlighted row (weak text on the selection fill has too little
/// contrast).
fn shortcut_color(visuals: &egui::Visuals, highlighted: bool) -> egui::Color32 {
    if highlighted {
        visuals.strong_text_color()
    } else {
        visuals.weak_text_color()
    }
}

/// Draws the palette as a modal and handles its keys and mouse.
pub fn show(ctx: &egui::Context, p: &mut Palette, toggle_chord: Option<&Chord>) -> PaletteOutcome {
    // Keys are taken before the text field sees them.
    // The toggle chord counts only as a fresh press (not a key-repeat while
    // held) after the palette's first frame.
    let fresh = std::mem::replace(&mut p.fresh, false);
    let mut close = false;
    let mut enter = false;
    ctx.input_mut(|i| {
        if let Some(chord) = toggle_chord.filter(|_| !fresh) {
            close |= i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers }
                    if chord_matches(chord, *key, *physical_key, *modifiers))
            });
        }
        close |= i.consume_key(Modifiers::NONE, Key::Escape);
        enter = i.consume_key(Modifiers::NONE, Key::Enter);
        for (key, delta) in [
            (Key::ArrowUp, -1),
            (Key::ArrowDown, 1),
            (Key::PageUp, -PAGE),
            (Key::PageDown, PAGE),
        ] {
            while i.consume_key(Modifiers::NONE, key) {
                p.move_selection(delta);
            }
        }
    });
    if close {
        return PaletteOutcome::Close;
    }
    if enter {
        return p.chosen().map_or(PaletteOutcome::Open, |e| {
            PaletteOutcome::Run(e.target.clone())
        });
    }

    let width = WIDTH.min(ctx.content_rect().width() * 0.9);
    let mut query = std::mem::take(&mut p.query);
    let mut changed = false;
    let mut hover = None;
    let mut click = None;
    let res = Modal::new(Id::unique("jetty-palette")).show(ctx, |ui| {
        ui.set_width(width);
        let edit = ui.add(
            TextEdit::singleline(&mut query)
                .desired_width(f32::INFINITY)
                .hint_text("Type a command"),
        );
        if !edit.has_focus() {
            edit.request_focus();
        }
        changed = edit.changed();
        ui.add_space(4.0);
        let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
        for (pos, entry) in p.visible() {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_HEIGHT), Sense::click());
            if pos == p.selected {
                ui.painter()
                    .rect_filled(rect, 3.0, ui.visuals().selection.bg_fill);
            }
            let font = FontId::proportional(14.0);
            ui.painter().text(
                rect.left_center() + Vec2::new(6.0, 0.0),
                Align2::LEFT_CENTER,
                &entry.label,
                font.clone(),
                ui.visuals().strong_text_color(),
            );
            if let Some(shortcut) = &entry.shortcut {
                ui.painter().text(
                    rect.right_center() - Vec2::new(6.0, 0.0),
                    Align2::RIGHT_CENTER,
                    shortcut,
                    font,
                    shortcut_color(ui.visuals(), pos == p.selected),
                );
            }
            if resp.hovered() && moved {
                hover = Some(pos);
            }
            if resp.clicked() {
                click = Some(pos);
            }
        }
    });
    if changed {
        p.set_query(&query);
    } else {
        p.query = query;
    }
    if let Some(pos) = hover {
        p.selected = pos;
    }
    if let Some(&i) = click.and_then(|pos| p.matches.get(pos)) {
        return PaletteOutcome::Run(p.entries[i].target.clone());
    }
    if res.backdrop_response.clicked() {
        return PaletteOutcome::Close;
    }
    PaletteOutcome::Open
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::default_bindings;

    fn actions() -> Palette {
        actions_in(jetty_config::WindowMode::Window)
    }

    /// The action entries for a window in `mode`.
    fn actions_in(mode: jetty_config::WindowMode) -> Palette {
        let b = default_bindings();
        let mut s = Settings::default();
        s.workspaces.window_mode = mode;
        let mut out = Vec::new();
        ActionSource.entries(
            &PaletteContext {
                settings: &s,
                bindings: &b,
                workspaces: &[],
                active_tab: None,
                focused: None,
                movable_pane: None,
            },
            &mut out,
        );
        Palette::new(out)
    }

    fn first(p: &mut Palette, q: &str) -> PaletteTarget {
        p.set_query(q);
        p.chosen()
            .unwrap_or_else(|| panic!("{q:?} matched nothing"))
            .target
            .clone()
    }

    #[test]
    fn action_entries_list_every_action_with_its_shortcut() {
        let p = actions();
        assert_eq!(p.entries.len(), Action::ALL.len());
        let find = |a| {
            p.entries
                .iter()
                .find(|e| e.target == PaletteTarget::Action(a))
                .unwrap()
        };
        assert_eq!(
            find(Action::NewTab).shortcut.as_deref(),
            Some("Ctrl+Shift+T")
        );
        assert_eq!(find(Action::ToggleScratch).shortcut.as_deref(), Some("F12"));
        assert_eq!(
            find(Action::NewWindow).shortcut.as_deref(),
            Some("Ctrl+Shift+N")
        );
        assert_eq!(find(Action::MoveTabToNewWindow).shortcut, None);
    }

    #[test]
    fn single_mode_palette_hides_new_window_entries() {
        use jetty_config::WindowMode;
        let hidden = [Action::NewWindow, Action::MoveTabToNewWindow];
        let has = |p: &Palette, a: Action| {
            p.entries
                .iter()
                .any(|e| e.target == PaletteTarget::Action(a))
        };
        let single = actions_in(WindowMode::Single);
        for a in hidden {
            assert!(!has(&single, a), "{a:?} is listed");
        }
        assert_eq!(single.entries.len(), Action::ALL.len() - hidden.len());
        assert!(has(&single, Action::NewWorkspace));
        for mode in [WindowMode::Window, WindowMode::Switcher] {
            let p = actions_in(mode);
            for a in hidden {
                assert!(has(&p, a), "{a:?} is missing in {mode:?}");
            }
        }
    }

    #[test]
    fn palette_lists_toggle_activity_panel_with_its_chord() {
        let mut p = actions();
        let e = p
            .entries
            .iter()
            .find(|e| e.target == PaletteTarget::Action(Action::ToggleActivityPanel))
            .expect("listed");
        assert_eq!(e.label, "Toggle Activity Panel");
        assert_eq!(e.shortcut.as_deref(), Some("Ctrl+Shift+Y"));
        assert_eq!(
            first(&mut p, "activity"),
            PaletteTarget::Action(Action::ToggleActivityPanel)
        );
    }

    #[test]
    fn action_labels_cover_every_action() {
        for &a in Action::ALL {
            assert!(!action_label(a).is_empty(), "{a:?}");
            assert_ne!(action_label(a), a.name(), "{a:?} has no label");
        }
    }

    #[test]
    fn empty_query_lists_everything_in_order() {
        let mut p = actions();
        p.set_query("sr");
        p.set_query("");
        assert_eq!(p.matches, (0..Action::ALL.len()).collect::<Vec<_>>());
        assert_eq!(
            p.chosen().map(|e| e.target.clone()),
            Some(PaletteTarget::Action(Action::ALL[0]))
        );
    }

    #[test]
    fn word_starts_beat_scattered_letters() {
        let mut p = actions();
        p.set_query("sr");
        let order: Vec<_> = p.visible().map(|(_, e)| e.target.clone()).collect();
        let at = |a| order.iter().position(|t| *t == PaletteTarget::Action(a));
        assert!(at(Action::SplitRight).unwrap() < at(Action::ScrollPageUp).unwrap());
    }

    #[test]
    fn prefix_beats_inner_match() {
        let mut p = actions();
        p.set_query("pa");
        let order: Vec<_> = p
            .matches
            .iter()
            .map(|&i| p.entries[i].target.clone())
            .collect();
        let at = |a| order.iter().position(|t| *t == PaletteTarget::Action(a));
        assert!(at(Action::Paste).unwrap() < at(Action::CommandPalette).unwrap());
    }

    #[test]
    fn keywords_match_config_names() {
        let mut p = actions();
        assert_eq!(
            first(&mut p, "split_right"),
            PaletteTarget::Action(Action::SplitRight)
        );
        assert_eq!(
            first(&mut p, "toggle_scratch"),
            PaletteTarget::Action(Action::ToggleScratch)
        );
    }

    #[test]
    fn palette_ties_keep_declaration_order() {
        let mut p = actions();
        let toggle = "Toggle Scratch Terminal scratch";
        let promote = "Promote Scratch to Tab scratch";
        // Both say "scratch" at a word start: the same score.
        assert_eq!(score("scratch", toggle), score("scratch", promote));
        p.set_query("scratch");
        let order: Vec<_> = p
            .matches
            .iter()
            .map(|&i| p.entries[i].target.clone())
            .collect();
        let at = |a| order.iter().position(|t| *t == PaletteTarget::Action(a));
        assert!(
            at(Action::ToggleScratch).unwrap() < at(Action::PromoteScratch).unwrap(),
            "declaration order, not the shorter label: {order:?}"
        );
        assert_eq!(
            first(&mut p, "scratch"),
            PaletteTarget::Action(Action::ToggleScratch)
        );
    }

    #[test]
    fn exact_scores_follow_the_rules() {
        // "s" at index 0: a word start and the first char, 16 + 8 = 24.
        // "r" at index 6, after a space: a word start, 16. Skipped between
        // them: "plit " (indices 1 to 5), 5 chars at 1 point each, -5.
        // 24 - 5 + 16 = 35.
        assert_eq!(score("sr", "split right"), Some(35));
        assert_eq!(
            WORD_START + FIRST_CHAR - 5 * SCATTERED + WORD_START,
            35,
            "the arithmetic above, from the constants"
        );
    }

    #[test]
    fn highlighted_row_shortcut_uses_strong_text() {
        let v = egui::Visuals::dark();
        assert_eq!(shortcut_color(&v, true), v.strong_text_color());
        assert_eq!(shortcut_color(&v, false), v.weak_text_color());
        assert_ne!(v.strong_text_color(), v.weak_text_color());
    }

    #[test]
    fn query_is_case_insensitive() {
        let mut p = actions();
        assert_eq!(
            first(&mut p, "NEW TAB"),
            PaletteTarget::Action(Action::NewTab)
        );
        assert_eq!(
            first(&mut p, "new tab"),
            PaletteTarget::Action(Action::NewTab)
        );
        assert_eq!(score("SR", "Split Right"), score("sr", "split right"));
    }

    #[test]
    fn no_match_chooses_nothing() {
        let mut p = actions();
        p.set_query("xyzzy");
        assert_eq!(p.matches.len(), 0);
        assert!(p.chosen().is_none());
        assert_eq!(p.visible().count(), 0);
    }

    #[test]
    fn selection_moves_clamps_and_resets_on_new_query() {
        let mut p = actions();
        p.move_selection(-1);
        assert_eq!(p.selected, 0);
        p.move_selection(2);
        assert_eq!(p.selected, 2);
        p.move_selection(1000);
        assert_eq!(p.selected, Action::ALL.len() - 1);
        p.set_query("tab");
        assert_eq!(p.selected, 0);
        p.move_selection(-1000);
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn visible_shows_at_most_twelve_rows_around_the_selection() {
        let mut p = actions();
        assert_eq!(p.visible().count(), MAX_ROWS);
        p.move_selection(20);
        let rows: Vec<_> = p.visible().map(|(i, _)| i).collect();
        assert_eq!(rows.len(), MAX_ROWS);
        assert!(rows.contains(&20));
    }

    #[test]
    fn odd_queries_do_not_panic() {
        let mut p = actions();
        for q in ["é", "日本", "   ", &"a".repeat(10_000), "\u{0}"] {
            p.set_query(q);
            let _ = p.chosen();
            let _ = p.visible().count();
        }
        p.set_query("   ");
        assert_eq!(p.matches.len(), Action::ALL.len());
        assert_eq!(score(&"a".repeat(10_000), "new tab"), None);
    }

    struct Profiles;
    impl PaletteSource for Profiles {
        fn entries(&self, _: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>) {
            out.push(PaletteEntry {
                label: "Profile: fish".to_owned(),
                keywords: "shell".to_owned(),
                shortcut: None,
                target: PaletteTarget::Command(Command::NewTab),
            });
        }
    }

    /// The default Command Palette chord, Ctrl+Shift+P.
    fn palette_chord() -> Chord {
        default_bindings()
            .into_iter()
            .find(|(_, a)| *a == Action::CommandPalette)
            .map(|(c, _)| c)
            .unwrap()
    }

    fn key_p(pressed: bool) -> egui::Event {
        egui::Event::Key {
            key: Key::P,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        }
    }

    /// Runs one egui frame with `events`, showing the palette in it.
    fn frame(ctx: &egui::Context, p: &mut Palette, events: Vec<egui::Event>) -> PaletteOutcome {
        let chord = palette_chord();
        let mut outcomes = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| outcomes.push(show(ui.ctx(), p, Some(&chord))),
        );
        out.textures_delta.clear();
        outcomes.remove(0)
    }

    #[test]
    fn the_chord_that_opened_the_palette_does_not_close_it() {
        // The app opens the palette from this frame's key events, then shows
        // it in the same frame: that press must not toggle it shut again.
        let ctx = egui::Context::default();
        let mut p = actions();
        assert_eq!(frame(&ctx, &mut p, vec![key_p(true)]), PaletteOutcome::Open);
    }

    #[test]
    fn holding_the_chord_keeps_the_palette_open_and_a_new_press_closes_it() {
        let ctx = egui::Context::default();
        let mut p = actions();
        assert_eq!(frame(&ctx, &mut p, vec![key_p(true)]), PaletteOutcome::Open);
        // Still held: egui marks the next press a key-repeat.
        assert_eq!(frame(&ctx, &mut p, vec![key_p(true)]), PaletteOutcome::Open);
        assert_eq!(
            frame(&ctx, &mut p, vec![key_p(false)]),
            PaletteOutcome::Open
        );
        assert_eq!(
            frame(&ctx, &mut p, vec![key_p(true)]),
            PaletteOutcome::Close
        );
    }

    #[test]
    fn registered_sources_follow_the_actions() {
        let b = default_bindings();
        let s = Settings::default();
        let cx = PaletteContext {
            settings: &s,
            bindings: &b,
            workspaces: &[],
            active_tab: None,
            focused: None,
            movable_pane: None,
        };
        let sources: Vec<Box<dyn PaletteSource>> = vec![Box::new(ActionSource), Box::new(Profiles)];
        let mut out = Vec::new();
        for src in &sources {
            src.entries(&cx, &mut out);
        }
        let mut p = Palette::new(out);
        assert_eq!(p.entries.len(), Action::ALL.len() + 1);
        assert_eq!(
            p.entries.last().map(|e| e.label.as_str()),
            Some("Profile: fish")
        );
        assert_eq!(
            first(&mut p, "fish"),
            PaletteTarget::Command(Command::NewTab)
        );
    }
}
