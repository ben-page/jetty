//! Mode storage: DEC private and ANSI modes, the mouse and keyboard settings, and the cursor style.
//!
//! Side effects of a mode live with the operations that own them; this module only stores the flags and keeps the
//! mouse modes' exclusivity rules.

/// A DEC private mode (`CSI ? Pm h` / `CSI ? Pm l`).
///
/// Declaration order is the order of [`DecMode::ALL`], which indexes the mode's storage bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DecMode {
    /// DECCKM, 1: application cursor keys.
    CursorKeys,
    /// DECCOLM, 3: 132 columns.
    Columns132,
    /// DECOM, 6: origin mode.
    Origin,
    /// DECAWM, 7: autowrap.
    AutoWrap,
    /// 9: X10 mouse tracking.
    MouseX10,
    /// 12: cursor blink.
    CursorBlink,
    /// DECTCEM, 25: the cursor is shown.
    ShowCursor,
    /// 47: the alternate screen.
    AltScreen47,
    /// 1000: press and release mouse tracking.
    MouseClick,
    /// 1002: button-motion mouse tracking.
    MouseDrag,
    /// 1003: any-motion mouse tracking.
    MouseMotion,
    /// 1004: focus in and out reports.
    FocusEvents,
    /// 1005: UTF-8 mouse coordinates.
    MouseUtf8,
    /// 1006: SGR mouse coordinates.
    MouseSgr,
    /// 1007: wheel keys on the alternate screen.
    AlternateScroll,
    /// 1042: urgency on bell.
    UrgencyOnBell,
    /// 1047: the alternate screen, cleared on leaving.
    AltScreen1047,
    /// 1048: save and restore the cursor.
    SaveCursor1048,
    /// 1049: 1047 and 1048 together.
    AltScreen1049,
    /// 2004: bracketed paste.
    BracketedPaste,
    /// 2026: synchronized output.
    SyncOutput,
}

impl DecMode {
    /// Every mode, in declaration order.
    pub const ALL: [DecMode; 21] = [
        Self::CursorKeys,
        Self::Columns132,
        Self::Origin,
        Self::AutoWrap,
        Self::MouseX10,
        Self::CursorBlink,
        Self::ShowCursor,
        Self::AltScreen47,
        Self::MouseClick,
        Self::MouseDrag,
        Self::MouseMotion,
        Self::FocusEvents,
        Self::MouseUtf8,
        Self::MouseSgr,
        Self::AlternateScroll,
        Self::UrgencyOnBell,
        Self::AltScreen1047,
        Self::SaveCursor1048,
        Self::AltScreen1049,
        Self::BracketedPaste,
        Self::SyncOutput,
    ];

