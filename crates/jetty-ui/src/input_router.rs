//! Deciding where keyboard and mouse input goes (pure, tested): shortcuts
//! versus key events for the terminal, the wheel routing rule, click counting
//! and pointer to cell mapping.

use std::collections::HashMap;

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord};
use jetty_core::FocusDir;
use jetty_platform::{KeyMods, KeypadKey};
use jetty_protocol::{KeyCode, KeyEvent, KeyKind, MAX_KEY_TEXT, Modes, MouseMode, Pos};

use crate::input::{egui_mod_bits, key_event, keypad_name, may_type_text, platform_mod_bits};
use crate::key_tags::{KeyTagger, KeypadTag, TextKeypad, keypad_types_text};
use crate::selection::SelKind;

/// What one input event turned into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    /// A shortcut fired.
    Action(Action),
    /// A profile's shortcut fired: open a tab with the profile at this index.
    Profile(usize),
    /// A key event for the focused terminal.
    Key(KeyEvent),
    /// Text with no key behind it (a compose or input-method result) for the
    /// focused terminal.
    Text(String),
    /// Clipboard text arrived (only ever requested by the paste action).
    Paste(String),
}

/// A press of a key that types text, waiting for the `Text` event that follows it.
#[derive(Clone, Copy, Debug)]
struct WaitingPress {
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
    kind: KeyKind,
    /// The keypad key it goes as, when the key tap says egui's `key` is a keypad key (ADR-0033).
    keypad: Option<KeypadKey>,
    /// The modifier bits only the key tap knows (Super, Hyper, Meta, the locks), added to egui's.
    platform: u8,
}

/// A press sent and not yet released.
#[derive(Clone, Debug)]
struct HeldPress {
    event: KeyEvent,
    /// The keypad key it went as: its repeats go as that key too.
    keypad: Option<KeypadKey>,
}

/// Turns egui input events into shortcuts and key events.
///
/// egui reports a key press both as a `Key` event and, for keys that type
/// something, as a following `Text` event. The router sends one key event for
/// the pair. It also owns the rules the server cannot know: a key used by a
/// shortcut never reaches the terminal (its `Text` and its release are
/// dropped); a press of a text key without Ctrl or Alt that got no `Text` (a
/// dead key, a Compose step) is dropped, since the engine would type the
/// key's own character for it; and only the releases of presses it sent are
/// sent.
///
/// A key event's modifiers are egui's Shift, Alt and Ctrl with the key
/// tagger's Super, Hyper, Meta, Caps Lock and Num Lock: a tagged press's
/// record's, else the frame's (ADR-0033). Keypad `*`, which egui reports as
/// text only, goes as its keypad key when the tagger matches its text.
///
/// Call order for each event: [`flush_pending`](Self::flush_pending),
/// [`owed_release`](Self::owed_release), [`route`](Self::route); after the
/// frame's last event, [`finish_frame`](Self::finish_frame).
#[derive(Debug, Default)]
pub struct KeyRouter {
    waiting: Option<WaitingPress>,
    suppress_text: bool,
    /// The presses sent and not yet released, by physical key (the logical
    /// key when egui has no physical one).
    held: HashMap<Key, HeldPress>,
    /// The text-only keypad keys (Keypad `*`) pressed and not yet released.
    held_text: Vec<KeypadKey>,
    /// The frame's text-only releases from the tagger, reused.
    releases: Vec<KeypadKey>,
}

impl KeyRouter {
    /// Ends the wait of the press waiting for its text (see
    /// [`finish_frame`](Self::finish_frame)), unless `ev` is the text itself.
    pub fn flush_pending(&mut self, ev: &Event, out: &mut Vec<Routed>) {
        if !matches!(ev, Event::Text(_)) {
            self.send_waiting(out);
        }
    }

    /// Sends the release of a press this router sent. A release of any other
    /// press (a shortcut's, or one from before [`forget`](Self::forget)) is
    /// not sent.
    pub(crate) fn owed_release(&mut self, ev: &Event, tagger: &KeyTagger, out: &mut Vec<Routed>) {
        let Event::Key {
            key,
            physical_key,
            pressed: false,
            modifiers,
            ..
        } = ev
        else {
            return;
        };
        if let Some(press) = self.held.remove(&physical_key.unwrap_or(*key)) {
            let mut release = KeyEvent::new(press.event.key, KeyKind::Release);
            release.mods = egui_mod_bits(*modifiers) | platform_mod_bits(tagger.mods_now());
            release.base_layout = press.event.base_layout;
            out.push(Routed::Key(release));
        }
    }

