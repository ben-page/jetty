//! The transition table: for every state and byte, what to do and which state comes next.
//!
//! Paul Williams' DEC parser (`vt100.net/emu/dec_ansi_parser`) with the deviations listed in
//! `docs/engineering/jetty-vt.md`. Entry actions (clearing the collected sequence) are not in the table; the
//! parser runs them when a transition enters a state.

/// Where the parser is within a sequence or string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    /// An ESC arrived inside an OSC string; `\` makes it an ST.
    OscEsc,
    /// An ESC arrived inside a DCS string; `\` makes it an ST.
    DcsEsc,
    SosPmApcString,
}

impl State {
    const ALL: [Self; 16] = [
        Self::Ground,
        Self::Escape,
        Self::EscapeIntermediate,
        Self::CsiEntry,
        Self::CsiParam,
        Self::CsiIntermediate,
        Self::CsiIgnore,
        Self::DcsEntry,
        Self::DcsParam,
        Self::DcsIntermediate,
        Self::DcsPassthrough,
        Self::DcsIgnore,
        Self::OscString,
        Self::OscEsc,
        Self::DcsEsc,
        Self::SosPmApcString,
    ];
}

/// What the parser does with a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Ignore,
    /// Run a C0 control.
    Execute,
    /// Feed the UTF-8 decoder.
    Utf8,
    /// Keep an intermediate byte.
    Collect,
    /// A decimal digit of a parameter.
    Param,
    /// `;`
    Separator,
    /// `:`
    SubSeparator,
    /// The private marker `<`, `=`, `>` or `?`.
    Marker,
    EscDispatch,
    CsiDispatch,
    /// The final byte of a DCS header.
    Hook,
    /// A byte of an OSC or DCS string.
    Put,
    /// BEL or ST: the string is complete.
    EndString,
    /// CAN or SUB: abandon the sequence, then execute the byte.
    Cancel,
    /// An ESC inside a string was not followed by `\`: abandon the string and read the byte in Escape.
    Reread,
}

impl Action {
    const ALL: [Self; 15] = [
        Self::Ignore,
        Self::Execute,
        Self::Utf8,
        Self::Collect,
        Self::Param,
        Self::Separator,
        Self::SubSeparator,
        Self::Marker,
        Self::EscDispatch,
        Self::CsiDispatch,
        Self::Hook,
        Self::Put,
        Self::EndString,
        Self::Cancel,
        Self::Reread,
    ];
}

/// An action and the next state, packed into one byte (4 bits each).
#[derive(Clone, Copy)]
pub(super) struct Transition(u8);

impl Transition {
    const fn new(action: Action, next: State) -> Self {
        Self(((action as u8) << 4) | next as u8)
    }

    pub(super) fn action(self) -> Action {
        Action::ALL[usize::from(self.0 >> 4)]
    }

    pub(super) fn next(self) -> State {
        State::ALL[usize::from(self.0 & 0x0F)]
    }
}

type Table = [[Transition; 256]; 16];

/// Indexed by `[state as usize][byte as usize]`.
pub(super) static TABLE: Table = build();

/// The transition for `byte` in `state`.
pub(super) fn lookup(state: State, byte: u8) -> Transition {
    TABLE[state as usize][usize::from(byte)]
}

const ESC: u8 = 0x1B;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1A;

/// Sets the transition for an inclusive byte range.
const fn set(t: &mut Table, state: State, bytes: (u8, u8), action: Action, next: State) {
    let mut byte = bytes.0 as usize;
    while byte <= bytes.1 as usize {
        t[state as usize][byte] = Transition::new(action, next);
        byte += 1;
    }
}

const fn build() -> Table {
    let mut table = [[Transition::new(Action::Ignore, State::Ground); 256]; 16];
    let mut state = 0;
    while state < 16 {
        let mut byte = 0;
        while byte < 256 {
            table[state][byte] = Transition::new(Action::Ignore, State::ALL[state]);
            byte += 1;
        }
        state += 1;
    }

    ground_and_escape(&mut table);
    header(&mut table, Header::CSI);
    csi_ignore(&mut table);
    header(&mut table, Header::DCS);
    strings(&mut table);
    interrupts(&mut table);
    table
}