    /// The mode with parameter number `n`, if the terminal knows it.
    #[must_use]
    pub fn from_number(n: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.number() == n)
    }

    /// The mode's parameter number.
    #[must_use]
    pub fn number(self) -> u16 {
        match self {
            Self::CursorKeys => 1,
            Self::Columns132 => 3,
            Self::Origin => 6,
            Self::AutoWrap => 7,
            Self::MouseX10 => 9,
            Self::CursorBlink => 12,
            Self::ShowCursor => 25,
            Self::AltScreen47 => 47,
            Self::MouseClick => 1000,
            Self::MouseDrag => 1002,
            Self::MouseMotion => 1003,
            Self::FocusEvents => 1004,
            Self::MouseUtf8 => 1005,
            Self::MouseSgr => 1006,
            Self::AlternateScroll => 1007,
            Self::UrgencyOnBell => 1042,
            Self::AltScreen1047 => 1047,
            Self::SaveCursor1048 => 1048,
            Self::AltScreen1049 => 1049,
            Self::BracketedPaste => 2004,
            Self::SyncOutput => 2026,
        }
    }

    /// The mouse tracking level the mode selects, for the four tracking modes.
    fn tracking(self) -> Option<MouseTracking> {
        match self {
            Self::MouseX10 => Some(MouseTracking::X10),
            Self::MouseClick => Some(MouseTracking::Click),
            Self::MouseDrag => Some(MouseTracking::Drag),
            Self::MouseMotion => Some(MouseTracking::Motion),
            _ => None,
        }
    }

    /// The mouse coordinate encoding the mode selects, for the two encoding modes.
    fn encoding(self) -> Option<MouseEncoding> {
        match self {
            Self::MouseUtf8 => Some(MouseEncoding::Utf8),
            Self::MouseSgr => Some(MouseEncoding::Sgr),
            _ => None,
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// An ANSI mode (`CSI Pm h` / `CSI Pm l`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnsiMode {
    /// IRM, 4: printing inserts instead of overwriting.
    Insert,
    /// LNM, 20: a line feed also returns the carriage.
    Newline,
}

impl AnsiMode {
    /// Every mode, in declaration order.
    pub const ALL: [AnsiMode; 2] = [Self::Insert, Self::Newline];

    /// The mode with parameter number `n`, if the terminal knows it.
    #[must_use]
    pub fn from_number(n: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.number() == n)
    }

    /// The mode's parameter number.
    #[must_use]
    pub fn number(self) -> u16 {
        match self {
            Self::Insert => 4,
            Self::Newline => 20,
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Which mouse events the program asked for. At most one level is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTracking {
    /// No mouse reports.
    #[default]
    Off,
    /// Presses only (mode 9).
    X10,
    /// Presses and releases (mode 1000).
    Click,
    /// Plus motion while a button is held (mode 1002).
    Drag,
    /// Plus all motion (mode 1003).
    Motion,
}

/// How mouse coordinates are encoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// Single bytes (X10 style).
    #[default]
    Default,
    /// UTF-8 coordinates (mode 1005).
    Utf8,
    /// SGR decimal coordinates (mode 1006).
    Sgr,
}

/// The `modifyOtherKeys` level (`CSI > 4 ; Pv m`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModifyOtherKeys {
    /// Disabled.
    #[default]
    Off,
    /// Level 1.
    Level1,
    /// Level 2.
    Level2,
}

/// The keypad mode (DECKPNM / DECKPAM).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keypad {
    /// The keypad sends digits.
    #[default]
    Numeric,
    /// The keypad sends application sequences.
    Application,
}

flags! {
    /// The kitty keyboard protocol's progressive enhancement flags.
    pub struct KittyFlags(u8) {
        /// Disambiguate escape codes.
        DISAMBIGUATE = 1,
        /// Report press, repeat and release events.
        REPORT_EVENTS = 2,
        /// Report alternate keys.
        REPORT_ALTERNATES = 4,
        /// Report every key as an escape code.
        REPORT_ALL_AS_ESCAPES = 8,
        /// Report the text a key produces.
        REPORT_TEXT = 16,
    }
}

/// How many kitty flag sets a screen's stack holds.
const KITTY_STACK_DEPTH: usize = 8;

/// The kitty keyboard flags of one screen: the current set and at most [`KITTY_STACK_DEPTH`] pushed under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KittyStack {
    current: KittyFlags,
    /// The pushed sets, oldest first; the first `len` are in use.
    saved: [KittyFlags; KITTY_STACK_DEPTH],
    len: u8,
}

impl KittyStack {
    /// The flags in effect.
    pub(crate) fn current(&self) -> KittyFlags {
        self.current
    }

    /// Replaces the flags in effect; the saved sets stay.
    pub(crate) fn set_current(&mut self, flags: KittyFlags) {
        self.current = flags;
    }

    /// Saves the current flags and makes `flags` current, dropping the oldest saved set when the stack is full.
    pub(crate) fn push(&mut self, flags: KittyFlags) {
        if usize::from(self.len) == KITTY_STACK_DEPTH {
            self.saved.copy_within(1.., 0);
            self.len -= 1;
        }
        self.saved[usize::from(self.len)] = self.current;
        self.len += 1;
        self.current = flags;
    }

    /// Restores `count` saved sets; popping an empty stack clears the flags.
    pub(crate) fn pop(&mut self, count: u16) {
        for _ in 0..count {
            if let Some(len) = self.len.checked_sub(1) {
                self.len = len;
                self.current = self.saved[usize::from(len)];
            } else {
                self.current = KittyFlags::empty();
                return;
            }
        }
    }
}

