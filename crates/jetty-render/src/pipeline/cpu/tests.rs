use super::*;
use crate::atlas::{TEST_FAMILY, test_atlas};
use jetty_config::Rgb;

#[test]
fn a_setter_bumps_the_epoch_only_on_a_change() {
    // The atlas is the bundled test font's: no system font, no device.
    let mut s = CpuState::new(test_atlas(TEST_FAMILY), false, &ColorScheme::default());
    let mut want = s.settings_epoch;
    let mut check = |s: &CpuState, bumped: bool, what: &str| {
        want += u64::from(bumped);
        assert_eq!(s.settings_epoch, want, "{what}");
    };

    s.set_colors(&ColorScheme::default());
    check(&s, false, "the same colours");
    let mut other = ColorScheme::default();
    other.background = Rgb(1, 2, 3);
    s.set_colors(&other);
    check(&s, true, "new colours");
    s.set_colors(&other);
    check(&s, false, "the new colours twice");

    s.set_cursor_style(CursorStyle::Block);
    check(&s, false, "the default cursor style");
    s.set_cursor_style(CursorStyle::Beam);
    check(&s, true, "a new cursor style");
    s.set_cursor_style(CursorStyle::Beam);
    check(&s, false, "the new cursor style twice");

    s.set_opacity(1.0);
    check(&s, false, "the default opacity");
    s.set_opacity(f32::NAN);
    check(&s, false, "NaN reads as fully opaque, the current value");
    s.set_opacity(0.5);
    check(&s, true, "a new opacity");
    s.set_opacity(0.5);
    check(&s, false, "the new opacity twice");
    s.set_opacity(f32::NAN);
    check(&s, true, "NaN from 0.5 is a change to 1.0");
    s.set_opacity(2.0);
    check(&s, false, "2.0 clamps to the current 1.0");

    s.set_ligatures(false);
    check(&s, false, "ligatures already off");
    s.set_ligatures(true);
    check(&s, true, "ligatures on");
    s.set_ligatures(true);
    check(&s, false, "ligatures on twice");

    // Font setters bump the atlas's epoch, not this one; the combined epoch sees both.
    let combined = s.epoch();
    s.set_emoji_font("Noto Color Emoji");
    assert_eq!(s.epoch(), combined, "the same emoji font");
    s.set_emoji_font("Another Emoji");
    check(&s, false, "a font change is the atlas's");
    assert!(
        s.epoch() > combined,
        "a new emoji font is seen by renderers"
    );
}
