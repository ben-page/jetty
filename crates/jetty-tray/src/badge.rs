//! The tray badge: an amber disc in the lower-right corner with the count in it.

/// The disc's colour, `#e5a50a` (the Needs-you colour).
const DISC: [u8; 3] = [0xe5, 0xa5, 0x0a];
/// The digits' colour.
const INK: [u8; 3] = [0x1e, 0x1e, 0x1e];

/// 3 × 5 glyphs for `0`-`9` then `+`; each row's low three bits are its pixels, left to right from the high bit.
const GLYPHS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b010, 0b111, 0b010, 0b000],
];
const PLUS: usize = 10;

/// The largest side `badge_rgba` draws, in pixels: the tray item's pixmap cap (a test in `dbus.rs` keeps them equal).
pub(crate) const MAX_BADGE_SIDE: u32 = 128;

/// The badge for [`TrayModel::badge`](crate::TrayModel::badge): `size` × `size` RGBA pixels (4 bytes each, R G B A),
/// row by row, with the count (`9+` from ten) on a disc covering the lower-right 60%; empty for a count of 0 or a
/// side above [`MAX_BADGE_SIDE`].
pub fn badge_rgba(count: usize, size: u32) -> Vec<u8> {
    if count == 0 || size == 0 || size > MAX_BADGE_SIDE {
        return Vec::new();
    }
    let glyphs: Vec<usize> = if count > 9 {
        vec![9, PLUS]
    } else {
        vec![count]
    };
    // Work in half pixels so the geometry is integer: the disc has diameter `d` pixels and sits in the corner, so
    // its centre is at `c2 / 2` pixels.
    let d = i64::from(size) * 6 / 10;
    let c2 = 2 * i64::from(size) - d;
    // Text fits in 75% of the disc's diameter, at a whole-pixel scale.
    let cells_wide = i64::try_from(glyphs.len() * 4 - 1).unwrap_or(7);
    let scale = (d * 3 / 4 / cells_wide.max(5)).max(1);
    let left = (c2 - cells_wide * scale) / 2;
    let top = (c2 - 5 * scale) / 2;

    let mut out = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            let dx = 2 * i64::from(px) + 1 - c2;
            let dy = 2 * i64::from(py) + 1 - c2;
            if dx * dx + dy * dy > d * d {
                continue;
            }
            let ink = glyph_pixel(&glyphs, i64::from(px) - left, i64::from(py) - top, scale);
            let rgb = if ink { INK } else { DISC };
            let i = ((py * size + px) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    out
}

/// Whether the text has ink at `(x, y)`, relative to its top-left, with glyphs `scale` times larger and one scaled
/// column between them.
fn glyph_pixel(glyphs: &[usize], x: i64, y: i64, scale: i64) -> bool {
    if x < 0 || y < 0 || y >= 5 * scale {
        return false;
    }
    let (cx, row) = (x / scale, usize::try_from(y / scale).unwrap_or(0));
    let (g, col) = (usize::try_from(cx / 4).unwrap_or(usize::MAX), cx % 4);
    match glyphs.get(g).and_then(|&glyph| GLYPHS[glyph].get(row)) {
        Some(bits) if col < 3 => bits >> (2 - col) & 1 == 1,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::assert_is_empty,
        clippy::many_single_char_names,
        clippy::similar_names,
        clippy::items_after_statements
    )]
    use super::*;

    fn px(b: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [b[i], b[i + 1], b[i + 2], b[i + 3]]
    }

    #[test]
    fn a_huge_badge_side_gives_no_badge() {
        for side in [0, MAX_BADGE_SIDE + 1, 32_768, u32::MAX] {
            assert!(badge_rgba(3, side).is_empty(), "side {side}");
        }
        assert_eq!(badge_rgba(3, MAX_BADGE_SIDE).len(), 128 * 128 * 4);
    }

    #[test]
    fn zero_is_empty() {
        assert!(badge_rgba(0, 32).is_empty());
    }

    #[test]
    fn badge_has_the_right_size_and_corner_disc() {
        let b = badge_rgba(3, 32);
        assert_eq!(b.len(), 4096);
        // Left of the digit, inside the disc (centre (22.5, 22.5), diameter 19): amber, opaque.
        assert_eq!(px(&b, 32, 14, 22), [0xe5, 0xa5, 0x0a, 255]);
        // The top-left corner is outside: transparent.
        assert_eq!(px(&b, 32, 0, 0)[3], 0);
        assert_eq!(px(&b, 32, 31, 0)[3], 0);
        // Some pixels of the digit differ from the disc.
        let ink = (0..32)
            .flat_map(|y| (0..32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = px(&b, 32, x, y);
                p[3] == 255 && p[0] != 0xe5
            });
        assert!(ink.count() > 5);
    }

    #[test]
    fn digits_differ() {
        let (one, seven, twelve, ninety_nine) = (
            badge_rgba(1, 32),
            badge_rgba(7, 32),
            badge_rgba(12, 32),
            badge_rgba(99, 32),
        );
        assert_ne!(one, seven);
        assert_ne!(one, twelve);
        assert_ne!(seven, twelve);
        assert_eq!(twelve, ninety_nine, "10 and more read 9+");
        assert_eq!(badge_rgba(9, 22).len(), 22 * 22 * 4);
    }
}