    /// Routes one event. `tag` is the key tagger's for `ev`: a tagged press
    /// goes as its keypad key (shortcuts still match egui's key). `tagger`
    /// gives the platform's modifiers and matches bare text to Keypad `*`.
    /// `bindings` are the configured shortcuts; `profile_bindings` are the
    /// profiles' shortcuts (chord, profile index), checked after `bindings`.
    pub(crate) fn route(
        &mut self,
        ev: &Event,
        tag: Option<KeypadTag>,
        tagger: &mut KeyTagger,
        bindings: &[(Chord, Action)],
        profile_bindings: &[(Chord, usize)],
        out: &mut Vec<Routed>,
    ) {
        match ev {
            Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
            } => {
                let physical = *physical_key;
                let (kind, keypad, platform) = if *repeat {
                    // A repeat goes as the press it repeats went, with the frame's modifiers.
                    let held = self.held.get(&physical.unwrap_or(*key));
                    (
                        KeyKind::Repeat,
                        held.and_then(|h| h.keypad),
                        tagger.mods_now(),
                    )
                } else {
                    (
                        KeyKind::Press,
                        tag.map(|t| t.key),
                        tag.map_or(tagger.mods_now(), |t| Some(t.mods)),
                    )
                };
                self.route_press(
                    WaitingPress {
                        key: *key,
                        physical,
                        mods: *modifiers,
                        kind,
                        keypad,
                        platform: platform_mod_bits(platform),
                    },
                    bindings,
                    profile_bindings,
                    out,
                );
            }
            Event::Text(text) => self.route_text(text, tagger, out),
            Event::Paste(text) => out.push(Routed::Paste(text.clone())),
            // Releases are `owed_release`'s. Copy/Cut only arrive when egui's
            // clipboard shortcuts are on; the app turns them off so Ctrl+C and
            // Ctrl+X reach the shell as keys.
            _ => {}
        }
    }

    /// Drops a `Text` that follows `ev` in this frame when `ev` is a key
    /// press a mode took before the router (one that closed the search bar
    /// or left select mode): the press was the mode's, so its text is too.
    pub fn swallow_text_of(&mut self, ev: &Event) {
        if matches!(ev, Event::Key { pressed: true, .. }) {
            self.suppress_text = true;
        }
    }

    /// Ends the wait of the press still waiting for its text, at the end of
    /// the frame: with Alt held it is sent without text (for the engine's
    /// chord); otherwise it got no text, so it types nothing and is dropped.
    /// Then sends the release of each Keypad `*` press it sent whose release
    /// record `tagger` drained this frame, with the frame's modifiers.
    pub(crate) fn finish_frame(&mut self, tagger: &mut KeyTagger, out: &mut Vec<Routed>) {
        self.send_waiting(out);
        self.suppress_text = false;
        tagger.take_releases(&mut self.releases);
        let mods = tagger.mods_now();
        for i in 0..self.releases.len() {
            let key = self.releases[i];
            self.send_text_release(key, mods, out);
        }
        self.releases.clear();
    }

    /// Sends a text-only keypad key's release, with the frame's modifiers
    /// (`mods`), if this router sent its press.
    fn send_text_release(&mut self, key: KeypadKey, mods: Option<KeyMods>, out: &mut Vec<Routed>) {
        let Some(i) = self.held_text.iter().position(|&k| k == key) else {
            return;
        };
        self.held_text.swap_remove(i);
        let mut release = KeyEvent::new(KeyCode::Named(keypad_name(key)), KeyKind::Release);
        // egui reports no event for the key, so every modifier is the tap's.
        release.mods = mods.map_or(0, KeyMods::bits);
        out.push(Routed::Key(release));
    }

    /// Forgets the presses sent and not released, so their releases are not
    /// sent (for a focus change: a release owed to one terminal must not reach
    /// another).
    pub fn forget(&mut self) {
        self.held.clear();
        self.held_text.clear();
        self.waiting = None;
        self.suppress_text = false;
    }

    fn route_press(
        &mut self,
        press: WaitingPress,
        bindings: &[(Chord, Action)],
        profile_bindings: &[(Chord, usize)],
        out: &mut Vec<Routed>,
    ) {
        if let Some(shortcut) = shortcut(press, bindings, profile_bindings) {
            self.suppress_text = true;
            out.push(shortcut);
        } else if types_text(press) && !press.mods.ctrl {
            self.suppress_text = false;
            self.waiting = Some(press);
        } else {
            // A Ctrl chord types nothing, even where the platform sends text.
            self.suppress_text = press.mods.ctrl;
            self.send_press(press, "", out);
        }
    }

    fn route_text(&mut self, text: &str, tagger: &mut KeyTagger, out: &mut Vec<Routed>) {
        if text.is_empty() {
            return;
        }
        if let Some(press) = self.waiting.take() {
            if text.len() <= MAX_KEY_TEXT {
                self.send_press(press, text, out);
            } else {
                // Too long for a key event: the text alone, so it types once.
                out.push(Routed::Text(text.to_owned()));
            }
        } else if !std::mem::take(&mut self.suppress_text) {
            // Bare text: Keypad `*` when the tagger has its record.
            match tagger.tag_text(text) {
                Some(keypad) => {
                    if keypad.release_first {
                        self.send_text_release(keypad.key, tagger.mods_now(), out);
                    }
                    self.send_text_keypad(keypad, text, out);
                }
                None => out.push(Routed::Text(text.to_owned())),
            }
        }
    }

    /// Sends a text-only keypad key's press or repeat, typing `text`, and
    /// owes its release.
    fn send_text_keypad(&mut self, keypad: TextKeypad, text: &str, out: &mut Vec<Routed>) {
        let mut event = KeyEvent::new(KeyCode::Named(keypad_name(keypad.key)), keypad.kind);
        // egui reports no modifiers with a `Text`, so every modifier is the tap's.
        event.mods = keypad.mods.bits();
        text.clone_into(&mut event.text);
        if !self.held_text.contains(&keypad.key) {
            self.held_text.push(keypad.key);
        }
        out.push(Routed::Key(event));
    }

    /// Ends the wait: a press with Alt held goes without text; any other
    /// (a text key that got no `Text`) is dropped, with its release.
    fn send_waiting(&mut self, out: &mut Vec<Routed>) {
        if let Some(press) = self.waiting.take().filter(|p| p.mods.alt) {
            self.send_press(press, "", out);
        }
    }

    /// Sends the press as a key event (its keypad key's, when it has one)
    /// and owes its release.
    fn send_press(&mut self, press: WaitingPress, text: &str, out: &mut Vec<Routed>) {
        let Some(mut event) = key_event(press.key, press.physical, press.mods, press.kind, text)
        else {
            return;
        };
        event.mods |= press.platform;
        if let Some(k) = press.keypad {
            event.key = KeyCode::Named(keypad_name(k));
            // Both describe a character key.
            event.shifted = None;
            event.base_layout = None;
        }
        self.held.insert(
            press.physical.unwrap_or(press.key),
            HeldPress {
                event: event.clone(),
                keypad: press.keypad,
            },
        );
        out.push(Routed::Key(event));
    }
}