#[rustfmt::skip]
const fn ground_and_escape(t: &mut Table) {
    use Action as A;
    use State as S;

    set(t, S::Ground, (0x00, 0x1F), A::Execute, S::Ground);
    // Printable ASCII never reaches this row: the Ground run takes it before the table is consulted.
    set(t, S::Ground, (0x20, 0x7E), A::Utf8,    S::Ground);
    set(t, S::Ground, (0x80, 0xFF), A::Utf8,    S::Ground);

    set(t, S::Escape, (0x00, 0x1F), A::Execute,     S::Escape);
    set(t, S::Escape, (0x20, 0x2F), A::Collect,     S::EscapeIntermediate);
    set(t, S::Escape, (0x30, 0x7E), A::EscDispatch, S::Ground);
    // A byte of text abandons the sequence: no dispatch, and the byte is decoded in Ground.
    set(t, S::Escape, (0x80, 0xFF), A::Utf8,        S::Ground);
    // These finals open a sequence or a string instead: P [ ] and X ^ _.
    set(t, S::Escape, (b'P', b'P'), A::Ignore, S::DcsEntry);
    set(t, S::Escape, (b'[', b'['), A::Ignore, S::CsiEntry);
    set(t, S::Escape, (b']', b']'), A::Ignore, S::OscString);
    set(t, S::Escape, (b'X', b'X'), A::Ignore, S::SosPmApcString);
    set(t, S::Escape, (b'^', b'_'), A::Ignore, S::SosPmApcString);

    set(t, S::EscapeIntermediate, (0x00, 0x1F), A::Execute,     S::EscapeIntermediate);
    set(t, S::EscapeIntermediate, (0x20, 0x2F), A::Collect,     S::EscapeIntermediate);
    set(t, S::EscapeIntermediate, (0x30, 0x7E), A::EscDispatch, S::Ground);
    set(t, S::EscapeIntermediate, (0x80, 0xFF), A::Utf8,        S::Ground);
}

/// The states of a CSI or DCS header and what its final byte does.
#[derive(Clone, Copy)]
struct Header {
    entry: State,
    param: State,
    intermediate: State,
    ignore: State,
    dispatch: (Action, State),
    /// What a byte at or above 0x80 does: a CSI abandons the sequence and the byte is text; a DCS header goes to
    /// `dcs_ignore`, which swallows the string up to its ST.
    non_ascii: (Action, State),
}

impl Header {
    const CSI: Self = Self {
        entry: State::CsiEntry,
        param: State::CsiParam,
        intermediate: State::CsiIntermediate,
        ignore: State::CsiIgnore,
        dispatch: (Action::CsiDispatch, State::Ground),
        non_ascii: (Action::Utf8, State::Ground),
    };
    const DCS: Self = Self {
        entry: State::DcsEntry,
        param: State::DcsParam,
        intermediate: State::DcsIntermediate,
        ignore: State::DcsIgnore,
        dispatch: (Action::Hook, State::DcsPassthrough),
        non_ascii: (Action::Ignore, State::DcsIgnore),
    };
}

