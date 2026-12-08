//! The kitty keyboard protocol: key reports as `CSI … u` and its relatives, for every combination of flags.
//!
//! Deciding what an event becomes ([`decide`]) is kept apart from writing it ([`Report::write`]).

use super::keymap::{self, KeyClass, KittyForm, LegacyForm};
use super::seq::{push_csi, push_decimal};
use super::{Key, KeyEvent, KeyKind, Modifiers, NamedKey};
use crate::state::KittyFlags;

/// The modifiers that make a text key a chord (everything but Shift and the locks).
const CHORD: Modifiers = Modifiers::ALT
    .union(Modifiers::CTRL)
    .union(Modifiers::SUPER)
    .union(Modifiers::HYPER)
    .union(Modifiers::META);

const LOCKS: Modifiers = Modifiers::CAPS_LOCK.union(Modifiers::NUM_LOCK);

/// The modifiers xterm's legacy function-key forms can carry.
const LEGACY_FUNCTIONAL: Modifiers = Modifiers::SHIFT
    .union(Modifiers::ALT)
    .union(Modifiers::CTRL)
    .union(LOCKS);

/// Appends the report for `event` and returns true; returns false (writing nothing) when the event is sent as its
/// legacy bytes instead. `flags` is not empty.
#[must_use]
pub(super) fn encode(flags: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>) -> bool {
    match decide(flags, event) {
        Decision::Report(report) => report.write(out),
        Decision::Plain(plain) => plain.write(out),
        Decision::Nothing => {}
        Decision::Legacy => return false,
    }
    true
}

/// What the protocol makes of one key event.
enum Decision<'a> {
    /// An escape-coded report.
    Report(Report<'a>),
    /// The key's text, unchanged.
    Plain(Plain<'a>),
    /// The legacy bytes, which the caller writes.
    Legacy,
    /// Nothing.
    Nothing,
}

/// A keypad key sent as the text it types.
enum Plain<'a> {
    Text(&'a str),
    Byte(u8),
}

impl Plain<'_> {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Text(text) => out.extend_from_slice(text.as_bytes()),
            Self::Byte(byte) => out.push(*byte),
        }
    }
}

/// Whether the key came up or repeated, as the event sub-field of the modifiers parameter writes it.
#[derive(Clone, Copy)]
enum EventField {
    Repeat = 2,
    Release = 3,
}

/// An escape-coded key report.
struct Report<'a> {
    form: KittyForm,
    /// The shifted and base layout keys, `CSI code : shifted : base`.
    shifted: Option<char>,
    base_layout: Option<char>,
    /// `1 + modifier bits`.
    modifiers: u32,
    event: Option<EventField>,
    text: Option<&'a str>,
}

impl Report<'_> {
    fn has_modifier_field(&self) -> bool {
        self.modifiers > 1 || self.event.is_some()
    }

    fn write_modifier_field(&self, out: &mut Vec<u8>) {
        if self.has_modifier_field() {
            push_decimal(out, self.modifiers);
        }
        if let Some(event) = self.event {
            out.push(b':');
            push_decimal(out, event as u32);
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        push_csi(out);
        match self.form {
            KittyForm::Letter(letter) => {
                if self.has_modifier_field() {
                    out.extend_from_slice(b"1;");
                    self.write_modifier_field(out);
                }
                out.push(letter);
            }
            KittyForm::Tilde(number) => {
                push_decimal(out, u32::from(number));
                if self.has_modifier_field() {
                    out.push(b';');
                    self.write_modifier_field(out);
                }
                out.push(b'~');
            }
            KittyForm::Code(code) => {
                push_decimal(out, code);
                self.write_alternates(out);
                if self.has_modifier_field() || self.text.is_some() {
                    out.push(b';');
                    self.write_modifier_field(out);
                }
                if let Some(text) = self.text {
                    out.push(b';');
                    write_code_points(out, text.chars());
                }
                out.push(b'u');
            }
        }
    }

    /// `:shifted:base`, `:shifted` or `::base`.
    fn write_alternates(&self, out: &mut Vec<u8>) {
        if self.shifted.is_none() && self.base_layout.is_none() {
            return;
        }
        out.push(b':');
        if let Some(shifted) = self.shifted {
            push_decimal(out, u32::from(shifted));
        }
        if let Some(base) = self.base_layout {
            out.push(b':');
            push_decimal(out, u32::from(base));
        }
    }
}