/// Whether a `Text` event follows the press: a keypad key's says (Keypad Begin, egui's `Num5`, types none), else egui's
/// key's.
fn types_text(press: WaitingPress) -> bool {
    press
        .keypad
        .map_or_else(|| may_type_text(press.key), keypad_types_text)
}

/// The shortcut a key press fires, if any: an action, else a profile.
fn shortcut(
    press: WaitingPress,
    bindings: &[(Chord, Action)],
    profile_bindings: &[(Chord, usize)],
) -> Option<Routed> {
    let (key, keymods) = (press.key, press.mods);
    if let Some(action) = crate::shortcuts::match_action(bindings, key, press.physical, keymods) {
        return Some(Routed::Action(action));
    }
    if let Some(i) = crate::shortcuts::match_binding(profile_bindings, key, press.physical, keymods)
    {
        return Some(Routed::Profile(i));
    }
    if key == Key::Insert && keymods.shift && !keymods.ctrl && !keymods.alt {
        return Some(Routed::Action(Action::Paste));
    }
    None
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

/// Lines scrolled (or wheel steps sent) per wheel notch.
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
    /// Send wheel steps the engine turns into arrow keys (alternate screen
    /// with mouse reporting off, when the program allows alternate scroll).
    AlternateScroll {
        /// Toward older lines (wheel up).
        up: bool,
        /// Number of wheel steps.
        count: u32,
    },
    /// Scroll the viewport by this many lines (positive: toward older lines).
    Scroll(i32),
}

