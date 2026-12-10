//! The family names in a Pango font description (`"DejaVu Sans Mono Bold 10.5"`), the form GNOME's settings and
//! the settings portal give fonts in.
//!
//! The grammar and word lists are Pango's own, from `pango_font_description_from_string` in `pango/fonts.c`
//! (GNOME/pango at 171e1c3e, 2026-10-28): `[FAMILY-LIST] [STYLE-OPTIONS] [SIZE] [VARIATIONS] [FEATURES]`, read
//! from the end. A trailing `#features` and `@variations` word, then a size (a number, optionally followed by `px`),
//! then style words (`style_map`, `variant_map`, `weight_map`, `width_map`, `gravity_map`, `color_map` and
//! `Normal`, matched as `field_matches` does) come off; the rest is a comma-separated family list. Pango drops
//! every trailing style word; [`families`] keeps the name with them too, first, because a family's own name may
//! end in one ("Iosevka Term Light" is not Pango's "Iosevka Term" in light weight when only the former is
//! installed). One divergence: Pango also ends a word at a comma, so it reads "Hack Bold,10" as Hack in bold at
//! 10 points, where [`families`] splits words at whitespace only and offers "Hack Bold" and "10" (GNOME, gsettings
//! and Plasma's portal backend write "Name Size" with spaces).

/// Pango's style words, every table's non-empty entries in table order. A hyphen in an entry may be left out of
/// the word, and case does not matter (`field_matches`).
const STYLE_WORDS: [&str; 47] = [
    // style_map
    "Roman",
    "Oblique",
    "Italic",
    // variant_map
    "Small-Caps",
    "All-Small-Caps",
    "Petite-Caps",
    "All-Petite-Caps",
    "Unicase",
    "Title-Caps",
    // weight_map
    "Thin",
    "Ultra-Light",
    "Extra-Light",
    "Light",
    "Semi-Light",
    "Demi-Light",
    "Book",
    "Regular",
    "Medium",
    "Semi-Bold",
    "Demi-Bold",
    "Bold",
    "Ultra-Bold",
    "Extra-Bold",
    "Heavy",
    "Black",
    "Ultra-Heavy",
    "Extra-Heavy",
    "Ultra-Black",
    "Extra-Black",
    // width_map
    "Ultra-Condensed",
    "Extra-Condensed",
    "Condensed",
    "Semi-Condensed",
    "Semi-Expanded",
    "Expanded",
    "Extra-Expanded",
    "Ultra-Expanded",
    // gravity_map
    "Not-Rotated",
    "South",
    "Upside-Down",
    "North",
    "Rotated-Left",
    "East",
    "Rotated-Right",
    "West",
    // color_map
    "With-Color",
    "Without-Color",
];

/// The word that resets every field (`find_field_any`).
const NORMAL: &str = "Normal";

/// The field names a style word may carry as a prefix (`weight=bold`, `weight=700`), as `find_field_any` asks.
const FIELD_NAMES: [&str; 6] = ["weight", "style", "width", "variant", "gravity", "color"];

/// The longest description read, in bytes; a longer one is no answer. A family name longer than a `font.family`
/// may be (128 bytes) names no font Jetty can use, and the bound keeps the work [`families`] does on a string a
/// bus peer controls small.
const MAX_DESCRIPTION: usize = 256;

/// The most trailing style words [`families`] takes off: one per field Pango reads (weight, style, width,
/// variant, gravity, colour).
const MAX_STYLE_WORDS: usize = 6;

/// The largest size Pango accepts (`parse_size`).
const MAX_SIZE: f64 = 1_000_000.0;

