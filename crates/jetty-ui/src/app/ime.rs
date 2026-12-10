//! Input-method composition in the window (D11, D12). `Event::Ime` goes to the keyboard's
//! terminal (`key_target`, the scratch terminal when it has the keyboard): the preedit is drawn
//! into its grid (the overlay of [`TermView::set_preedit`]), a commit goes there as
//! `ClientMsg::Text` (typed input; the server encodes it, jetty-vt 09 D4), and while a preedit
//! shows no key press, repeat or text reaches the terminal. Once a frame the window tells egui
//! where the cursor cell is ([`IMEOutput`], purpose `Terminal`) while IME is allowed, and nothing
//! otherwise, which turns the platform's IME off. The decisions are pure ([`ImeUi`], [`allowed`],
//! [`cursor_rect`]); the `ClientApp` methods apply them.

use egui::Event;
use egui::output::IMEOutput;
use jetty_protocol::TerminalId;

use super::ClientApp;
use crate::ime::{ImeOut, ImeState, PreeditCell, layout};
use crate::term_view::TermView;

/// The window's composition: the IME's state, the terminal it belongs to, and whether egui must
/// interrupt the composition in this frame's output.
#[derive(Debug, Default)]
pub(super) struct ImeUi {
    state: ImeState,
    /// The terminal the composition belongs to: the keyboard's when its preedit last changed.
    term: Option<TerminalId>,
    /// Ask egui to interrupt the composition (D12), once.
    interrupt: bool,
    /// The preedit laid out, reused from one layout to the next.
    cells: Vec<PreeditCell>,
}

/// What [`ImeUi::route`] makes of one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ImeStep {
    /// Not the input method's: the event goes on to resize mode and the key router.
    Pass,
    /// Taken, with nothing to do.
    Consumed,
    /// Taken; the first preedit of a composition: it is drawn, and the keyboard's terminal
    /// returns to the live screen so the preedit shows at the cursor.
    Start,
    /// Taken; the preedit changed (or ended), so it is drawn again (or removed).
    Redraw,
    /// Taken; the composition ended with this text to type.
    Commit(String),
}

impl ImeUi {
    /// Routes one event (D11): an `Ime` event is always taken; while a preedit shows, so are key
    /// presses, repeats and `Text`, so no key leaks into the terminal under the preedit. Key
    /// releases go on to the key router, which sends only the releases of presses it sent.
    pub(super) fn route(&mut self, ev: &Event) -> ImeStep {
        match ev {
            Event::Ime(ime) => {
                let was_showing = self.showing();
                match self.state.on_event(ime) {
                    ImeOut::None => ImeStep::Consumed,
                    ImeOut::Preedit if was_showing => ImeStep::Redraw,
                    ImeOut::Preedit => ImeStep::Start,
                    ImeOut::Commit(text) => ImeStep::Commit(text),
                }
            }
            Event::Key { pressed: true, .. } | Event::Text(_) if self.showing() => {
                ImeStep::Consumed
            }
            _ => ImeStep::Pass,
        }
    }

    /// Whether a preedit shows.
    pub(super) fn showing(&self) -> bool {
        self.state.preedit().is_some()
    }

    /// Whether a preedit shows that belongs to another terminal than the keyboard's (`target`).
    pub(super) fn moved(&self, target: Option<TerminalId>) -> bool {
        self.showing() && self.term != target
    }

    /// At a frame boundary: ends a showing preedit when the keyboard's terminal (`target`) is not
    /// the one it belongs to (D12), or IME is no longer allowed (focus lost, a dialog, a keyboard
    /// mode or the Overview, the setting off; D11). See [`end`](Self::end).
    pub(super) fn boundary(
        &mut self,
        target: Option<TerminalId>,
        allowed: bool,
    ) -> Option<TerminalId> {
        if self.moved(target) || (self.showing() && !allowed) {
            self.end()
        } else {
            None
        }
    }

    /// Ends a showing preedit without typing it: the composition is interrupted once, and the
    /// terminal the overlay must leave is returned. Nothing happens when none shows.
    pub(super) fn end(&mut self) -> Option<TerminalId> {
        if !self.state.clear() {
            return None;
        }
        self.interrupt = true;
        self.term.take()
    }