/// The wheel rule: with mouse reporting on and Shift not held, report the
/// wheel. With reporting off on the alternate screen, send [`LINES_PER_NOTCH`]
/// wheel steps per notch for the engine's alternate scroll. With reporting on,
/// Shift held and the alternate screen, do nothing: the engine's alternate
/// scroll only runs with reporting off, so steps would reach the program as
/// shifted wheel reports. Otherwise scroll the scrollback. `notches` > 0 is
/// wheel up; zero notches do nothing.
#[must_use]
pub fn wheel_action(modes: &Modes, shift: bool, notches: i32) -> Option<WheelAction> {
    if notches == 0 {
        return None;
    }
    let up = notches > 0;
    let count = notches.unsigned_abs();
    let reporting = modes.mouse != MouseMode::Off;
    Some(if reporting && !shift {
        WheelAction::Report { up, count }
    } else if modes.alt_screen && reporting {
        return None;
    } else if modes.alt_screen {
        WheelAction::AlternateScroll {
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

/// Seconds between presses that still count as one multi-click: in a
/// terminal pane and on an Overview row.
pub const MULTI_CLICK_SECS: f64 = 0.4;

/// Counts single, double and triple clicks on one target: a cell (`Pos`,
/// in a pane) or an Overview row. A press continues the count when it is on
/// the previous press's target within [`MULTI_CLICK_SECS`] of it.
#[derive(Debug)]
pub struct ClickCounter<K = Pos> {
    last: Option<(f64, K)>,
    count: u8,
}

impl<K> Default for ClickCounter<K> {
    fn default() -> Self {
        Self {
            last: None,
            count: 0,
        }
    }
}

impl<K: Copy + PartialEq> ClickCounter<K> {
    /// Registers a press at `at` at time `now` (seconds) and returns the
    /// click count: 1, 2 or 3 (a fourth click starts over).
    pub fn press(&mut self, now: f64, at: K) -> u8 {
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

/// How a selection started by a primary press grows: Ctrl+Alt held makes it
/// a block (rectangle) whatever the click count, as kitty does; otherwise
/// a double click selects words, a triple click lines, and a single click
/// cells. Alt alone stays free: window managers often take Alt+drag.
#[must_use]
pub fn press_kind(clicks: u8, mods: Modifiers) -> SelKind {
    if mods.ctrl && mods.alt {
        return SelKind::Block;
    }
    match clicks {
        2 => SelKind::Word,
        3 => SelKind::Line,
        _ => SelKind::Cell,
    }
}

/// Whether a middle click pastes PRIMARY: unless the program asked for mouse
/// reports (Shift forces the paste).
#[must_use]
pub fn middle_paste_target(reporting: bool, shift: bool) -> bool {
    !reporting || shift
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::key_event;
    use crate::key_tags::FakeTap;
    use jetty_config::default_bindings;
    use jetty_platform::{KeyMods, KeypadKey};
    use jetty_protocol::KeyName;

    #[test]
    fn middle_click_pastes_primary_unless_reporting() {
        assert!(middle_paste_target(false, false));
        assert!(!middle_paste_target(true, false));
    }

    #[test]
    fn shift_middle_click_pastes_even_when_reporting() {
        assert!(middle_paste_target(true, true));
    }

    #[test]
    fn press_kind_follows_clicks_and_ctrl_alt() {
        let none = Modifiers::NONE;
        assert_eq!(press_kind(1, none), SelKind::Cell);
        assert_eq!(press_kind(2, none), SelKind::Word);
        assert_eq!(press_kind(3, none), SelKind::Line);
        let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
        for clicks in 1..=3 {
            assert_eq!(press_kind(clicks, ctrl_alt), SelKind::Block, "{clicks}");
        }
        // Shift (forcing a selection over mouse reports) keeps the block.
        assert_eq!(press_kind(1, ctrl_alt | Modifiers::SHIFT), SelKind::Block);
        // Either modifier alone is not a block.
        assert_eq!(press_kind(1, Modifiers::ALT), SelKind::Cell);
        assert_eq!(press_kind(1, Modifiers::CTRL), SelKind::Cell);
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn release(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    /// Feeds the events through a router as the app does, then ends the frame.
    fn run_with(router: &mut KeyRouter, events: &[Event]) -> Vec<Routed> {
        let untagged: Vec<_> = events.iter().map(|ev| (ev.clone(), None)).collect();
        run_tagged_with(router, &untagged, &default_bindings())
    }

    /// [`run_with`] for events with the key tagger's tags, under `bindings`.
    fn run_tagged_with(
        router: &mut KeyRouter,
        events: &[(Event, Option<KeypadTag>)],
        bindings: &[(Chord, Action)],
    ) -> Vec<Routed> {
        run_frame(router, &mut KeyTagger::default(), events, bindings)
    }

    /// One frame of `events` with their tags through `router`, with `tagger` (begun by the caller) for the
    /// platform's modifiers and Keypad `*`.
    fn run_frame(
        router: &mut KeyRouter,
        tagger: &mut KeyTagger,
        events: &[(Event, Option<KeypadTag>)],
        bindings: &[(Chord, Action)],
    ) -> Vec<Routed> {
        let mut out = Vec::new();
        for (ev, tag) in events {
            router.flush_pending(ev, &mut out);
            router.owed_release(ev, tagger, &mut out);
            router.route(ev, *tag, tagger, bindings, &[], &mut out);
        }
        router.finish_frame(tagger, &mut out);
        out
    }

    fn run_tagged(events: &[(Event, Option<KeypadTag>)]) -> Vec<Routed> {
        run_tagged_with(&mut KeyRouter::default(), events, &default_bindings())
    }

    /// The tag a keypad press of `key` gets, Num Lock on.
    fn kp(key: KeypadKey) -> KeypadTag {
        KeypadTag {
            key,
            mods: KeyMods::NUM_LOCK,
        }
    }

    /// A keypad key event as the router should send it: no base layout key (it names a character key).
    fn keypad(name: KeyName, mods: u8, kind: KeyKind, text: &str) -> Routed {
        let mut e = KeyEvent::new(KeyCode::Named(name), kind);
        e.mods = mods;
        e.text = text.into();
        Routed::Key(e)
    }

    fn repeat_of(key: Key, physical: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        }
    }

    fn run(events: &[Event]) -> Vec<Routed> {
        run_with(&mut KeyRouter::default(), events)
    }

    /// A key event as the router should send it.
    fn sent(code: KeyCode, mods: u8, kind: KeyKind, text: &str) -> Routed {
        let mut e = KeyEvent::new(code, kind);
        e.mods = mods;
        e.text = text.into();
        e.base_layout = match code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        };
        Routed::Key(e)
    }

    fn named(name: KeyName) -> KeyCode {
        KeyCode::Named(name)
    }

    #[test]
    fn a_bare_letter_binding_takes_the_letter() {
        let mut b = default_bindings();
        b.push((jetty_config::parse_chord("t").unwrap(), Action::NewTab));
        let mut r = KeyRouter::default();
        let mut out = Vec::new();
        for ev in [key(Key::T, Modifiers::NONE), text("t")] {
            r.route(&ev, None, &mut KeyTagger::default(), &b, &[], &mut out);
        }
        r.finish_frame(&mut KeyTagger::default(), &mut out);
        assert_eq!(out, vec![Routed::Action(Action::NewTab)]);
    }

    #[test]
    fn plain_key_waits_for_its_text() {
        let got = run(&[key(Key::A, Modifiers::NONE), text("a")]);
        assert_eq!(got, vec![sent(KeyCode::Char('a'), 0, KeyKind::Press, "a")]);
    }

    #[test]
    fn a_press_without_text_goes_at_frame_end() {
        // A text key that got no text types nothing (#220): no press, and so
        // no release.
        let got = run(&[
            key(Key::A, Modifiers::NONE),
            release(Key::A, Modifiers::NONE),
        ]);
        assert_eq!(got, []);
        // With Alt held the press goes, for the engine's chord.
        let got = run(&[key(Key::A, Modifiers::ALT)]);
        assert_eq!(got, vec![sent(KeyCode::Char('a'), 2, KeyKind::Press, "")]);
    }

    /// The key event the router sends for `key` typing `text` (its code and
    /// base layout follow the text, as for a composed character).
    fn typed(key: Key, mods: Modifiers, kind: KeyKind, text: &str) -> Routed {
        Routed::Key(key_event(key, Some(key), mods, kind, text).expect("a key event"))
    }

    #[test]
    fn a_dead_key_press_types_nothing() {
        // egui-winit 0.38 reports a dead key by its physical key, with no
        // `Text`; the composed character arrives as the next key's text.
        let none = Modifiers::NONE;
        let e_acute = typed(Key::E, none, KeyKind::Press, "é");
        let got = run(&[key(Key::Quote, none), key(Key::E, none), text("é")]);
        assert_eq!(got, vec![e_acute.clone()]);

        // The dead key alone in its frame, the vowel in the next.
        let mut r = KeyRouter::default();
        assert_eq!(run_with(&mut r, &[key(Key::Quote, none)]), []);
        assert_eq!(
            run_with(&mut r, &[key(Key::E, none), text("é")]),
            vec![e_acute.clone()]
        );

        // A modifier press between the dead key and the vowel.
        let shift = Modifiers::SHIFT;
        let got = run(&[
            key(Key::Quote, none),
            key(Key::ShiftLeft, shift),
            key(Key::E, shift),
            text("É"),
        ]);
        let mut shift_press = KeyEvent::new(named(KeyName::LeftShift), KeyKind::Press);
        shift_press.mods = 1;
        assert_eq!(
            got,
            vec![
                Routed::Key(shift_press),
                typed(Key::E, shift, KeyKind::Press, "É")
            ]
        );

        // A three-key Compose sequence (Compose on the Menu key, then ', then
        // e): only the last key types, its text the composed one.
        let menu = key_event(Key::Menu, Some(Key::Menu), none, KeyKind::Press, "").map(Routed::Key);
        let got = run(&[
            key(Key::Menu, none),
            key(Key::Quote, none),
            key(Key::E, none),
            text("é"),
        ]);
        assert_eq!(
            got,
            menu.into_iter()
                .chain([e_acute.clone()])
                .collect::<Vec<_>>()
        );

        // Shift held (a dead diaeresis on Shift+').
        let got = run(&[key(Key::Quote, shift), key(Key::E, shift), text("Ë")]);
        assert_eq!(got, vec![typed(Key::E, shift, KeyKind::Press, "Ë")]);

        // The dead key's release is not sent: its press was not.
        let mut r = KeyRouter::default();
        assert_eq!(run_with(&mut r, &[key(Key::Quote, none)]), []);
        assert_eq!(run_with(&mut r, &[release(Key::Quote, none)]), []);

        // A repeat of the dead key types nothing either.
        let repeat = Event::Key {
            key: Key::Quote,
            physical_key: Some(Key::Quote),
            pressed: true,
            repeat: true,
            modifiers: none,
        };
        assert_eq!(run(&[repeat]), []);
    }

    #[test]
    fn named_key_goes_at_once() {
        let mut r = KeyRouter::default();
        let b = default_bindings();
        let mut out = Vec::new();
        r.route(
            &key(Key::ArrowUp, Modifiers::NONE),
            None,
            &mut KeyTagger::default(),
            &b,
            &[],
            &mut out,
        );
        assert_eq!(out, vec![sent(named(KeyName::Up), 0, KeyKind::Press, "")]);
    }

    #[test]
    fn ctrl_letter_goes_at_once() {
        let mut r = KeyRouter::default();
        let b = default_bindings();
        let mut out = Vec::new();
        r.route(
            &key(Key::C, Modifiers::CTRL),
            None,
            &mut KeyTagger::default(),
            &b,
            &[],
            &mut out,
        );
        assert_eq!(out, vec![sent(KeyCode::Char('c'), 4, KeyKind::Press, "")]);
    }

    #[test]
    fn text_without_a_key_is_text() {
        assert_eq!(run(&[text("日本")]), vec![Routed::Text("日本".into())]);
    }

    #[test]
    fn text_too_long_for_a_key_event_is_sent_as_text() {
        // Sent once, as text: no press without text before it (#220), and so
        // no release after it.
        let long = "é".repeat(MAX_KEY_TEXT);
        let got = run(&[
            key(Key::E, Modifiers::NONE),
            text(&long),
            release(Key::E, Modifiers::NONE),
        ]);
        assert_eq!(got, vec![Routed::Text(long)]);
    }

    #[test]
    fn release_of_a_sent_press_is_sent() {
        let got = run(&[
            key(Key::ArrowUp, Modifiers::NONE),
            release(Key::ArrowUp, Modifiers::NONE),
        ]);
        assert_eq!(
            got,
            vec![
                sent(named(KeyName::Up), 0, KeyKind::Press, ""),
                sent(named(KeyName::Up), 0, KeyKind::Release, ""),
            ]
        );
    }

    #[test]
    fn a_release_carries_the_presss_key_and_the_current_mods() {
        let got = run(&[
            key(Key::A, Modifiers::NONE),
            text("a"),
            release(Key::A, Modifiers::CTRL),
        ]);
        assert_eq!(got[1], sent(KeyCode::Char('a'), 4, KeyKind::Release, ""));
    }

    #[test]
    fn release_of_a_shortcut_press_is_not_sent() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let got = run(&[key(Key::T, ctrl_shift), release(Key::T, ctrl_shift)]);
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
    }

    #[test]
    fn forget_drops_owed_releases() {
        let mut r = KeyRouter::default();
        let got = run_with(&mut r, &[key(Key::ArrowUp, Modifiers::NONE)]);
        assert_eq!(got.len(), 1);
        r.forget();
        assert_eq!(
            run_with(&mut r, &[release(Key::ArrowUp, Modifiers::NONE)]),
            []
        );
    }

    #[test]
    fn modifier_keys_are_sent_as_key_events() {
        let got = run(&[
            key(Key::ShiftLeft, Modifiers::SHIFT),
            release(Key::ShiftLeft, Modifiers::NONE),
        ]);
        let named_shift = |kind, mods| {
            let mut e = KeyEvent::new(named(KeyName::LeftShift), kind);
            e.mods = mods;
            Routed::Key(e)
        };
        assert_eq!(
            got,
            vec![
                named_shift(KeyKind::Press, 1),
                named_shift(KeyKind::Release, 0)
            ]
        );
    }

    #[test]
    fn a_shortcut_flushes_the_waiting_press_first() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        // The waiting press got no text, so it types nothing (#220).
        let got = run(&[key(Key::A, Modifiers::NONE), key(Key::T, ctrl_shift)]);
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
        // An Alt press without text goes before the shortcut.
        let got = run(&[key(Key::A, Modifiers::ALT), key(Key::T, ctrl_shift)]);
        assert_eq!(
            got,
            vec![
                sent(KeyCode::Char('a'), 2, KeyKind::Press, ""),
                Routed::Action(Action::NewTab)
            ]
        );
    }

    #[test]
    fn alt_punctuation_carries_its_text() {
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        let got = run(&[key(Key::Period, alt_shift), text(">")]);
        let mut want = KeyEvent::new(KeyCode::Char('.'), KeyKind::Press);
        want.mods = 3;
        want.text = ">".into();
        want.shifted = Some('>');
        want.base_layout = Some('.');
        assert_eq!(got, vec![Routed::Key(want)]);
    }

    #[test]
    fn repeat_is_a_repeat() {
        let repeat = Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let got = run(&[repeat, text("a")]);
        assert_eq!(got, vec![sent(KeyCode::Char('a'), 0, KeyKind::Repeat, "a")]);
    }

    #[test]
    fn a_shortcut_swallows_its_text() {
        // Some platforms send a text event alongside a modified key (egui-winit
        // notes this for Ctrl chords); the shortcut must swallow it.
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let got = run(&[key(Key::T, ctrl_shift), text("T")]);
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
    }

    #[test]
    fn suppression_ends_at_the_next_key() {
        let got = run(&[
            key(Key::Enter, Modifiers::NONE),
            key(Key::B, Modifiers::NONE),
            text("b"),
        ]);
        assert_eq!(
            got,
            vec![
                sent(named(KeyName::Enter), 0, KeyKind::Press, ""),
                sent(KeyCode::Char('b'), 0, KeyKind::Press, "b"),
            ]
        );
    }

    #[test]
    fn suppression_ends_with_the_frame() {
        let mut r = KeyRouter::default();
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        run_with(&mut r, &[key(Key::T, ctrl_shift)]);
        assert_eq!(
            run_with(&mut r, &[text("é")]),
            vec![Routed::Text("é".into())]
        );
    }

    #[test]
    fn profile_shortcut_routes_to_profile() {
        let b = default_bindings();
        let profiles = [(jetty_config::parse_chord("ctrl+shift+l").unwrap(), 1)];
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let mut r = KeyRouter::default();
        let mut out = Vec::new();
        for ev in [key(Key::L, ctrl_shift), key(Key::T, ctrl_shift)] {
            r.route(
                &ev,
                None,
                &mut KeyTagger::default(),
                &b,
                &profiles,
                &mut out,
            );
        }
        assert_eq!(
            out,
            vec![Routed::Profile(1), Routed::Action(Action::NewTab)]
        );
    }

    /// The default profile shortcuts work on US, where Ctrl+Shift+1
    /// arrives as `!`, and its text is not typed.
    #[test]
    fn ctrl_shift_digit_opens_the_profile_in_that_place() {
        let b = default_bindings();
        let s = jetty_config::Settings::default();
        let profiles = jetty_config::profile_bindings(&s.profiles, &b).unwrap();
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let bang = Event::Key {
            key: Key::Exclamationmark,
            physical_key: Some(Key::Num1),
            pressed: true,
            repeat: false,
            modifiers: ctrl_shift,
        };
        let mut r = KeyRouter::default();
        let mut out = Vec::new();
        for ev in [bang, text("!")] {
            r.route(
                &ev,
                None,
                &mut KeyTagger::default(),
                &b,
                &profiles,
                &mut out,
            );
        }
        assert_eq!(out, vec![Routed::Profile(0)]);
    }

    #[test]
    fn ctrl_minus_stays_a_shortcut() {
        // The font shortcut is matched before the key reaches the engine.
        let got = run(&[key(Key::Minus, Modifiers::CTRL)]);
        assert_eq!(got, vec![Routed::Action(Action::FontSmaller)]);
    }

    #[test]
    fn ctrl_c_and_ctrl_v_go_to_the_shell() {
        let got = run(&[key(Key::C, Modifiers::CTRL), key(Key::V, Modifiers::CTRL)]);
        assert_eq!(
            got,
            vec![
                sent(KeyCode::Char('c'), 4, KeyKind::Press, ""),
                sent(KeyCode::Char('v'), 4, KeyKind::Press, ""),
            ]
        );
    }

    #[test]
    fn paste_binding_and_shift_insert_paste() {
        let got = run(&[
            key(Key::V, Modifiers::CTRL | Modifiers::SHIFT),
            key(Key::Insert, Modifiers::SHIFT),
        ]);
        assert_eq!(
            got,
            vec![Routed::Action(Action::Paste), Routed::Action(Action::Paste)]
        );
        assert_eq!(
            run(&[Event::Paste("hi".into())]),
            vec![Routed::Paste("hi".into())]
        );
    }

    #[test]
    fn a_tagged_press_goes_as_its_keypad_key_with_its_text() {
        let none = Modifiers::NONE;
        let got = run_tagged(&[
            (key(Key::Num5, none), Some(kp(KeypadKey::Kp5))),
            (text("5"), None),
        ]);
        // The tag's Num Lock joins egui's bits.
        assert_eq!(got, vec![keypad(KeyName::Kp5, 128, KeyKind::Press, "5")]);
    }

    #[test]
    fn a_tagged_press_that_gets_no_text_types_nothing() {
        // As for its main-row twin (#220): no press, and so no release.
        let none = Modifiers::NONE;
        let got = run_tagged(&[
            (key(Key::Num5, none), Some(kp(KeypadKey::Kp5))),
            (release(Key::Num5, none), None),
        ]);
        assert_eq!(got, []);
    }

    #[test]
    fn a_tagged_key_that_types_nothing_goes_at_once() {
        let b = default_bindings();
        let mut r = KeyRouter::default();
        let mut out = Vec::new();
        let enter = key(Key::Enter, Modifiers::NONE);
        r.route(
            &enter,
            Some(kp(KeypadKey::Enter)),
            &mut KeyTagger::default(),
            &b,
            &[],
            &mut out,
        );
        let ctrl_5 = key(Key::Num5, Modifiers::CTRL);
        r.route(
            &ctrl_5,
            Some(kp(KeypadKey::Kp5)),
            &mut KeyTagger::default(),
            &b,
            &[],
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                keypad(KeyName::KpEnter, 128, KeyKind::Press, ""),
                keypad(KeyName::Kp5, 4 | 128, KeyKind::Press, ""),
            ]
        );
    }

    #[test]
    fn a_keypad_repeat_and_release_name_the_keypad_key() {
        let none = Modifiers::NONE;
        let got = run_tagged(&[
            (key(Key::Num5, none), Some(kp(KeypadKey::Kp5))),
            (text("5"), None),
            (repeat_of(Key::Num5, Key::Num5), None),
            (text("5"), None),
            (release(Key::Num5, none), None),
        ]);
        assert_eq!(
            got,
            vec![
                // The repeat and release carry the frame's modifiers: none known here.
                keypad(KeyName::Kp5, 128, KeyKind::Press, "5"),
                keypad(KeyName::Kp5, 0, KeyKind::Repeat, "5"),
                keypad(KeyName::Kp5, 0, KeyKind::Release, ""),
            ]
        );
        // Num Lock off: Keypad 4 is egui's ArrowLeft on the physical key Num4.
        let left = Event::Key {
            key: Key::ArrowLeft,
            physical_key: Some(Key::Num4),
            pressed: true,
            repeat: false,
            modifiers: none,
        };
        let left_up = Event::Key {
            key: Key::ArrowLeft,
            physical_key: Some(Key::Num4),
            pressed: false,
            repeat: false,
            modifiers: none,
        };
        let got = run_tagged(&[
            (
                left,
                Some(KeypadTag {
                    key: KeypadKey::Left,
                    mods: KeyMods::EMPTY,
                }),
            ),
            (repeat_of(Key::ArrowLeft, Key::Num4), None),
            (left_up, None),
        ]);
        assert_eq!(
            got,
            vec![
                keypad(KeyName::KpLeft, 0, KeyKind::Press, ""),
                keypad(KeyName::KpLeft, 0, KeyKind::Repeat, ""),
                keypad(KeyName::KpLeft, 0, KeyKind::Release, ""),
            ]
        );
    }

    #[test]
    fn keypad_begin_types_nothing_so_it_goes_at_once() {
        // Keypad 5 with Num Lock off (or Shift+Keypad 5 with it on) is KP_Begin: egui's Num5, with no `Text`.
        let none = Modifiers::NONE;
        let begin = KeypadTag {
            key: KeypadKey::Begin,
            mods: KeyMods::EMPTY,
        };
        let got = run_tagged(&[
            (key(Key::Num5, none), Some(begin)),
            (repeat_of(Key::Num5, Key::Num5), None),
            (release(Key::Num5, none), None),
        ]);
        assert_eq!(
            got,
            vec![
                keypad(KeyName::KpBegin, 0, KeyKind::Press, ""),
                keypad(KeyName::KpBegin, 0, KeyKind::Repeat, ""),
                keypad(KeyName::KpBegin, 0, KeyKind::Release, ""),
            ]
        );
    }

    #[test]
    fn a_main_row_repeat_after_a_keypad_press_stays_the_main_row_key() {
        // egui gives both 5 keys the physical key Num5: the name sticks to the press, not the key.
        let none = Modifiers::NONE;
        let got = run_tagged(&[
            (key(Key::Num5, none), Some(kp(KeypadKey::Kp5))),
            (text("5"), None),
            (release(Key::Num5, none), None),
            (key(Key::Num5, none), None),
            (text("5"), None),
            (repeat_of(Key::Num5, Key::Num5), None),
            (text("5"), None),
        ]);
        assert_eq!(
            got[2..],
            [
                sent(KeyCode::Char('5'), 0, KeyKind::Press, "5"),
                sent(KeyCode::Char('5'), 0, KeyKind::Repeat, "5"),
            ]
        );
    }

    /// A tagger begun on a tap holding `records`, with the tap's modifiers `mods`.
    fn tagger_with(
        records: &[jetty_platform::KeyRecord],
        mods: Option<KeyMods>,
    ) -> (FakeTap, KeyTagger) {
        let tap = FakeTap::default();
        tap.set_mods(mods);
        for r in records {
            tap.push(*r);
        }
        let mut tagger = KeyTagger::default();
        tagger.begin_frame(&mut tap.clone());
        (tap, tagger)
    }

    fn multiply_record(action: jetty_platform::KeyAction) -> jetty_platform::KeyRecord {
        jetty_platform::KeyRecord {
            key: KeypadKey::Multiply,
            action,
            code: 63,
            mods: KeyMods::NUM_LOCK,
        }
    }

    #[test]
    fn a_bare_star_with_a_keypad_multiply_record_goes_as_the_keypad_key() {
        use jetty_platform::KeyAction;
        let (tap, mut tagger) = tagger_with(&[multiply_record(KeyAction::Press)], None);
        let mut r = KeyRouter::default();
        let b = default_bindings();
        let got = run_frame(&mut r, &mut tagger, &[(text("*"), None)], &b);
        assert_eq!(
            got,
            vec![keypad(KeyName::KpMultiply, 128, KeyKind::Press, "*")]
        );
        tap.push(multiply_record(KeyAction::Release));
        tagger.begin_frame(&mut tap.clone());
        let got = run_frame(&mut r, &mut tagger, &[], &b);
        assert_eq!(
            got,
            vec![keypad(KeyName::KpMultiply, 0, KeyKind::Release, "")],
            "the release carries the frame's modifiers (none known here)"
        );
    }

    #[test]
    fn a_keypad_multiply_release_is_sent_only_after_its_press() {
        // The router sent no press (the text was a shortcut's to swallow), so it sends no release.
        use jetty_platform::KeyAction;
        let (tap, mut tagger) = tagger_with(&[multiply_record(KeyAction::Press)], None);
        let mut r = KeyRouter::default();
        let mut b = default_bindings();
        b.push((
            jetty_config::parse_chord("shift+8").unwrap(),
            Action::NewTab,
        ));
        let got = run_frame(
            &mut r,
            &mut tagger,
            &[(key(Key::Num8, Modifiers::SHIFT), None), (text("*"), None)],
            &b,
        );
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
        tap.push(multiply_record(KeyAction::Release));
        tagger.begin_frame(&mut tap.clone());
        assert_eq!(run_frame(&mut r, &mut tagger, &[], &b), vec![]);
    }

    #[test]
    fn a_tagged_press_a_shortcut_takes_fires_the_shortcut() {
        // Shortcuts match egui's key: Keypad Enter fires a binding on `enter`, and its release goes nowhere.
        let mut b = default_bindings();
        b.push((jetty_config::parse_chord("enter").unwrap(), Action::NewTab));
        let none = Modifiers::NONE;
        let got = run_tagged_with(
            &mut KeyRouter::default(),
            &[
                (key(Key::Enter, none), Some(kp(KeypadKey::Enter))),
                (release(Key::Enter, none), None),
            ],
            &b,
        );
        assert_eq!(got, vec![Routed::Action(Action::NewTab)]);
    }

    #[test]
    fn clipboard_events_are_ignored() {
        assert_eq!(run(&[Event::Copy, Event::Cut]), Vec::new());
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
        // Shift on the alternate screen with reporting on: the engine's
        // alternate scroll would not run, so nothing is sent.
        assert_eq!(wheel_action(&m, true, -1), None);
        // Shift on the main screen still scrolls the scrollback.
        let main = modes(MouseMode::Click, false);
        assert_eq!(wheel_action(&main, true, 1), Some(WheelAction::Scroll(3)));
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
            Some(WheelAction::AlternateScroll { up: true, count: 3 })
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

    fn at(line: u64, offset: u32) -> Pos {
        Pos::new(jetty_protocol::ScreenView::Primary, line, offset)
    }

    #[test]
    fn clicks_count_to_three_then_start_over() {
        let mut c = ClickCounter::default();
        assert_eq!(c.press(0.0, at(1, 1)), 1);
        assert_eq!(c.press(0.1, at(1, 1)), 2);
        assert_eq!(c.press(0.2, at(1, 1)), 3);
        assert_eq!(c.press(0.3, at(1, 1)), 1);
        // Too slow, or somewhere else: a new single click.
        assert_eq!(c.press(2.0, at(1, 1)), 1);
        assert_eq!(c.press(2.1, at(4, 1)), 1);
    }

    #[test]
    fn cell_at_maps_and_clamps() {
        assert_eq!(cell_at((25.0, 41.0), (10.0, 20.0), 80, 24), (2, 2));
        assert_eq!(cell_at((-5.0, -5.0), (10.0, 20.0), 80, 24), (0, 0));
        assert_eq!(cell_at((9999.0, 9999.0), (10.0, 20.0), 80, 24), (79, 23));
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
