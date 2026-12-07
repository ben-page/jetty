//! Deciding where keyboard and mouse input goes (pure, tested): shortcuts
//! versus terminal bytes, the wheel routing rule, click counting and pointer
//! to cell mapping.

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord};
use jetty_core::FocusDir;
use jetty_protocol::{Modes, MouseMode};

/// What one input event turned into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    /// A shortcut fired.
    Action(Action),
    /// A profile's shortcut fired: open a tab with the profile at this index.
    Profile(usize),
    /// Bytes for the focused terminal.
    Bytes(Vec<u8>),
    /// Clipboard text arrived (only ever requested by the paste action).
    Paste(String),
}

/// Turns egui input events into shortcuts and terminal bytes.
///
/// egui reports a key press both as a `Key` event and, for keys that type
/// something, as a following `Text` event. When the key press was used (a
/// shortcut fired, or the key was encoded, such as Alt+letter as ESC+letter),
/// the `Text` that follows it is dropped so nothing is sent twice.
///
/// Alt plus a key that encodes to nothing (punctuation, layout characters)
/// follows xterm's `metaSendsEscape`: the `Text` that follows goes out as ESC
/// plus its UTF-8 bytes, so the layout's character is sent (`>` for
/// Alt+Shift+.). `AltGr` is not Alt in egui-winit, so `AltGr` text stays bare.
#[derive(Debug, Default)]
pub struct KeyRouter {
    suppress_text: bool,
    alt_text: bool,
}

impl KeyRouter {
    /// Routes one event. `bindings` are the configured shortcuts;
    /// `profile_bindings` are the profiles' shortcuts (chord, profile index),
    /// checked after `bindings`; `modes` are the focused terminal's modes.
    pub fn route(
        &mut self,
        ev: &Event,
        bindings: &[(Chord, Action)],
        profile_bindings: &[(Chord, usize)],
        modes: &Modes,
    ) -> Option<Routed> {
        match ev {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !is_modifier_key(*key) => {
                let routed = route_key(*key, *modifiers, bindings, profile_bindings, *modes);
                self.suppress_text = routed.is_some();
                self.alt_text = routed.is_none() && modifiers.alt && !modifiers.ctrl;
                routed
            }
            Event::Text(t) => {
                let suppressed = std::mem::take(&mut self.suppress_text);
                let alt = std::mem::take(&mut self.alt_text);
                if suppressed || t.is_empty() {
                    None
                } else if alt {
                    let mut bytes = Vec::with_capacity(t.len() + 1);
                    bytes.push(0x1b);
                    bytes.extend_from_slice(t.as_bytes());
                    Some(Routed::Bytes(bytes))
                } else {
                    Some(Routed::Bytes(t.as_bytes().to_vec()))
                }
            }
            Event::Paste(t) => Some(Routed::Paste(t.clone())),
            // Copy/Cut only arrive when egui's clipboard shortcuts are on; the
            // app turns them off so Ctrl+C and Ctrl+X reach the shell as keys.
            _ => None,
        }
    }
}

/// A lone modifier press (egui emits these as keys): it encodes to nothing
/// and must not arm or clear the Alt flag, or a compose `Text` after it would
/// be ESC-prefixed.
fn is_modifier_key(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

fn route_key(
    key: Key,
    keymods: Modifiers,
    bindings: &[(Chord, Action)],
    profile_bindings: &[(Chord, usize)],
    term: Modes,
) -> Option<Routed> {
    if let Some(action) = crate::shortcuts::match_action(bindings, key, keymods) {
        return Some(Routed::Action(action));
    }
    if let Some((_, i)) = profile_bindings
        .iter()
        .find(|(chord, _)| crate::shortcuts::chord_matches(chord, key, keymods))
    {
        return Some(Routed::Profile(*i));
    }
    if key == Key::Insert && keymods.shift && !keymods.ctrl && !keymods.alt {
        return Some(Routed::Action(Action::Paste));
    }
    crate::input::key_to_bytes(key, keymods, &term).map(Routed::Bytes)
}

/// What a key press means in resize mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeKey {
    /// Move the focused pane's edge this way by this many cells.
    Nudge(FocusDir, u16),
    /// Leave resize mode.
    Finish,
    /// Anything else: leave resize mode and handle the key normally.
    Other,
}

