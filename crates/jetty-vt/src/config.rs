//! Terminal configuration: size, identity, which replies are sent, and optional features.

/// A terminal size in cells. Both dimensions are at least 1 by construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Size {
    cols: u16,
    rows: u16,
}

impl Size {
    /// A size of `cols` by `rows`, each clamped to at least 1.
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
        }
    }

    /// The number of columns.
    #[must_use]
    pub fn cols(self) -> u16 {
        self.cols
    }

    /// The number of rows.
    #[must_use]
    pub fn rows(self) -> u16 {
        self.rows
    }
}

/// Everything a [`Terminal`](crate::Terminal) is built from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Config {
    /// The initial size.
    pub size: Size,
    /// The most rows kept in the primary screen's history.
    pub scrollback: usize,
    /// What the terminal answers to identification queries.
    pub identity: Identity,
    /// The replies the terminal may send; a reply of any other kind is not produced.
    pub replies: ReplyKinds,
    /// Optional protocol features.
    pub features: Features,
}

impl Config {
    /// A configuration of `size` with 10,000 rows of scrollback, the default [`Identity`], the
    /// [`ReplyKinds::V1_DEFAULT`] replies and the default [`Features`].
    #[must_use]
    pub fn new(size: Size) -> Self {
        Self {
            size,
            scrollback: 10_000,
            identity: Identity::default(),
            replies: ReplyKinds::V1_DEFAULT,
            features: Features::default(),
        }
    }
}

/// How the terminal identifies itself.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Identity {
    /// The parameters of the primary device attributes reply.
    pub da1: Vec<u16>,
    /// The terminal kind in the secondary device attributes reply.
    pub da2_kind: u16,
    /// The firmware version in the secondary device attributes reply.
    pub da2_version: u32,
}

impl Default for Identity {
    fn default() -> Self {
        Self {
            da1: vec![62, 22],
            da2_kind: 1,
            da2_version: 0,
        }
    }
}

/// A kind of reply the terminal can send to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ReplyKind {
    /// Primary device attributes (`CSI c`).
    PrimaryAttributes,
    /// Secondary device attributes (`CSI > c`).
    SecondaryAttributes,
    /// The terminal's status (`DSR 5`).
    Status,
    /// The cursor position (`DSR 6`).
    CursorPosition,
    /// The state of a mode (`DECRQM`).
    ModeReport,
    /// The text area's size in cells (`CSI 18 t`).
    TextAreaSize,
    /// The kitty keyboard flags (`CSI ? u`).
    KittyKeyboard,
}

impl ReplyKind {
    /// Every kind, in declaration order.
    pub const ALL: [ReplyKind; 7] = [
        Self::PrimaryAttributes,
        Self::SecondaryAttributes,
        Self::Status,
        Self::CursorPosition,
        Self::ModeReport,
        Self::TextAreaSize,
        Self::KittyKeyboard,
    ];

    /// The kebab-case name of the kind, as the conformance case format spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::PrimaryAttributes => "primary-attributes",
            Self::SecondaryAttributes => "secondary-attributes",
            Self::Status => "status",
            Self::CursorPosition => "cursor-position",
            Self::ModeReport => "mode-report",
            Self::TextAreaSize => "text-area-size",
            Self::KittyKeyboard => "kitty-keyboard",
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// A set of [`ReplyKind`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReplyKinds(u32);

impl ReplyKinds {
    /// No replies at all.
    pub const NONE: Self = Self(0);

    /// The replies a new [`Config`] enables. Listed by kind, so a new [`ReplyKind`] is off until someone decides.
    pub const V1_DEFAULT: Self = Self::NONE
        .with(ReplyKind::PrimaryAttributes)
        .with(ReplyKind::SecondaryAttributes)
        .with(ReplyKind::Status)
        .with(ReplyKind::CursorPosition)
        .with(ReplyKind::ModeReport)
        .with(ReplyKind::TextAreaSize)
        .with(ReplyKind::KittyKeyboard);

    /// Whether `kind` is in the set.
    #[must_use]
    pub fn contains(self, kind: ReplyKind) -> bool {
        self.0 & kind.bit() != 0
    }

    /// The set with `kind` added.
    #[must_use]
    pub const fn with(self, kind: ReplyKind) -> Self {
        Self(self.0 | kind.bit())
    }

    /// The set with `kind` removed.
    #[must_use]
    pub fn without(self, kind: ReplyKind) -> Self {
        Self(self.0 & !kind.bit())
    }
}

/// Optional protocol features.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Features {
    /// Whether the kitty keyboard protocol is available to programs.
    pub kitty_keyboard: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            kitty_keyboard: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_clamps_to_one() {
        let clamped = Size::new(0, 0);
        assert_eq!((clamped.cols(), clamped.rows()), (1, 1));
        let normal = Size::new(80, 24);
        assert_eq!((normal.cols(), normal.rows()), (80, 24));
    }

    #[test]
    fn config_new_has_the_documented_defaults() {
        let config = Config::new(Size::new(80, 24));
        assert_eq!(config.scrollback, 10_000);
        assert_eq!(config.identity.da1, [62, 22]);
        assert!(config.replies.contains(ReplyKind::Status));
        assert_eq!(config.replies, ReplyKinds::V1_DEFAULT);
        assert!(config.features.kitty_keyboard);
    }

    #[test]
    fn reply_kinds_with_and_without() {
        let only_status = ReplyKinds::NONE.with(ReplyKind::Status);
        for kind in ReplyKind::ALL {
            assert_eq!(only_status.contains(kind), kind == ReplyKind::Status);
        }
        assert!(
            !ReplyKinds::V1_DEFAULT
                .without(ReplyKind::Status)
                .contains(ReplyKind::Status)
        );
        assert!(
            ReplyKind::ALL
                .iter()
                .all(|kind| ReplyKinds::V1_DEFAULT.contains(*kind)),
            "V1_DEFAULT is every kind there is today; a new kind needs a decision and a line here"
        );
        assert_eq!(ReplyKinds::V1_DEFAULT.0, (1 << ReplyKind::ALL.len()) - 1);
    }

    #[test]
    fn reply_kind_names_are_kebab_case() {
        assert_eq!(
            ReplyKind::ALL.map(ReplyKind::name),
            [
                "primary-attributes",
                "secondary-attributes",
                "status",
                "cursor-position",
                "mode-report",
                "text-area-size",
                "kitty-keyboard",
            ]
        );
    }
}
