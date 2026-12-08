//! modifyOtherKeys and the kitty keyboard flag stack.

use jetty_vt::{Config, ModifyOtherKeys, ReplyKind, ReplyKinds, Size, Terminal};

use crate::support::{feed, reply, terminal, terminal_with};

fn level(input: &str) -> ModifyOtherKeys {
    let mut t = terminal(10, 1);
    feed(&mut t, input.as_bytes());
    t.modes().modify_other_keys()
}

fn k(t: &Terminal) -> u8 {
    t.kitty_flags().bits()
}

fn kitty(input: &str) -> u8 {
    let mut t = terminal(10, 1);
    feed(&mut t, input.as_bytes());
    k(&t)
}

#[test]
fn modify_other_keys_levels() {
    assert_eq!(level("\x1b[>4;1m"), ModifyOtherKeys::Level1);
    assert_eq!(level("\x1b[>4;2m"), ModifyOtherKeys::Level2);
    assert_eq!(level("\x1b[>4;2m\x1b[>4;0m"), ModifyOtherKeys::Off);
    assert_eq!(level("\x1b[>4;2m\x1b[>4m"), ModifyOtherKeys::Off);
    assert_eq!(level("\x1b[>4;2m\x1b[>m"), ModifyOtherKeys::Off);
}

#[test]
fn modify_other_keys_ignores_other_resources_and_level_3() {
    assert_eq!(
        level("\x1b[>4;2m\x1b[>1;0m\x1b[>2m\x1b[>4;3m"),
        ModifyOtherKeys::Level2
    );
}

#[test]
fn kitty_set_modes() {
    assert_eq!(kitty("\x1b[=5u"), 5);
    assert_eq!(kitty("\x1b[=5u\x1b[=2;2u"), 7);
    assert_eq!(kitty("\x1b[=7u\x1b[=1;3u"), 6);
    assert_eq!(kitty("\x1b[=5u\x1b[=8;1u"), 8);
    assert_eq!(kitty("\x1b[=5u\x1b[=u"), 0);
}

#[test]
fn kitty_set_ignores_unknown_modes_and_masks_flags() {
    assert_eq!(kitty("\x1b[=5u\x1b[=1;4u"), 5);
    assert_eq!(kitty("\x1b[=255u"), 31);
    assert_eq!(kitty("\x1b[=65535u"), 31);
}

#[test]
fn kitty_push_pop_and_query() {
    let mut t = terminal(10, 1);
    let events = feed(
        &mut t,
        b"\x1b[?u\x1b[>1u\x1b[>3u\x1b[?u\x1b[<u\x1b[?u\x1b[<u\x1b[?u",
    );
    assert_eq!(
        events,
        [
            reply("\x1b[?0u"),
            reply("\x1b[?3u"),
            reply("\x1b[?1u"),
            reply("\x1b[?0u")
        ]
    );
}

#[test]
fn kitty_pop_past_the_bottom_resets() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b[=7u\x1b[>1u");
    assert_eq!(k(&t), 1);
    feed(&mut t, b"\x1b[<5u");
    assert_eq!(k(&t), 0);
}

#[test]
fn kitty_pop_zero_pops_one() {
    assert_eq!(kitty("\x1b[>1u\x1b[>2u\x1b[<0u"), 1);
}

#[test]
fn kitty_push_beyond_the_depth_drops_the_oldest() {
    let mut t = terminal(10, 1);
    for n in 1..=10 {
        feed(&mut t, format!("\x1b[>{n}u").as_bytes());
    }
    feed(&mut t, b"\x1b[<8u");
    assert_eq!(k(&t), 2);
    feed(&mut t, b"\x1b[<u");
    assert_eq!(k(&t), 0);
}

#[test]
fn kitty_push_ten_thousand_times_is_bounded() {
    let mut t = terminal(10, 1);
    feed(&mut t, "\x1b[>31u".repeat(10_000).as_bytes());
    assert_eq!(k(&t), 31);
    feed(&mut t, b"\x1b[<65535u");
    assert_eq!(k(&t), 0);
}

#[test]
fn pop_on_an_empty_stack_does_nothing() {
    assert_eq!(kitty("\x1b[<u\x1b[<3u"), 0);
}

#[test]
fn kitty_disabled_ignores_the_protocol() {
    let mut config = Config::new(Size::new(10, 1));
    config.features.kitty_keyboard = false;
    let mut t = terminal_with(config);
    let events = feed(&mut t, b"\x1b[>1u\x1b[=3u\x1b[?u");
    assert_eq!(events, []);
    assert_eq!(k(&t), 0);
}

#[test]
fn kitty_query_reply_respects_the_policy() {
    let mut config = Config::new(Size::new(10, 1));
    config.replies = ReplyKinds::V1_DEFAULT.without(ReplyKind::KittyKeyboard);
    let mut t = terminal_with(config);
    let events = feed(&mut t, b"\x1b[=3u\x1b[?u");
    assert_eq!(events, []);
    assert_eq!(k(&t), 3);
}