/// The family names `description` gives, in the order to try them: the family with its trailing style words, then
/// with one fewer at a time (at most [`MAX_STYLE_WORDS`] fewer), down to the family Pango would read. Each
/// comma-separated family of a list is its own name. Whitespace is collapsed, and the generic "Monospace" (any case)
/// is left out, as it names no font. Empty when no family is left (an empty description, a size alone,
/// "Monospace 11") or when `description` is longer than [`MAX_DESCRIPTION`] bytes.
pub(super) fn families(description: &str) -> Vec<String> {
    if description.len() > MAX_DESCRIPTION {
        return Vec::new();
    }
    let mut words: Vec<&str> = description.split_ascii_whitespace().collect();
    // A `#features` word and a `@variations` word, in either order.
    for _ in 0..2 {
        if words.last().is_some_and(|w| w.starts_with(['#', '@'])) {
            words.pop();
        }
    }
    if words.last().is_some_and(|w| is_size(w)) {
        words.pop();
    }
    let style_words = words
        .iter()
        .rev()
        .take(MAX_STYLE_WORDS)
        .take_while(|w| is_style_word(w))
        .count();

    let mut out: Vec<String> = Vec::new();
    for dropped in 0..=style_words {
        let name = words[..words.len() - dropped].join(" ");
        for family in name.split(',').map(str::trim) {
            let usable = !family.is_empty() && !family.eq_ignore_ascii_case("monospace");
            if usable && !out.iter().any(|f| f == family) {
                out.push(family.to_owned());
            }
        }
    }
    out
}

/// Whether `word` is a size: a number from 0 to [`MAX_SIZE`], optionally followed by `px` (`parse_size`).
fn is_size(word: &str) -> bool {
    let number = word.strip_suffix("px").unwrap_or(word);
    number
        .parse::<f64>()
        .is_ok_and(|size| (0.0..=MAX_SIZE).contains(&size))
}

/// Whether `word` is one of Pango's style words: `Normal`, an entry of [`STYLE_WORDS`], or a field name, `=` and
/// an entry or a non-negative integer (`find_field_any`).
fn is_style_word(word: &str) -> bool {
    if field_matches(NORMAL, word) || STYLE_WORDS.iter().any(|e| field_matches(e, word)) {
        return true;
    }
    word.split_once('=').is_some_and(|(field, value)| {
        FIELD_NAMES.contains(&field)
            && (STYLE_WORDS.iter().any(|e| field_matches(e, value)) || value.parse::<u32>().is_ok())
    })
}