/// `code_points` in decimal, joined by `:`.
fn write_code_points(out: &mut Vec<u8>, code_points: impl Iterator<Item = char>) {
    for (i, c) in code_points.enumerate() {
        if i > 0 {
            out.push(b':');
        }
        push_decimal(out, u32::from(c));
    }
}

/// Appends `text` committed with no key. Under report-all-keys and report-text it is a text event, `CSI 0 ; ; code
/// points u` with the control characters left out (nothing if none remain); under any other flags it is `text` as
/// typed.
pub(super) fn encode_text(flags: KittyFlags, text: &str, out: &mut Vec<u8>) {
    if !flags.contains(KittyFlags::REPORT_ALL_AS_ESCAPES.union(KittyFlags::REPORT_TEXT)) {
        out.extend_from_slice(text.as_bytes());
        return;
    }
    let mut printable = text.chars().filter(|c| !c.is_control()).peekable();
    if printable.peek().is_none() {
        return;
    }
    push_csi(out);
    out.extend_from_slice(b"0;;");
    write_code_points(out, printable);
    out.push(b'u');
}

fn holds_any(mods: Modifiers, set: Modifiers) -> bool {
    mods.bits() & set.bits() != 0
}

/// Decides what `event` becomes under `flags` (not empty), by the class of its key.
fn decide(flags: KittyFlags, event: &KeyEvent) -> Decision<'_> {
    let key = Keys {
        flags,
        event,
        down: event.kind != KeyKind::Release,
    };
    if !key.down && !flags.contains(KittyFlags::REPORT_EVENTS) {
        return Decision::Nothing;
    }
    match event.key {
        Key::Char(c) => key.text_key(c),
        Key::Named(named) => match keymap::named(named) {
            None => Decision::Nothing,
            Some(spec) => match spec.class {
                KeyClass::Escape => key.escape(spec.kitty),
                KeyClass::Enter | KeyClass::Tab | KeyClass::Backspace => key.editing(spec.kitty),
                KeyClass::Keypad => key.keypad(spec.kitty, spec.legacy),
                KeyClass::Modifier(bit) => key.modifier(spec.kitty, bit),
                KeyClass::Lock => key.lock(spec.kitty),
                KeyClass::Functional => key.functional(named, spec.kitty),
            },
        },
    }
}

/// One event under one flag set; each method is the rule for a class of key.
struct Keys<'a> {
    flags: KittyFlags,
    event: &'a KeyEvent,
    /// A press or repeat.
    down: bool,
}

impl<'a> Keys<'a> {
    fn disambiguate(&self) -> bool {
        self.flags.contains(KittyFlags::DISAMBIGUATE)
    }

    fn all_as_escapes(&self) -> bool {
        self.flags.contains(KittyFlags::REPORT_ALL_AS_ESCAPES)
    }