    /// Whether the composition must be interrupted in this frame's output; asked once a frame.
    pub(super) fn take_interrupt(&mut self) -> bool {
        std::mem::take(&mut self.interrupt)
    }

    /// Whether an ended composition's interrupt has not gone out yet: until it has, what the
    /// IME sends still belongs to the composition that ended.
    pub(super) fn interrupting(&self) -> bool {
        self.interrupt
    }

    /// Draws the preedit into `v`, laid out at its real cursor
    /// ([`TermView::program_cursor`]; `grid.cursor` is the caret while a preedit is drawn), or
    /// removes the overlay when none shows.
    fn draw(&mut self, v: &mut TermView) {
        if let Some(p) = self.state.preedit() {
            let caret = layout(p, v.program_cursor.col, v.grid.cols(), &mut self.cells);
            v.set_preedit(Some((&self.cells, caret)));
        } else {
            v.set_preedit(None);
        }
    }
}

/// What IME availability depends on (D11), one flag per condition.
// One flag per condition D11 names; the table test flips each in turn.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug)]
pub(super) struct ImeGate {
    /// `[keyboard] ime`.
    pub(super) setting: bool,
    /// The window is focused and the terminal area's focus widget has egui's focus.
    pub(super) focused: bool,
    /// A dialog (the palette included) is open.
    pub(super) dialog: bool,
    /// Menu mode is on.
    pub(super) menu: bool,
    /// Resize mode is on.
    pub(super) resize: bool,
    /// Select mode is on.
    pub(super) select: bool,
    /// The search bar is open. It is drawn with labels, not a `TextEdit`, so the terminal area
    /// keeps egui's focus while it takes the keys: `focused` does not cover it.
    pub(super) search: bool,
    /// The Overview is open.
    pub(super) overview: bool,
}

/// Whether IME may run (D11): the setting on, the terminal area focused, and no dialog, keyboard
/// mode (menu, resize, select, the search bar) or Overview. A plan that adds a key-taking mode
/// adds it here.
#[must_use]
pub(super) fn allowed(g: ImeGate) -> bool {
    g.setting
        && g.focused
        && !(g.dialog || g.menu || g.resize || g.select || g.search || g.overview)
}

/// The cursor cell's rect in points, from the grid rect (points), the cell size in pixels and
/// pixels per point.
#[must_use]
pub(super) fn cursor_rect(
    grid: egui::Rect,
    cell_px: (f32, f32),
    ppp: f32,
    col: u16,
    row: u16,
) -> egui::Rect {
    let size = egui::vec2(cell_px.0 / ppp, cell_px.1 / ppp);
    let at = egui::vec2(f32::from(col) * size.x, f32::from(row) * size.y);
    egui::Rect::from_min_size(grid.min + at, size)
}

impl ClientApp {
    /// Handles `Event::Ime` (always consumed), and while a preedit shows, consumes key presses,
    /// repeats and `Text` (D11; releases pass). The preedit is drawn into the keyboard's
    /// terminal; a commit goes there as `ClientMsg::Text` through `send_text` (typed input: it
    /// returns the terminal to the live screen and clears the selection). While IME is not
    /// allowed, what the platform still sends is neither shown nor typed. Nor is what it sends
    /// for a preedit shown in a terminal that has since lost the keyboard (D12: the composition
    /// ends there), up to the frame's output, which carries the interrupt: winit delivers the
    /// end of a composition as a batch (an empty preedit, then the commit).
    pub(super) fn ime_event(&mut self, ev: &Event) -> bool {
        if matches!(ev, Event::Ime(_)) {
            if !self.ime_allowed() {
                return true;
            }
            if self.ime.moved(self.key_target())
                && let Some(t) = self.ime.end()
            {
                self.ime_remove(t);
            }
            if self.ime.interrupting() {
                return true;
            }
        }
        match self.ime.route(ev) {
            ImeStep::Pass => false,
            ImeStep::Consumed => true,
            ImeStep::Start => {
                if let Some(t) = self.key_target() {
                    self.scroll_to_live(t);
                }
                self.ime_redraw();
                true
            }
            ImeStep::Redraw => {
                self.ime_redraw();
                true
            }
            ImeStep::Commit(text) => {
                self.ime_redraw();
                self.send_text(text);
                true
            }
        }
    }