/// Pango's `field_matches`: `word` spells `entry` ignoring ASCII case, and a hyphen of `entry` may be left out.
fn field_matches(entry: &str, word: &str) -> bool {
    let mut entry = entry.bytes();
    for w in word.bytes() {
        loop {
            match entry.next() {
                Some(e) if e.eq_ignore_ascii_case(&w) => break,
                Some(b'-') => {}
                _ => return false,
            }
        }
    }
    !word.is_empty() && entry.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No family: no answer.
    const NONE: [&str; 0] = [];

    #[test]
    fn the_size_comes_off_and_spaces_collapse() {
        assert_eq!(families("Hack  10"), ["Hack"]);
        assert_eq!(families("  Source   Code Pro 11 "), ["Source Code Pro"]);
        assert_eq!(families("Adwaita Mono 11"), ["Adwaita Mono"]);
    }

    #[test]
    fn a_decimal_or_pixel_size_comes_off() {
        assert_eq!(families("Fira Code 10.5"), ["Fira Code"]);
        assert_eq!(families("Fira Code 13px"), ["Fira Code"]);
        assert_eq!(families("Fira Code 12.5px"), ["Fira Code"]);
    }

    #[test]
    fn a_family_without_a_size_is_whole() {
        assert_eq!(families("JetBrains Mono"), ["JetBrains Mono"]);
    }

    #[test]
    fn the_full_name_comes_first_then_without_style_words() {
        assert_eq!(
            families("Source Code Pro Medium 11"),
            ["Source Code Pro Medium", "Source Code Pro"]
        );
        assert_eq!(
            families("DejaVu Sans Mono Bold 10.5"),
            ["DejaVu Sans Mono Bold", "DejaVu Sans Mono"]
        );
    }

    #[test]
    fn style_words_come_off_one_at_a_time() {
        assert_eq!(
            families("Iosevka Semi-Bold Condensed Italic 12"),
            [
                "Iosevka Semi-Bold Condensed Italic",
                "Iosevka Semi-Bold Condensed",
                "Iosevka Semi-Bold",
                "Iosevka",
            ]
        );
    }

    #[test]
    fn style_words_match_as_pango_matches_them() {
        // Any case, and a hyphen of the entry may be left out; Pango's `weight=` forms too.
        for word in [
            "bold",
            "BOLD",
            "SemiBold",
            "semi-bold",
            "ExtraLight",
            "Normal",
            "Oblique",
            "Book",
            "small-caps",
            "weight=bold",
            "weight=700",
            "style=italic",
        ] {
            assert!(is_style_word(word), "{word}");
        }
        for word in [
            "Mono", "Sans", "Code", "Bolder", "Semi", "Semi-", "-Bold", "700", "weight=",
            "size=10", "",
        ] {
            assert!(!is_style_word(word), "{word}");
        }
    }

    #[test]
    fn the_word_list_is_pangos() {
        for word in [
            "Italic",
            "Bold",
            "Light",
            "Medium",
            "Semi-Bold",
            "Condensed",
            "Oblique",
        ] {
            assert!(STYLE_WORDS.contains(&word), "{word}");
        }
    }

    #[test]
    fn monospace_is_no_answer() {
        assert_eq!(families("Monospace 11"), NONE);
        assert_eq!(families("monospace"), NONE);
        assert!(
            families("MONOSPACE Bold 10")
                .iter()
                .all(|f| !f.eq_ignore_ascii_case("monospace"))
        );
    }

    #[test]
    fn an_empty_description_or_a_size_alone_is_no_answer() {
        for d in ["", "   ", "10", "10.5", "12px"] {
            assert_eq!(families(d), NONE, "{d:?}");
        }
    }

    #[test]
    fn style_words_alone_name_no_plain_family() {
        // Pango would read no family at all; the full words are tried as a name, and nothing shorter.
        assert_eq!(families("Bold 10"), ["Bold"]);
    }

    #[test]
    fn features_and_variations_come_off() {
        assert_eq!(
            families("Cantarell Light 15 @wght=200"),
            ["Cantarell Light", "Cantarell"]
        );
        assert_eq!(families("Fira Code 11 #ss01 @wght=450"), ["Fira Code"]);
    }

    #[test]
    fn each_family_of_a_list_is_tried_in_order() {
        assert_eq!(
            families("Hack, Monospace, DejaVu Sans Mono Bold 10"),
            ["Hack", "DejaVu Sans Mono Bold", "DejaVu Sans Mono"]
        );
    }

    #[test]
    fn a_description_past_the_cap_is_no_answer() {
        // A bus peer controls the string: about 1 MiB of style words, the decoder's largest message.
        let hostile = format!("Hack{} 10", " Bold".repeat(200_000));
        assert_eq!(families(&hostile), NONE);
        let long = "a".repeat(MAX_DESCRIPTION + 1);
        assert_eq!(families(&long), NONE);
        let longest = "a".repeat(MAX_DESCRIPTION);
        assert_eq!(families(&longest), [longest.as_str()]);
    }

    #[test]
    fn at_most_six_style_words_come_off() {
        // One word per Pango field at most: weight, style, width, variant, gravity, colour.
        let got = families("Foo Thin Light Book Medium Bold Heavy Black 10");
        assert_eq!(
            got,
            [
                "Foo Thin Light Book Medium Bold Heavy Black",
                "Foo Thin Light Book Medium Bold Heavy",
                "Foo Thin Light Book Medium Bold",
                "Foo Thin Light Book Medium",
                "Foo Thin Light Book",
                "Foo Thin Light",
                "Foo Thin",
            ]
        );
    }

    #[test]
    fn a_size_out_of_pangos_range_is_part_of_the_name() {
        assert_eq!(families("Font 2000000"), ["Font 2000000"]);
        assert_eq!(families("Font -3"), ["Font -3"]);
    }
}