/// Cells an arrow moves an edge; with Shift, [`BIG_STEP`].
const STEP: u16 = 1;
const BIG_STEP: u16 = 5;

/// Classifies a key press in resize mode: an arrow nudges (Shift: 5 cells),
/// Enter or Escape finishes.
#[must_use]
pub fn resize_key(key: Key, mods: Modifiers) -> ResizeKey {
    let dir = match key {
        Key::ArrowLeft => FocusDir::Left,
        Key::ArrowRight => FocusDir::Right,
        Key::ArrowUp => FocusDir::Up,
        Key::ArrowDown => FocusDir::Down,
        Key::Enter | Key::Escape => return ResizeKey::Finish,
        _ => return ResizeKey::Other,
    };
    if mods.ctrl || mods.alt || mods.command {
        return ResizeKey::Other;
    }
    ResizeKey::Nudge(dir, if mods.shift { BIG_STEP } else { STEP })
}

/// Lines scrolled (or arrow keys sent) per wheel notch.
pub const LINES_PER_NOTCH: i32 = 3;

/// What a wheel movement over a terminal does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelAction {
    /// Report wheel buttons to the application (`count` notches).
    Report {
        /// Toward older lines (wheel up).
        up: bool,
        /// Notches.
        count: u32,
    },
    /// Send arrow keys (alternate screen without mouse reporting).
    Arrows {
        /// Up arrows.
        up: bool,
        /// Number of key presses.
        count: u32,
    },
    /// Scroll the viewport by this many lines (positive: toward older lines).
    Scroll(i32),
}

/// The wheel rule: with mouse reporting on and Shift not held, report the
/// wheel; else on the alternate screen send [`LINES_PER_NOTCH`] arrow keys
/// per notch; else scroll the scrollback. `notches` > 0 is wheel up. Zero
/// notches do nothing.
#[must_use]
pub fn wheel_action(modes: &Modes, shift: bool, notches: i32) -> Option<WheelAction> {
    if notches == 0 {
        return None;
    }
    let up = notches > 0;
    let count = notches.unsigned_abs();
    Some(if modes.mouse != MouseMode::Off && !shift {
        WheelAction::Report { up, count }
    } else if modes.alt_screen {
        WheelAction::Arrows {
            up,
            count: count.saturating_mul(LINES_PER_NOTCH.unsigned_abs()),
        }
    } else {
        WheelAction::Scroll(notches.saturating_mul(LINES_PER_NOTCH))
    })
}

/// Accumulates fractional wheel movement (touchpads) into whole notches.
#[derive(Debug, Default)]
pub struct WheelAccum(f32);

impl WheelAccum {
    /// Adds `notches` (fractional) and returns the whole notches now due.
    pub fn add(&mut self, notches: f32) -> i32 {
        if !notches.is_finite() {
            return 0;
        }
        self.0 += notches;
        let whole = self.0.trunc();
        self.0 -= whole;
        // Bounded: a frame's wheel movement is a handful of notches.
        #[allow(clippy::cast_possible_truncation)]
        let n = whole.clamp(-1000.0, 1000.0) as i32;
        n
    }
}

/// Seconds between presses that still count as one multi-click.
pub const MULTI_CLICK_SECS: f64 = 0.4;

/// Counts single, double and triple clicks at one cell.
#[derive(Debug, Default)]
pub struct ClickCounter {
    last: Option<(f64, (u64, u16))>,
    count: u8,
}

impl ClickCounter {
    /// Registers a press at `at` (line, column) at time `now` (seconds) and
    /// returns the click count: 1, 2 or 3 (a fourth click starts over).
    pub fn press(&mut self, now: f64, at: (u64, u16)) -> u8 {
        let continues = self
            .last
            .is_some_and(|(t, pos)| pos == at && now - t <= MULTI_CLICK_SECS);
        self.count = if continues && self.count < 3 {
            self.count + 1
        } else {
            1
        };
        self.last = Some((now, at));
        self.count
    }
}