    /// Whether IME may run now ([`allowed`]). The inputs are read as the keyboard modes'
    /// `mode_ends` reads them.
    pub(super) fn ime_allowed(&self) -> bool {
        let focus = super::view::terminal_focus_id();
        let focused = self.ctx.input(|i| i.focused) && self.ctx.memory(|m| m.has_focus(focus));
        allowed(ImeGate {
            setting: self.settings.keyboard.ime,
            focused,
            dialog: self.dialog.is_some(),
            menu: self.menu.is_on(),
            resize: self.resize_mode.is_some(),
            select: self.select.is_some(),
            search: self.search.bar().is_some(),
            overview: self.overview.is_some(),
        })
    }

    /// Once a frame, after the pointer (the keyboard's terminal and the cursor are this
    /// frame's): ends a preedit IME may no longer show (D11) or whose terminal lost the keyboard
    /// (D12), draws the preedit again into a view that dropped it (a new size) or had none, and
    /// sets `PlatformOutput::ime` while IME is allowed. Otherwise `ime` stays as it is (`None`,
    /// or a dialog's text field's), and egui-winit turns the platform's IME off. `area` (the
    /// panes area) stands in for the keyboard terminal's grid until that has a rect and a
    /// screen. Allocates nothing.
    pub(super) fn ime_output(&mut self, ui: &egui::Ui, area: egui::Rect) {
        let allowed = self.ime_allowed();
        let target = self.key_target();
        if let Some(t) = self.ime.boundary(target, allowed) {
            self.ime_remove(t);
        }
        // Taken every frame, so an interrupt asked for while IME was off is not sent later.
        let interrupt = self.ime.take_interrupt();
        if !allowed {
            return;
        }
        if self.ime.showing()
            && target
                .and_then(|t| self.terms.get(&t))
                .is_some_and(|v| !v.has_preedit())
        {
            self.ime_redraw();
        }
        let grid = target.and_then(|t| self.inner_of(t));
        let view = target.and_then(|t| self.terms.get(&t));
        let (rect, cursor) = match (grid, view) {
            (Some(grid), Some(v)) => {
                // The drawn cursor: the caret while composing. Kept on the grid.
                let c = v.grid.cursor;
                let col = c.col.min(v.grid.cols().saturating_sub(1));
                let row = c.row.min(v.grid.rows().saturating_sub(1));
                (grid, cursor_rect(grid, self.cell_px, self.ppp, col, row))
            }
            _ => (area, egui::Rect::from_min_size(area.min, egui::Vec2::ZERO)),
        };
        ui.output_mut(|o| {
            o.ime = Some(IMEOutput {
                purpose: egui::IMEPurpose::Terminal,
                rect,
                cursor_rect: cursor,
                should_interrupt_composition: interrupt,
            });
        });
    }

    /// A pointer press landed on a pane: a showing preedit ends (the click moves the keyboard,
    /// reports to the program or starts a selection).
    pub(super) fn ime_pointer_press(&mut self) {
        if let Some(t) = self.ime.end() {
            self.ime_remove(t);
        }
    }

    /// Draws the preedit into the keyboard's terminal, or removes it when none shows. An overlay
    /// still in another terminal leaves it first.
    fn ime_redraw(&mut self) {
        let target = self.key_target();
        if let Some(old) = self.ime.term.filter(|t| Some(*t) != target) {
            self.ime_remove(old);
        }
        self.ime.term = if self.ime.showing() { target } else { None };
        if let Some(t) = target
            && let Some(v) = self.terms.get_mut(&t)
        {
            self.ime.draw(v);
        }
    }

