//! Jetty's policy for one engine: what it answers, and which replies it may send.

use jetty_vt::{Config, Identity, ReplyKind, ReplyKinds, Size};

/// The engine configuration for a terminal of `cols` x `rows` keeping `scrollback` history rows.
///
/// Without a client-side kitty encoder (`kitty_keyboard` false) the engine neither tracks the
/// protocol's flags nor answers `CSI ? u`, so a program probing for it sees a terminal without it.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into TermState in Task 4")
)]
#[must_use]
pub(crate) fn engine_config(
    cols: u16,
    rows: u16,
    scrollback: usize,
    kitty_keyboard: bool,
) -> Config {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = scrollback;
    config.identity = Identity::default();
    config.replies = if kitty_keyboard {
        ReplyKinds::V1_DEFAULT
    } else {
        ReplyKinds::V1_DEFAULT.without(ReplyKind::KittyKeyboard)
    };
    config.features.kitty_keyboard = kitty_keyboard;
    config
}

#[cfg(test)]
mod tests {
    use jetty_vt::{ReplyKind, ReplyKinds};

    use super::engine_config;

    #[test]
    fn engine_config_is_jettys_policy() {
        let c = engine_config(80, 24, 100, false);
        assert_eq!((c.size.cols(), c.size.rows(), c.scrollback), (80, 24, 100));
        assert_eq!(c.identity.da1, vec![62, 22]);
        assert_eq!(
            c.replies,
            ReplyKinds::V1_DEFAULT.without(ReplyKind::KittyKeyboard)
        );
        assert!(!c.features.kitty_keyboard);
        let k = engine_config(80, 24, 100, true);
        assert_eq!(k.replies, ReplyKinds::V1_DEFAULT);
        assert!(k.features.kitty_keyboard);
    }
}