/// The cell under a point `rel` (relative to the grid's top-left, in the
/// same unit as `cell`), clamped to the grid.
#[must_use]
pub fn cell_at(rel: (f32, f32), cell: (f32, f32), cols: u16, rows: u16) -> (u16, u16) {
    let axis = |pos: f32, size: f32, n: u16| -> u16 {
        if n == 0 || size.is_nan() || size <= 0.0 || !pos.is_finite() {
            return 0;
        }
        let i = (pos / size).floor().clamp(0.0, f32::from(n - 1));
        // Clamped to 0..n-1 above, so the cast is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = i as u16;
        i
    };
    (axis(rel.0, cell.0, cols), axis(rel.1, cell.1, rows))
}

/// Whether a middle click pastes PRIMARY: unless the program asked for mouse
/// reports (Shift forces the paste).
#[must_use]
pub fn middle_paste_target(reporting: bool, shift: bool) -> bool {
    !reporting || shift
}

/// Mouse report modifier bits: 1 Shift, 2 Alt, 4 Ctrl.
#[must_use]
pub fn mouse_mods(m: Modifiers) -> u8 {
    u8::from(m.shift) | (u8::from(m.alt) << 1) | (u8::from(m.ctrl) << 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::default_bindings;

    #[test]
    fn middle_click_pastes_primary_unless_reporting() {
        assert!(middle_paste_target(false, false));
        assert!(!middle_paste_target(true, false));
    }

    #[test]
    fn shift_middle_click_pastes_even_when_reporting() {
        assert!(middle_paste_target(true, true));
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    #[allow(clippy::trivially_copy_pass_by_ref)] // mirrors `KeyRouter::route`
    fn route_all(events: &[Event], modes: &Modes) -> Vec<Routed> {
        let b = default_bindings();
        let mut r = KeyRouter::default();
        events
            .iter()
            .filter_map(|e| r.route(e, &b, &[], modes))
            .collect()
    }

    fn alt_shift() -> Modifiers {
        Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::NONE
        }
    }

    fn one(events: &[Event]) -> Vec<Routed> {
        route_all(events, &Modes::default())
    }

    #[test]
    fn alt_punctuation_sends_esc_prefix() {
        let got = one(&[key(Key::Period, Modifiers::ALT), text(".")]);
        assert_eq!(got, vec![Routed::Bytes(b"\x1b.".to_vec())]);
    }

    #[test]
    fn alt_shift_punctuation_uses_the_typed_character() {
        let got = one(&[key(Key::Period, alt_shift()), text(">")]);
        assert_eq!(got, vec![Routed::Bytes(b"\x1b>".to_vec())]);
    }

    #[test]
    fn alt_equals_reaches_readline() {
        let got = one(&[key(Key::Equals, Modifiers::ALT), text("=")]);
        assert_eq!(got, vec![Routed::Bytes(b"\x1b=".to_vec())]);
    }

    #[test]
    fn alt_with_a_layout_character_sends_esc_and_the_character() {
        let got = one(&[key(Key::Semicolon, Modifiers::ALT), text("ö")]);
        assert_eq!(got, vec![Routed::Bytes("\x1bö".into())]);
    }

    #[test]
    fn a_lone_alt_press_does_not_prefix_composed_text() {
        let got = one(&[key(Key::AltLeft, Modifiers::ALT), text("é")]);
        assert_eq!(got, vec![Routed::Bytes("é".as_bytes().to_vec())]);
        // A modifier press between Alt+key and its text leaves the flag alone.
        let got = one(&[
            key(Key::Period, Modifiers::ALT),
            key(Key::ShiftLeft, alt_shift()),
            text("."),
        ]);
        assert_eq!(got, vec![Routed::Bytes(b"\x1b.".to_vec())]);
    }

    #[test]
    fn altgr_text_is_not_prefixed() {
        let got = one(&[key(Key::Q, Modifiers::NONE), text("@")]);
        assert_eq!(got, vec![Routed::Bytes(b"@".to_vec())]);
    }

    #[test]
    fn alt_flag_does_not_leak_to_the_next_key() {
        let got = one(&[
            key(Key::Period, Modifiers::ALT),
            text("."),
            key(Key::A, Modifiers::NONE),
            text("a"),
        ]);
        assert_eq!(
            got,
            vec![
                Routed::Bytes(b"\x1b.".to_vec()),
                Routed::Bytes(b"a".to_vec())
            ]
        );
    }

    #[test]
    fn key_release_between_alt_press_and_text_keeps_the_prefix() {
        let release = Event::Key {
            key: Key::Period,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::ALT,
        };
        let got = one(&[key(Key::Period, Modifiers::ALT), release, text(".")]);
        assert_eq!(got, vec![Routed::Bytes(b"\x1b.".to_vec())]);
    }

    #[test]
    fn text_without_a_key_press_is_bare_and_prefix_applies_once() {
        let got = one(&[text("é")]);
        assert_eq!(got, vec![Routed::Bytes("é".into())]);
        let got = one(&[key(Key::Period, Modifiers::ALT), text("."), text("x")]);
        assert_eq!(
            got,
            vec![
                Routed::Bytes(b"\x1b.".to_vec()),
                Routed::Bytes(b"x".to_vec())
            ]
        );
    }

    #[test]
    fn profile_shortcut_routes_to_profile() {
        let b = default_bindings();
        let profiles = [(jetty_config::parse_chord("ctrl+shift+l").unwrap(), 1)];
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let mut r = KeyRouter::default();
        let got: Vec<_> = [
            key(Key::L, ctrl_shift),
            text("L"),
            key(Key::T, ctrl_shift),
            text("T"),
            key(Key::A, Modifiers::NONE),
            text("a"),
        ]
        .iter()
        .filter_map(|e| r.route(e, &b, &profiles, &Modes::default()))
        .collect();
        assert_eq!(
            got,
            vec![
                Routed::Profile(1),
                Routed::Action(Action::NewTab),
                Routed::Bytes(b"a".to_vec()),
            ]
        );
    }

    #[test]
    fn plain_text_goes_to_the_terminal() {
        let got = route_all(
            &[key(Key::A, Modifiers::NONE), text("a")],
            &Modes::default(),
        );
        assert_eq!(got, vec![Routed::Bytes(b"a".to_vec())]);
    }

    #[test]
    fn alt_letter_is_sent_once() {
        let got = route_all(&[key(Key::A, Modifiers::ALT), text("a")], &Modes::default());
        assert_eq!(got, vec![Routed::Bytes(b"\x1ba".to_vec())]);
    }

    #[test]
    fn ctrl_minus_stays_a_shortcut() {
        // Ctrl+- would be 0x1f in xterm; the font shortcut is matched first.
        let got = route_all(&[key(Key::Minus, Modifiers::CTRL)], &Modes::default());
        assert_eq!(got, vec![Routed::Action(Action::FontSmaller)]);
        let got = route_all(&[key(Key::Slash, Modifiers::CTRL)], &Modes::default());
        assert_eq!(got, vec![Routed::Bytes(vec![0x1f])]);
    }

    #[test]
    fn a_shortcut_swallows_its_text() {
        // Some platforms send a text event alongside a modified key (egui-winit
        // notes this for Ctrl chords); the shortcut must swallow it.
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let got = route_all(&[key(Key::T, ctrl_shift), text("T")], &Modes::default());
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
    }

    #[test]
    fn suppression_ends_at_the_next_key() {
        // Enter has no text event; the next key's text must still go through.
        let got = route_all(
            &[
                key(Key::Enter, Modifiers::NONE),
                key(Key::B, Modifiers::NONE),
                text("b"),
            ],
            &Modes::default(),
        );
        assert_eq!(
            got,
            vec![Routed::Bytes(b"\r".to_vec()), Routed::Bytes(b"b".to_vec())]
        );
    }

    #[test]
    fn ctrl_c_and_ctrl_v_go_to_the_shell() {
        let got = route_all(
            &[key(Key::C, Modifiers::CTRL), key(Key::V, Modifiers::CTRL)],
            &Modes::default(),
        );
        assert_eq!(
            got,
            vec![Routed::Bytes(vec![0x03]), Routed::Bytes(vec![0x16])]
        );
    }

    #[test]
    fn paste_binding_and_shift_insert_paste() {
        let got = route_all(
            &[
                key(Key::V, Modifiers::CTRL | Modifiers::SHIFT),
                key(Key::Insert, Modifiers::SHIFT),
            ],
            &Modes::default(),
        );
        assert_eq!(
            got,
            vec![Routed::Action(Action::Paste), Routed::Action(Action::Paste)]
        );
        let got = route_all(&[Event::Paste("hi".into())], &Modes::default());
        assert_eq!(got, vec![Routed::Paste("hi".into())]);
    }

    #[test]
    fn releases_and_clipboard_events_are_ignored() {
        let release = Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(
            route_all(&[release, Event::Copy, Event::Cut], &Modes::default()),
            Vec::new()
        );
    }

    fn modes(mouse: MouseMode, alt_screen: bool) -> Modes {
        let mut m = Modes::default();
        m.mouse = mouse;
        m.alt_screen = alt_screen;
        m
    }

    #[test]
    fn wheel_reports_when_the_app_asks_and_shift_is_up() {
        let m = modes(MouseMode::Click, true);
        assert_eq!(
            wheel_action(&m, false, 2),
            Some(WheelAction::Report { up: true, count: 2 })
        );
        // Shift overrides reporting: alternate screen, so arrow keys.
        assert_eq!(
            wheel_action(&m, true, -1),
            Some(WheelAction::Arrows {
                up: false,
                count: 3
            })
        );
    }

    #[test]
    fn wheel_scrolls_the_scrollback_on_the_main_screen() {
        let m = modes(MouseMode::Off, false);
        assert_eq!(wheel_action(&m, false, 1), Some(WheelAction::Scroll(3)));
        assert_eq!(wheel_action(&m, false, -2), Some(WheelAction::Scroll(-6)));
        assert_eq!(wheel_action(&m, false, 0), None);
        let m = modes(MouseMode::Off, true);
        assert_eq!(
            wheel_action(&m, false, 1),
            Some(WheelAction::Arrows { up: true, count: 3 })
        );
    }

    #[test]
    fn wheel_accumulates_fractions() {
        let mut w = WheelAccum::default();
        assert_eq!(w.add(0.4), 0);
        assert_eq!(w.add(0.4), 0);
        assert_eq!(w.add(0.4), 1);
        assert_eq!(w.add(-1.5), -1);
        assert_eq!(w.add(-0.4), 0);
        assert_eq!(w.add(-0.4), -1);
    }

    #[test]
    fn clicks_count_to_three_then_start_over() {
        let mut c = ClickCounter::default();
        assert_eq!(c.press(0.0, (1, 1)), 1);
        assert_eq!(c.press(0.1, (1, 1)), 2);
        assert_eq!(c.press(0.2, (1, 1)), 3);
        assert_eq!(c.press(0.3, (1, 1)), 1);
        // Too slow, or somewhere else: a new single click.
        assert_eq!(c.press(2.0, (1, 1)), 1);
        assert_eq!(c.press(2.1, (4, 1)), 1);
    }

    #[test]
    fn cell_at_maps_and_clamps() {
        assert_eq!(cell_at((25.0, 41.0), (10.0, 20.0), 80, 24), (2, 2));
        assert_eq!(cell_at((-5.0, -5.0), (10.0, 20.0), 80, 24), (0, 0));
        assert_eq!(cell_at((9999.0, 9999.0), (10.0, 20.0), 80, 24), (79, 23));
    }

    #[test]
    fn mouse_mods_bits() {
        assert_eq!(mouse_mods(Modifiers::NONE), 0);
        assert_eq!(mouse_mods(Modifiers::SHIFT | Modifiers::CTRL), 5);
        assert_eq!(mouse_mods(Modifiers::ALT), 2);
    }

    #[test]
    fn resize_keys_map_arrows_steps_and_finish() {
        let none = Modifiers::NONE;
        let shift = Modifiers::SHIFT;
        assert_eq!(
            resize_key(Key::ArrowLeft, none),
            ResizeKey::Nudge(FocusDir::Left, 1)
        );
        assert_eq!(
            resize_key(Key::ArrowDown, shift),
            ResizeKey::Nudge(FocusDir::Down, 5)
        );
        assert_eq!(
            resize_key(Key::ArrowUp, none),
            ResizeKey::Nudge(FocusDir::Up, 1)
        );
        assert_eq!(
            resize_key(Key::ArrowRight, shift),
            ResizeKey::Nudge(FocusDir::Right, 5)
        );
        assert_eq!(resize_key(Key::Enter, none), ResizeKey::Finish);
        assert_eq!(resize_key(Key::Escape, shift), ResizeKey::Finish);
        assert_eq!(resize_key(Key::A, none), ResizeKey::Other);
        assert_eq!(resize_key(Key::ArrowLeft, Modifiers::ALT), ResizeKey::Other);
    }
}