    /// Removes the preedit overlay from `term`'s view.
    fn ime_remove(&mut self, term: TerminalId) {
        if let Some(v) = self.terms.get_mut(&term) {
            v.set_preedit(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ImeEvent, Key, Modifiers, pos2, vec2};
    use jetty_protocol::TermUpdate;

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn text(t: &str) -> Event {
        Event::Text(t.to_owned())
    }

    fn preedit(t: &str) -> Event {
        Event::Ime(ImeEvent::Preedit {
            text: t.to_owned(),
            active_range_chars: None,
        })
    }

    fn commit(t: &str) -> Event {
        Event::Ime(ImeEvent::Commit(t.to_owned()))
    }

    /// A blank view of `cols` × `rows` with the cursor at (`col`, `row`).
    fn view(cols: u16, rows: u16, col: u16, row: u16) -> TermView {
        let mut u = TermUpdate::default();
        u.cols = cols;
        u.rows = rows;
        u.full = true;
        u.cursor.col = col;
        u.cursor.row = row;
        let mut v = TermView::default();
        v.apply(&u);
        v
    }

    fn row_text(v: &TermView, r: u16) -> String {
        let s: String = v
            .grid
            .row(r)
            .iter()
            .map(|c| {
                if c.text.is_empty() {
                    " "
                } else {
                    c.text.as_str()
                }
            })
            .collect();
        s.trim_end().to_owned()
    }

    /// An `ImeUi` with `t` shown as a preedit, belonging to terminal `term` and drawn into `v`.
    fn composing(t: &str, term: TerminalId, v: &mut TermView) -> ImeUi {
        let mut ime = ImeUi::default();
        assert_eq!(ime.route(&preedit(t)), ImeStep::Start);
        ime.term = Some(term);
        ime.draw(v);
        ime
    }

    /// Every condition met: IME is allowed.
    const OPEN: ImeGate = ImeGate {
        setting: true,
        focused: true,
        dialog: false,
        menu: false,
        resize: false,
        select: false,
        search: false,
        overview: false,
    };

    #[test]
    fn only_the_first_preedit_of_a_composition_starts_it() {
        let mut ime = ImeUi::default();
        assert_eq!(ime.route(&preedit("n")), ImeStep::Start);
        assert_eq!(ime.route(&preedit("ni")), ImeStep::Redraw);
        assert_eq!(ime.route(&commit("你")), ImeStep::Commit("你".to_owned()));
        // A new composition starts again.
        assert_eq!(ime.route(&preedit("h")), ImeStep::Start);
        // An empty preedit ends it: drawn again, which removes it.
        assert_eq!(ime.route(&preedit("")), ImeStep::Redraw);
        assert!(!ime.showing());
    }

    #[test]
    fn ime_rect_is_the_cursor_cell_in_points() {
        let grid = egui::Rect::from_min_size(pos2(10.0, 40.0), vec2(300.0, 200.0));
        let r = cursor_rect(grid, (9.0, 18.0), 1.5, 4, 2);
        assert_eq!(r.min, pos2(34.0, 64.0));
        assert_eq!(r.size(), vec2(6.0, 12.0));
        // The first cell is the grid's corner.
        assert_eq!(cursor_rect(grid, (9.0, 18.0), 1.5, 0, 0).min, grid.min);
    }

    #[test]
    fn ime_allowed_only_with_the_keyboard() {
        assert!(allowed(OPEN));
        let off: [(&str, ImeGate); 8] = [
            (
                "setting off",
                ImeGate {
                    setting: false,
                    ..OPEN
                },
            ),
            (
                "not focused",
                ImeGate {
                    focused: false,
                    ..OPEN
                },
            ),
            (
                "dialog",
                ImeGate {
                    dialog: true,
                    ..OPEN
                },
            ),
            ("menu mode", ImeGate { menu: true, ..OPEN }),
            (
                "resize mode",
                ImeGate {
                    resize: true,
                    ..OPEN
                },
            ),
            (
                "select mode",
                ImeGate {
                    select: true,
                    ..OPEN
                },
            ),
            (
                "search bar",
                ImeGate {
                    search: true,
                    ..OPEN
                },
            ),
            (
                "Overview",
                ImeGate {
                    overview: true,
                    ..OPEN
                },
            ),
        ];
        for (why, gate) in off {
            assert!(!allowed(gate), "{why}");
        }
    }

    #[test]
    fn menu_mode_disallows_ime() {
        assert!(!allowed(ImeGate { menu: true, ..OPEN }));
        // Menu mode starting while composing ends the preedit and asks for an interrupt.
        let term = TerminalId::from(1);
        let mut v = view(20, 4, 3, 1);
        let mut ime = composing("ni", term, &mut v);
        let allowed_now = allowed(ImeGate { menu: true, ..OPEN });
        assert_eq!(ime.boundary(Some(term), allowed_now), Some(term));
        assert!(!ime.showing());
        assert!(ime.take_interrupt());
    }

    #[test]
    fn keys_do_not_leak_during_preedit() {
        let mut ime = ImeUi::default();
        // No composition: keys and text pass.
        assert_eq!(ime.route(&key(Key::A, true)), ImeStep::Pass);
        assert_eq!(ime.route(&text("a")), ImeStep::Pass);
        // An Ime event is always taken.
        assert_eq!(ime.route(&preedit("")), ImeStep::Consumed);
        assert_eq!(ime.route(&preedit("ni")), ImeStep::Start);
        let repeat = Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let routed: Vec<ImeStep> = [
            key(Key::A, true),
            repeat,
            text("a"),
            key(Key::A, false),
            commit("你"),
            key(Key::B, true),
            text("b"),
        ]
        .iter()
        .map(|ev| ime.route(ev))
        .collect();
        assert_eq!(
            routed,
            [
                ImeStep::Consumed,
                ImeStep::Consumed,
                ImeStep::Consumed,
                // A release goes on to the key router (R5).
                ImeStep::Pass,
                ImeStep::Commit("你".to_owned()),
                ImeStep::Pass,
                ImeStep::Pass,
            ]
        );
        // Other events never belong to the input method.
        assert_eq!(ime.route(&preedit("ni")), ImeStep::Start);
        assert_eq!(ime.route(&Event::WindowFocused(false)), ImeStep::Pass);
        assert_eq!(ime.route(&Event::Paste("x".into())), ImeStep::Pass);
    }

    #[test]
    fn key_target_change_interrupts_and_clears() {
        let (t1, t2) = (TerminalId::from(1), TerminalId::from(2));
        let mut v = view(20, 4, 3, 1);
        // (old target, new target, preedit showing) → overlay to remove
        for (old, new, showing, ends) in [
            (t1, Some(t2), true, Some(t1)),
            (t1, None, true, Some(t1)),
            (t1, Some(t1), true, None),
            (t1, Some(t2), false, None),
        ] {
            let mut ime = if showing {
                composing("ni", old, &mut v)
            } else {
                ImeUi::default()
            };
            assert_eq!(ime.boundary(new, true), ends, "{old:?} {new:?}");
            assert_eq!(ime.showing(), showing && ends.is_none());
            // The interrupt is asked for once, and only when a preedit ended.
            assert_eq!(ime.take_interrupt(), ends.is_some());
            assert!(!ime.take_interrupt());
            v.set_preedit(None);
        }
        // After the change, keys reach the new terminal again.
        let mut ime = composing("ni", t1, &mut v);
        assert_eq!(ime.route(&key(Key::A, true)), ImeStep::Consumed);
        ime.boundary(Some(t2), true);
        assert_eq!(ime.route(&key(Key::A, true)), ImeStep::Pass);
        // Ending twice removes nothing more and asks for no second interrupt.
        assert_eq!(ime.boundary(Some(t2), true), None);
        assert!(ime.take_interrupt());
        assert!(!ime.take_interrupt());
    }

    #[test]
    fn focus_loss_clears_preedit() {
        let term = TerminalId::from(1);
        let mut v = view(20, 4, 3, 1);
        let mut ime = composing("ni", term, &mut v);
        assert_eq!(row_text(&v, 1), "   ni");
        // Still allowed: the preedit stays.
        assert_eq!(ime.boundary(Some(term), true), None);
        assert!(ime.showing());
        // Focus lost: IME is not allowed, the preedit ends and its overlay leaves `term`.
        let gone = ime.boundary(
            Some(term),
            allowed(ImeGate {
                focused: false,
                ..OPEN
            }),
        );
        assert_eq!(gone, Some(term));
        assert!(!ime.showing());
        ime.draw(&mut v);
        assert_eq!(row_text(&v, 1), "");
        assert_eq!(
            v.grid.cursor.col, 3,
            "the cursor is back where the program put it"
        );
    }

    #[test]
    fn end_clears_the_preedit_and_interrupts() {
        let term = TerminalId::from(1);
        let mut v = view(20, 4, 3, 1);
        let mut ime = composing("ni", term, &mut v);
        assert_eq!(ime.end(), Some(term));
        ime.draw(&mut v);
        assert_eq!(row_text(&v, 1), "");
        assert!(ime.take_interrupt());
        // No composition: a click changes nothing.
        assert_eq!(ime.end(), None);
        assert!(!ime.take_interrupt());
    }
}