    /// The legacy bytes for a press or repeat, nothing for a release.
    fn fallback(&self) -> Decision<'a> {
        if self.down {
            Decision::Legacy
        } else {
            Decision::Nothing
        }
    }

    fn coded(&self, form: KittyForm, mods: Modifiers) -> Decision<'a> {
        Decision::Report(report(self.flags, self.event, form, mods))
    }

    /// Escape-coded when `escape`, else the fallback.
    fn coded_if(&self, escape: bool, form: KittyForm) -> Decision<'a> {
        if escape {
            self.coded(form, self.event.mods)
        } else {
            self.fallback()
        }
    }

    fn text_key(&self, c: char) -> Decision<'a> {
        let chord = self.disambiguate() && holds_any(self.event.mods, CHORD);
        self.coded_if(
            self.all_as_escapes() || chord,
            KittyForm::Code(u32::from(c)),
        )
    }

    fn escape(&self, form: KittyForm) -> Decision<'a> {
        self.coded_if(self.disambiguate() || self.all_as_escapes(), form)
    }

    /// Enter, Tab and Backspace: flag 1 reports a press only when a modifier other than a lock is held.
    fn editing(&self, form: KittyForm) -> Decision<'a> {
        let modified =
            self.down && self.disambiguate() && !self.event.mods.difference(LOCKS).is_empty();
        self.coded_if(self.all_as_escapes() || modified, form)
    }

    fn keypad(&self, form: KittyForm, legacy: LegacyForm) -> Decision<'a> {
        if self.all_as_escapes() {
            return self.coded(form, self.event.mods);
        }
        if !self.disambiguate() {
            return self.fallback();
        }
        match keypad_text(self.event, legacy) {
            Some(plain) if self.down => Decision::Plain(plain),
            Some(_) => Decision::Nothing,
            None => self.coded(form, self.event.mods),
        }
    }

    /// A modifier key is reported only under flag 8; it sets its own bit on press and clears it on release.
    fn modifier(&self, form: KittyForm, bit: Modifiers) -> Decision<'a> {
        if !self.all_as_escapes() {
            return Decision::Nothing;
        }
        let mods = if self.down {
            self.event.mods.union(bit)
        } else {
            self.event.mods.difference(bit)
        };
        self.coded(form, mods)
    }

    fn lock(&self, form: KittyForm) -> Decision<'a> {
        if self.all_as_escapes() {
            self.coded(form, self.event.mods)
        } else {
            Decision::Nothing
        }
    }

    /// Always escape-coded, except that without flag 1 or 8 a press or repeat with no event field keeps xterm's
    /// legacy form where the key has one the protocol shares.
    fn functional(&self, key: NamedKey, form: KittyForm) -> Decision<'a> {
        let shared_form =
            matches!(form, KittyForm::Letter(_) | KittyForm::Tilde(_)) || key == NamedKey::Menu;
        let keeps_legacy = !self.disambiguate()
            && !self.all_as_escapes()
            && self.down
            && event_field(self.flags, self.event.kind).is_none()
            && shared_form
            && self.event.mods.difference(LEGACY_FUNCTIONAL).is_empty();
        if keeps_legacy {
            Decision::Legacy
        } else {
            self.coded(form, self.event.mods)
        }
    }
}

/// What a keypad key types when flag 1 does not escape-code it: its text, or its text byte, if that byte is
/// printable and no chord modifier is held.
fn keypad_text(event: &KeyEvent, legacy: LegacyForm) -> Option<Plain<'_>> {
    let LegacyForm::Keypad { text, .. } = legacy else {
        return None;
    };
    if !(0x20..0x7f).contains(&text) || holds_any(event.mods, CHORD) {
        return None;
    }
    Some(
        event
            .printable_text()
            .map_or(Plain::Byte(text), Plain::Text),
    )
}

fn event_field(flags: KittyFlags, kind: KeyKind) -> Option<EventField> {
    if !flags.contains(KittyFlags::REPORT_EVENTS) {
        return None;
    }
    match kind {
        KeyKind::Press => None,
        KeyKind::Repeat => Some(EventField::Repeat),
        KeyKind::Release => Some(EventField::Release),
    }
}