/// The cursor's shape, as a program set it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    /// The host's configured cursor.
    #[default]
    Unset,
    /// A filled block.
    Block,
    /// An underline.
    Underline,
    /// A vertical bar.
    Bar,
}

/// The cursor's shape and blink, as a program set them (`DECSCUSR`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CursorStyle {
    pub(crate) shape: CursorShape,
    pub(crate) blink: bool,
}

/// The terminal's mode flags.
///
/// The mouse modes are not flags: tracking and encoding are each one setting, and the mode numbers select or clear it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes {
    /// The non-mouse DEC modes, one bit per [`DecMode`] declaration index.
    dec: u32,
    ansi: u8,
    tracking: MouseTracking,
    encoding: MouseEncoding,
    keypad: Keypad,
    modify_other_keys: ModifyOtherKeys,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            dec: DecMode::AutoWrap.bit()
                | DecMode::ShowCursor.bit()
                | DecMode::AlternateScroll.bit(),
            ansi: 0,
            tracking: MouseTracking::Off,
            encoding: MouseEncoding::Default,
            keypad: Keypad::Numeric,
            modify_other_keys: ModifyOtherKeys::Off,
        }
    }
}

impl Modes {
    /// Whether the DEC mode is set. The mouse modes read through [`Modes::mouse_tracking`] and
    /// [`Modes::mouse_encoding`].
    #[must_use]
    pub fn dec(&self, mode: DecMode) -> bool {
        if let Some(level) = mode.tracking() {
            self.tracking == level
        } else if let Some(encoding) = mode.encoding() {
            self.encoding == encoding
        } else {
            self.dec & mode.bit() != 0
        }
    }

    /// Whether the ANSI mode is set.
    #[must_use]
    pub fn ansi(&self, mode: AnsiMode) -> bool {
        self.ansi & mode.bit() != 0
    }

    /// The keypad mode.
    #[must_use]
    pub fn keypad(&self) -> Keypad {
        self.keypad
    }

    /// The active mouse tracking level.
    #[must_use]
    pub fn mouse_tracking(&self) -> MouseTracking {
        self.tracking
    }

    /// The active mouse coordinate encoding.
    #[must_use]
    pub fn mouse_encoding(&self) -> MouseEncoding {
        self.encoding
    }

    /// The `modifyOtherKeys` level.
    #[must_use]
    pub fn modify_other_keys(&self) -> ModifyOtherKeys {
        self.modify_other_keys
    }

    /// Sets or resets a DEC mode. Setting a tracking mode selects its level and resetting any tracking mode turns
    /// tracking off; setting an encoding selects it and resetting returns to the default only if it was selected.
    pub(crate) fn set_dec(&mut self, mode: DecMode, on: bool) {
        if let Some(level) = mode.tracking() {
            self.tracking = if on { level } else { MouseTracking::Off };
        } else if let Some(encoding) = mode.encoding() {
            if on {
                self.encoding = encoding;
            } else if self.encoding == encoding {
                self.encoding = MouseEncoding::Default;
            }
        } else if on {
            self.dec |= mode.bit();
        } else {
            self.dec &= !mode.bit();
        }
    }

    /// Sets or resets an ANSI mode.
    pub(crate) fn set_ansi(&mut self, mode: AnsiMode, on: bool) {
        if on {
            self.ansi |= mode.bit();
        } else {
            self.ansi &= !mode.bit();
        }
    }

    /// Selects the keypad mode.
    pub(crate) fn set_keypad(&mut self, keypad: Keypad) {
        self.keypad = keypad;
    }