/// CSI and DCS headers read parameters the same way. A parameter byte after an intermediate, or a marker after a
/// parameter, sends the sequence to its ignore state, which swallows it up to the final byte. A byte at or above 0x80
/// ends the header as `non_ascii` says.
#[rustfmt::skip]
const fn header(t: &mut Table, h: Header) {
    use Action as A;

    let Header { entry, param, intermediate, ignore, dispatch: (fin, after), non_ascii: (text, abandon) } = h;

    set(t, entry, (0x00, 0x1F), A::Execute,      entry);
    set(t, entry, (0x20, 0x2F), A::Collect,      intermediate);
    set(t, entry, (b'0', b'9'), A::Param,        param);
    set(t, entry, (b':', b':'), A::SubSeparator, param);
    set(t, entry, (b';', b';'), A::Separator,    param);
    set(t, entry, (0x3C, 0x3F), A::Marker,       param);
    set(t, entry, (0x40, 0x7E), fin,             after);

    set(t, param, (0x00, 0x1F), A::Execute,      param);
    set(t, param, (0x20, 0x2F), A::Collect,      intermediate);
    set(t, param, (b'0', b'9'), A::Param,        param);
    set(t, param, (b':', b':'), A::SubSeparator, param);
    set(t, param, (b';', b';'), A::Separator,    param);
    set(t, param, (0x3C, 0x3F), A::Ignore,       ignore);
    set(t, param, (0x40, 0x7E), fin,             after);

    set(t, intermediate, (0x00, 0x1F), A::Execute, intermediate);
    set(t, intermediate, (0x20, 0x2F), A::Collect, intermediate);
    set(t, intermediate, (0x30, 0x3F), A::Ignore,  ignore);
    set(t, intermediate, (0x40, 0x7E), fin,        after);

    set(t, entry,        (0x80, 0xFF), text, abandon);
    set(t, param,        (0x80, 0xFF), text, abandon);
    set(t, intermediate, (0x80, 0xFF), text, abandon);
}

/// An ignored CSI still runs C0 controls and ends at its final byte, or, like a CSI header, at a byte at or above
/// 0x80, which is text; an ignored DCS runs to its ST.
#[rustfmt::skip]
const fn csi_ignore(t: &mut Table) {
    use Action as A;
    use State as S;

    set(t, S::CsiIgnore, (0x00, 0x1F), A::Execute, S::CsiIgnore);
    set(t, S::CsiIgnore, (0x40, 0x7E), A::Ignore,  S::Ground);
    set(t, S::CsiIgnore, (0x80, 0xFF), A::Utf8,    S::Ground);
}

#[rustfmt::skip]
const fn strings(t: &mut Table) {
    use Action as A;
    use State as S;

    set(t, S::DcsPassthrough, (0x00, 0x7E), A::Put, S::DcsPassthrough);
    set(t, S::DcsPassthrough, (0x80, 0xFF), A::Put, S::DcsPassthrough);
    set(t, S::OscString, (0x20, 0xFF), A::Put,       S::OscString);
    set(t, S::OscString, (0x07, 0x07), A::EndString, S::Ground);
    set(t, S::DcsIgnore, (0x07, 0x07), A::Execute, S::DcsIgnore);
    set(t, S::SosPmApcString, (0x07, 0x07), A::Execute, S::SosPmApcString);
    after_esc(t, S::OscEsc);
    after_esc(t, S::DcsEsc);
}

/// ESC, CAN and SUB interrupt every state but the two entered by ESC inside a string.
#[rustfmt::skip]
const fn interrupts(t: &mut Table) {
    use Action as A;
    use State as S;

    let mut index = 0;
    while index < 16 {
        let state = State::ALL[index];
        if !matches!(state, S::OscEsc | S::DcsEsc) {
            let on_esc = match state {
                S::OscString => S::OscEsc,
                S::DcsPassthrough => S::DcsEsc,
                _ => S::Escape,
            };
            set(t, state, (ESC, ESC), A::Ignore, on_esc);
            set(t, state, (CAN, CAN), A::Cancel, S::Ground);
            set(t, state, (SUB, SUB), A::Cancel, S::Ground);
        }
        index += 1;
    }
}

/// The row of a state entered by ESC inside a string: `\` ends the string (ST), anything else abandons it.
#[rustfmt::skip]
const fn after_esc(t: &mut Table, state: State) {
    use Action as A;

    set(t, state, (0x00, 0xFF), A::Reread,    State::Escape);
    set(t, state, (b'\\', b'\\'), A::EndString, State::Ground);
    set(t, state, (CAN, CAN),   A::Cancel,    State::Ground);
    set(t, state, (SUB, SUB),   A::Cancel,    State::Ground);
}