/// The report for `event` in `form`, with `mods` as the modifiers it carries.
fn report(flags: KittyFlags, event: &KeyEvent, form: KittyForm, mods: Modifiers) -> Report<'_> {
    let is_char = matches!(event.key, Key::Char(_));
    let alternates = is_char && flags.contains(KittyFlags::REPORT_ALTERNATES);
    let shifted = (alternates && mods.contains(Modifiers::SHIFT))
        .then(|| event.typed_char())
        .flatten()
        .filter(|&typed| event.key != Key::Char(typed));
    let base_layout = alternates
        .then_some(event.base_layout)
        .flatten()
        .filter(|&base| event.key != Key::Char(base));
    let wants_text = flags
        .contains(KittyFlags::REPORT_ALL_AS_ESCAPES.union(KittyFlags::REPORT_TEXT))
        && event.kind != KeyKind::Release;
    Report {
        form,
        shifted,
        base_layout,
        modifiers: 1 + u32::from(mods.bits()),
        event: event_field(flags, event.kind),
        text: if wants_text {
            event.printable_text()
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::input::{KeyEvent, KeyKind, NamedKey, encode_key, encode_text};
    use crate::state::{AnsiMode, DecMode, Keypad, KittyFlags, Modes};

    fn rep(event: KeyEvent) -> KeyEvent {
        event.kind(KeyKind::Repeat)
    }

    fn rel(event: KeyEvent) -> KeyEvent {
        event.kind(KeyKind::Release)
    }

    fn ckm() -> Modes {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::CursorKeys, true);
        modes
    }

    fn kpam() -> Modes {
        let mut modes = Modes::default();
        modes.set_keypad(Keypad::Application);
        modes
    }

    fn check_in(modes: &Modes, flags: u8, vectors: Vec<(KeyEvent, &str)>) {
        for (event, expected) in vectors {
            let mut out = Vec::new();
            encode_key(
                modes,
                KittyFlags::from_bits_truncate(flags),
                &event,
                &mut out,
            );
            assert_eq!(
                String::from_utf8_lossy(&out),
                expected,
                "flags {flags}: {event:?} -> {expected:?}"
            );
        }
    }

    fn check(flags: u8, vectors: Vec<(KeyEvent, &str)>) {
        check_in(&Modes::default(), flags, vectors);
    }

    #[test]
    fn disambiguate() {
        use NamedKey as K;
        check(
            1,
            vec![
                (KeyEvent::named(K::Escape, ""), "\x1b[27u"),
                (KeyEvent::char('c', "C"), "\x1b[99;5u"),
                (KeyEvent::char('a', "A").text("a"), "\x1b[97;3u"),
                (KeyEvent::char('a', "AC"), "\x1b[97;7u"),
                (
                    KeyEvent::char('a', "SA").text("A").shifted('A'),
                    "\x1b[97;4u",
                ),
                (KeyEvent::char('a', "SC").shifted('A'), "\x1b[97;6u"),
                (KeyEvent::char('i', "C"), "\x1b[105;5u"),
                (KeyEvent::char(' ', "C"), "\x1b[32;5u"),
                (KeyEvent::char('a', "U"), "\x1b[97;9u"),
                (KeyEvent::char('a', "M"), "\x1b[97;33u"),
                (KeyEvent::named(K::Enter, ""), "\r"),
                (KeyEvent::named(K::Tab, ""), "\t"),
                (KeyEvent::named(K::Backspace, ""), "\x7f"),
                (KeyEvent::named(K::Enter, "S"), "\x1b[13;2u"),
                (KeyEvent::named(K::Enter, "C"), "\x1b[13;5u"),
                (KeyEvent::named(K::Tab, "S"), "\x1b[9;2u"),
                (KeyEvent::named(K::Tab, "SC"), "\x1b[9;6u"),
                (KeyEvent::named(K::Backspace, "C"), "\x1b[127;5u"),
                (KeyEvent::named(K::Enter, "A"), "\x1b[13;3u"),
                (KeyEvent::named(K::Enter, "N"), "\r"),
                (KeyEvent::char('a', "").text("a"), "a"),
                (KeyEvent::char('a', "S").text("A"), "A"),
                (KeyEvent::char('5', "").text("5"), "5"),
                (KeyEvent::char('a', "K").text("A"), "A"),
                (KeyEvent::named(K::Up, ""), "\x1b[A"),
                (KeyEvent::named(K::Up, "C"), "\x1b[1;5A"),
                (KeyEvent::named(K::Home, ""), "\x1b[H"),
                (KeyEvent::named(K::End, ""), "\x1b[F"),
                (KeyEvent::named(K::F(1), ""), "\x1b[P"),
                (KeyEvent::named(K::F(1), "S"), "\x1b[1;2P"),
                (KeyEvent::named(K::F(3), ""), "\x1b[13~"),
                (KeyEvent::named(K::F(5), ""), "\x1b[15~"),
                (KeyEvent::named(K::Delete, ""), "\x1b[3~"),
                (KeyEvent::named(K::PageUp, "C"), "\x1b[5;5~"),
                (KeyEvent::named(K::F(13), ""), "\x1b[57376u"),
                (KeyEvent::named(K::F(35), ""), "\x1b[57398u"),
                (KeyEvent::named(K::Menu, ""), "\x1b[57363u"),
                (KeyEvent::named(K::MediaPlayPause, ""), "\x1b[57430u"),
                (KeyEvent::named(K::PrintScreen, "S"), "\x1b[57361;2u"),
            ],
        );
        check_in(
            &ckm(),
            1,
            vec![
                (KeyEvent::named(K::Up, ""), "\x1b[A"),
                (KeyEvent::named(K::Up, "C"), "\x1b[1;5A"),
            ],
        );
    }

    #[test]
    fn disambiguate_releases_and_repeats_without_event_types() {
        use NamedKey as K;
        check(
            1,
            vec![
                (rel(KeyEvent::named(K::Escape, "")), ""),
                (rel(KeyEvent::char('c', "C")), ""),
                (rel(KeyEvent::named(K::Up, "")), ""),
                (rel(KeyEvent::named(K::Enter, "S")), ""),
                (rep(KeyEvent::named(K::Escape, "")), "\x1b[27u"),
                (rep(KeyEvent::named(K::Up, "C")), "\x1b[1;5A"),
                (rep(KeyEvent::named(K::Enter, "")), "\r"),
                (KeyEvent::named(K::LeftShift, "S"), ""),
                (KeyEvent::named(K::CapsLock, ""), ""),
            ],
        );
    }

    #[test]
    fn lock_modifiers() {
        use NamedKey as K;
        check(
            1,
            vec![
                (KeyEvent::named(K::Up, "N"), "\x1b[1;129A"),
                (KeyEvent::named(K::Escape, "K"), "\x1b[27;65u"),
                (KeyEvent::char('a', "K").text("A"), "A"),
                (KeyEvent::char('c', "CK"), "\x1b[99;69u"),
                (KeyEvent::named(K::Enter, "K"), "\r"),
            ],
        );
    }

    #[test]
    fn keypad_keys() {
        use NamedKey as K;
        check(
            1,
            vec![
                (KeyEvent::named(K::Kp5, "N").text("5"), "5"),
                (KeyEvent::named(K::Kp5, "N"), "5"),
                (KeyEvent::named(K::Kp5, "NC"), "\x1b[57404;133u"),
                (KeyEvent::named(K::KpEnter, ""), "\x1b[57414u"),
                (KeyEvent::named(K::KpUp, ""), "\x1b[57419u"),
                (KeyEvent::named(K::KpBegin, ""), "\x1b[E"),
                (KeyEvent::named(K::KpBegin, "C"), "\x1b[1;5E"),
                (rel(KeyEvent::named(K::Kp5, "N")), ""),
            ],
        );
        check(
            3,
            vec![
                (rel(KeyEvent::named(K::Kp5, "N")), ""),
                (rel(KeyEvent::named(K::KpEnter, "")), "\x1b[57414;1:3u"),
                (rel(KeyEvent::named(K::KpUp, "")), "\x1b[57419;1:3u"),
            ],
        );
        check(
            9,
            vec![(KeyEvent::named(K::Kp5, "N").text("5"), "\x1b[57404;129u")],
        );
        check(2, vec![(KeyEvent::named(K::Kp5, "N").text("5"), "5")]);
        check_in(&kpam(), 2, vec![(KeyEvent::named(K::Kp5, ""), "\x1bOu")]);
    }

    #[test]
    fn event_types() {
        use NamedKey as K;
        check(
            3,
            vec![
                (rep(KeyEvent::named(K::Escape, "")), "\x1b[27;1:2u"),
                (rel(KeyEvent::named(K::Escape, "")), "\x1b[27;1:3u"),
                (rel(KeyEvent::char('c', "C")), "\x1b[99;5:3u"),
                (rel(KeyEvent::named(K::Up, "")), "\x1b[1;1:3A"),
                (rel(KeyEvent::named(K::F(5), "")), "\x1b[15;1:3~"),
                (rel(KeyEvent::named(K::Enter, "")), ""),
                (rel(KeyEvent::named(K::Tab, "")), ""),
                (rel(KeyEvent::named(K::Backspace, "")), ""),
                (rel(KeyEvent::named(K::Enter, "C")), ""),
                (rel(KeyEvent::char('a', "")), ""),
                (KeyEvent::char('a', "").text("a"), "a"),
                (KeyEvent::named(K::Escape, ""), "\x1b[27u"),
                (KeyEvent::named(K::Up, ""), "\x1b[A"),
                (rep(KeyEvent::named(K::Enter, "")), "\r"),
                (rep(KeyEvent::named(K::Up, "")), "\x1b[1;1:2A"),
            ],
        );
    }

    #[test]
    fn event_types_alone_keep_legacy_presses() {
        use NamedKey as K;
        check(
            2,
            vec![
                (KeyEvent::named(K::Up, ""), "\x1b[A"),
                (rel(KeyEvent::named(K::Up, "")), "\x1b[1;1:3A"),
                (KeyEvent::named(K::Up, "C"), "\x1b[1;5A"),
                (KeyEvent::char('a', "C"), "\x01"),
                (rel(KeyEvent::char('a', "C")), ""),
                (KeyEvent::named(K::Escape, ""), "\x1b"),
                (rel(KeyEvent::named(K::Escape, "")), ""),
                (KeyEvent::named(K::F(13), ""), "\x1b[57376u"),
                (KeyEvent::named(K::MediaPlay, ""), "\x1b[57428u"),
                (KeyEvent::named(K::Menu, ""), "\x1b[29~"),
                (KeyEvent::named(K::Up, "U"), "\x1b[1;9A"),
            ],
        );
        check_in(&ckm(), 2, vec![(KeyEvent::named(K::Up, ""), "\x1bOA")]);
    }

    #[test]
    fn alternate_keys() {
        use NamedKey as K;
        check(
            5,
            vec![
                (KeyEvent::char('a', "SC").shifted('A'), "\x1b[97:65;6u"),
                (KeyEvent::char('a', "SC"), "\x1b[97:65;6u"),
                (
                    KeyEvent::char('с', "A").text("с").base('c'),
                    "\x1b[1089::99;3u",
                ),
                (KeyEvent::char('с', "C").base('c'), "\x1b[1089::99;5u"),
                (
                    KeyEvent::char(';', "SA").text(":").shifted(':'),
                    "\x1b[59:58;4u",
                ),
                (KeyEvent::named(K::Up, "S"), "\x1b[1;2A"),
                (KeyEvent::char('a', "C").base('a'), "\x1b[97;5u"),
            ],
        );
        check(
            1,
            vec![
                (KeyEvent::char('с', "A").text("с").base('c'), "\x1b[1089;3u"),
                (KeyEvent::char('a', "SC").shifted('A'), "\x1b[97;6u"),
            ],
        );
    }

    #[test]
    fn report_all_keys() {
        use NamedKey as K;
        check(
            9,
            vec![
                (KeyEvent::char('a', "").text("a"), "\x1b[97u"),
                (
                    KeyEvent::char('a', "S").text("A").shifted('A'),
                    "\x1b[97;2u",
                ),
                (KeyEvent::named(K::Enter, ""), "\x1b[13u"),
                (KeyEvent::named(K::Tab, ""), "\x1b[9u"),
                (KeyEvent::named(K::Backspace, ""), "\x1b[127u"),
                (KeyEvent::named(K::Escape, ""), "\x1b[27u"),
                (KeyEvent::named(K::LeftShift, "S"), "\x1b[57441;2u"),
                (KeyEvent::named(K::LeftShift, ""), "\x1b[57441;2u"),
                (KeyEvent::named(K::RightControl, "C"), "\x1b[57448;5u"),
                (KeyEvent::named(K::LeftAlt, ""), "\x1b[57443;3u"),
                (KeyEvent::named(K::LeftSuper, ""), "\x1b[57444;9u"),
                (KeyEvent::named(K::IsoLevel3Shift, ""), "\x1b[57453u"),
                (KeyEvent::named(K::CapsLock, ""), "\x1b[57358u"),
                (KeyEvent::named(K::CapsLock, "K"), "\x1b[57358;65u"),
                (KeyEvent::named(K::ScrollLock, ""), "\x1b[57359u"),
                (KeyEvent::named(K::NumLock, "N"), "\x1b[57360;129u"),
                (KeyEvent::named(K::Up, ""), "\x1b[A"),
                (KeyEvent::named(K::F(3), ""), "\x1b[13~"),
                (rel(KeyEvent::char('a', "")), ""),
            ],
        );
        check_in(&ckm(), 9, vec![(KeyEvent::named(K::Up, ""), "\x1b[A")]);
    }

    #[test]
    fn report_all_keys_with_event_types() {
        use NamedKey as K;
        check(
            11,
            vec![
                (rel(KeyEvent::named(K::LeftShift, "S")), "\x1b[57441;1:3u"),
                (rel(KeyEvent::named(K::LeftShift, "")), "\x1b[57441;1:3u"),
                (rel(KeyEvent::named(K::Enter, "")), "\x1b[13;1:3u"),
                (rel(KeyEvent::char('a', "")), "\x1b[97;1:3u"),
                (rep(KeyEvent::char('a', "").text("a")), "\x1b[97;1:2u"),
            ],
        );
    }

    #[test]
    fn associated_text() {
        check(
            25,
            vec![
                (KeyEvent::char('a', "").text("a"), "\x1b[97;;97u"),
                (
                    KeyEvent::char('a', "S").text("A").shifted('A'),
                    "\x1b[97;2;65u",
                ),
                (KeyEvent::char('a', "A").text("a"), "\x1b[97;3;97u"),
                (KeyEvent::char(' ', "").text(" "), "\x1b[32;;32u"),
                (KeyEvent::char('с', "").text("с"), "\x1b[1089;;1089u"),
                (KeyEvent::char('a', "").text("ab"), "\x1b[97;;97:98u"),
                (KeyEvent::char('a', "").text(""), "\x1b[97u"),
            ],
        );
        check(
            27,
            vec![
                (rel(KeyEvent::char('a', "").text("a")), "\x1b[97;1:3u"),
                (rep(KeyEvent::char('a', "").text("a")), "\x1b[97;1:2;97u"),
            ],
        );
        check(17, vec![(KeyEvent::char('a', "A").text("a"), "\x1b[97;3u")]);
    }

    #[test]
    fn associated_text_never_holds_controls() {
        check(
            25,
            vec![
                (KeyEvent::named(NamedKey::Enter, "").text("\r"), "\x1b[13u"),
                (KeyEvent::char('a', "").text("\u{1}"), "\x1b[97u"),
                (KeyEvent::char('a', "").text("\u{85}"), "\x1b[97u"),
            ],
        );
    }

    #[test]
    fn newline_mode_applies_to_legacy_bytes_only() {
        let mut modes = Modes::default();
        modes.set_ansi(AnsiMode::Newline, true);
        check_in(
            &modes,
            1,
            vec![(KeyEvent::named(NamedKey::Enter, ""), "\r\n")],
        );
        check_in(
            &modes,
            9,
            vec![(KeyEvent::named(NamedKey::Enter, ""), "\x1b[13u")],
        );
    }

    fn text_sent(flags: u8, text: &str) -> String {
        let mut out = Vec::new();
        encode_text(KittyFlags::from_bits_truncate(flags), text, &mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn text_without_a_key_is_a_text_event_under_flags_8_and_16() {
        assert_eq!(text_sent(25, "测试"), "\x1b[0;;27979:35797u");
        assert_eq!(text_sent(31, "é"), "\x1b[0;;233u");
    }

    #[test]
    fn text_without_a_key_is_utf8_without_both_flags() {
        for flags in [0, 1, 9, 16, 23] {
            assert_eq!(text_sent(flags, "测试\t"), "测试\t", "flags {flags}");
        }
    }

    #[test]
    fn text_events_leave_out_controls() {
        assert_eq!(text_sent(25, "a\tb"), "\x1b[0;;97:98u");
        assert_eq!(text_sent(25, "a\u{85}"), "\x1b[0;;97u");
    }

    #[test]
    fn text_events_with_nothing_left_send_nothing() {
        assert_eq!(text_sent(25, "\n"), "");
        assert_eq!(text_sent(25, ""), "");
    }
}