    /// Selects the `modifyOtherKeys` level.
    pub(crate) fn set_modify_other_keys(&mut self, level: ModifyOtherKeys) {
        self.modify_other_keys = level;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dec_mode_numbers_round_trip() {
        for (index, mode) in DecMode::ALL.into_iter().enumerate() {
            assert_eq!(DecMode::from_number(mode.number()), Some(mode));
            assert_eq!(mode as usize, index, "declaration order is the bit index");
        }
        let numbers = DecMode::ALL.map(DecMode::number);
        assert_eq!(
            numbers,
            [
                1, 3, 6, 7, 9, 12, 25, 47, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1042, 1047,
                1048, 1049, 2004, 2026
            ]
        );
        for unknown in [0, 2, 4, 5, 1001, 1034, 2027, 9999] {
            assert_eq!(DecMode::from_number(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn ansi_mode_numbers_round_trip() {
        assert_eq!(AnsiMode::Insert.number(), 4);
        assert_eq!(AnsiMode::Newline.number(), 20);
        for mode in AnsiMode::ALL {
            assert_eq!(AnsiMode::from_number(mode.number()), Some(mode));
        }
        assert_eq!(AnsiMode::from_number(2), None);
        assert_eq!(AnsiMode::from_number(12), None);
    }

    #[test]
    fn defaults() {
        let modes = Modes::default();
        for mode in DecMode::ALL {
            let expected = matches!(
                mode,
                DecMode::AutoWrap | DecMode::ShowCursor | DecMode::AlternateScroll
            );
            assert_eq!(modes.dec(mode), expected, "{mode:?}");
        }
        assert!(!modes.ansi(AnsiMode::Insert));
        assert!(!modes.ansi(AnsiMode::Newline));
        assert_eq!(modes.keypad(), Keypad::Numeric);
        assert_eq!(modes.mouse_tracking(), MouseTracking::Off);
        assert_eq!(modes.mouse_encoding(), MouseEncoding::Default);
        assert_eq!(modes.modify_other_keys(), ModifyOtherKeys::Off);
    }

    #[test]
    fn plain_dec_and_ansi_modes_set_and_reset_independently() {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::BracketedPaste, true);
        modes.set_dec(DecMode::AutoWrap, false);
        modes.set_ansi(AnsiMode::Newline, true);
        assert!(modes.dec(DecMode::BracketedPaste) && !modes.dec(DecMode::AutoWrap));
        assert!(modes.dec(DecMode::ShowCursor));
        assert!(modes.ansi(AnsiMode::Newline) && !modes.ansi(AnsiMode::Insert));
        modes.set_ansi(AnsiMode::Newline, false);
        assert!(!modes.ansi(AnsiMode::Newline));
    }

    #[test]
    fn mouse_tracking_is_exclusive_and_any_reset_turns_it_off() {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::MouseClick, true);
        modes.set_dec(DecMode::MouseDrag, true);
        assert_eq!(modes.mouse_tracking(), MouseTracking::Drag);
        assert!(!modes.dec(DecMode::MouseClick));
        assert!(modes.dec(DecMode::MouseDrag));
        modes.set_dec(DecMode::MouseClick, false);
        assert_eq!(modes.mouse_tracking(), MouseTracking::Off);
    }

    #[test]
    fn mouse_encoding_reset_clears_only_its_own() {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::MouseSgr, true);
        assert_eq!(modes.mouse_encoding(), MouseEncoding::Sgr);
        modes.set_dec(DecMode::MouseUtf8, false);
        assert_eq!(modes.mouse_encoding(), MouseEncoding::Sgr);
        modes.set_dec(DecMode::MouseSgr, false);
        assert_eq!(modes.mouse_encoding(), MouseEncoding::Default);
    }

    #[test]
    fn keypad_and_modify_other_keys_are_stored() {
        let mut modes = Modes::default();
        modes.set_keypad(Keypad::Application);
        modes.set_modify_other_keys(ModifyOtherKeys::Level2);
        assert_eq!(modes.keypad(), Keypad::Application);
        assert_eq!(modes.modify_other_keys(), ModifyOtherKeys::Level2);
    }

    #[test]
    fn kitty_stack_starts_empty() {
        let stack = KittyStack::default();
        assert_eq!(stack.current, KittyFlags::empty());
        assert_eq!(stack.len, 0);
    }

    #[test]
    fn a_full_stack_drops_its_oldest_set() {
        let mut stack = KittyStack::default();
        for n in 1..=9u8 {
            stack.push(KittyFlags::from_bits_truncate(n));
        }
        assert_eq!(usize::from(stack.len), KITTY_STACK_DEPTH);
        assert_eq!(stack.saved[0].bits(), 1);
        stack.pop(8);
        assert_eq!(stack.current().bits(), 1);
    }
}
