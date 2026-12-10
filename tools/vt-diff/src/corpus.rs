//! Byte streams fed to both engines: targeted cases, the Plan B bench payloads, and random
//! escape-sequence streams.

/// One input to a terminal.
#[derive(Clone, Debug)]
pub enum Step {
    /// Bytes from the program.
    Bytes(Vec<u8>),
    /// The window resizes to this many columns and rows.
    Resize(usize, usize),
}

/// A named sequence of steps on a grid of a given size.
#[derive(Clone, Debug)]
pub struct Case {
    /// The case's name, the key in `tools/vt-reference/verdicts.toml`.
    pub name: String,
    /// Initial columns.
    pub cols: usize,
    /// Initial rows.
    pub rows: usize,
    /// What to feed, in order.
    pub steps: Vec<Step>,
}

impl Case {
    /// A case that feeds one byte string.
    pub fn bytes(name: impl Into<String>, cols: usize, rows: usize, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            cols,
            rows,
            steps: vec![Step::Bytes(bytes)],
        }
    }
}

fn c(name: &str, cols: usize, rows: usize, s: &str) -> Case {
    Case::bytes(name, cols, rows, s.as_bytes().to_vec())
}

/// The built-in differential corpus, in a fixed order.
#[allow(clippy::too_many_lines)] // a table of cases
pub fn builtin() -> Vec<Case> {
    let mut v = vec![
        c(
            "plain_wrap",
            10,
            4,
            "abcdefghijklmnopqrstuvwxyz0123456789\r\nnext",
        ),
        c("lf_without_cr", 10, 4, "ab\ncd\nef"),
        c(
            "scroll_region",
            10,
            6,
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[2;4r\x1b[4;1Hx\ny\nz\x1b[2;1H\x1bMup\x1b[r",
        ),
        c(
            "insert_delete_chars",
            12,
            3,
            "abcdefghij\x1b[1;3H\x1b[2@XY\x1b[1;8H\x1b[3P\x1b[2;1Hhello world\x1b[2;3H\x1b[4X",
        ),
        c(
            "insert_delete_lines",
            8,
            6,
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3;1H\x1b[2L\x1b[5;1H\x1b[1M",
        ),
        c(
            "erase_display",
            8,
            5,
            "aaaaaaaa\r\nbbbbbbbb\r\ncccccccc\r\ndddddddd\x1b[2;4H\x1b[0J\x1b[1;4H\x1b[1K\x1b[3;1H\x1b[1J",
        ),
        c(
            "erase_line",
            10,
            3,
            "0123456789\x1b[1;5H\x1b[0K\r\n0123456789\x1b[2;5H\x1b[1K\r\n0123456789\x1b[3;5H\x1b[2K",
        ),
        c(
            "erase_saved_lines",
            6,
            3,
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3J",
        ),
        c(
            "alt_screen",
            10,
            4,
            "main\r\nscreen\x1b[?1049halt\x1b[2;2Hmore\x1b[?1049lback",
        ),
        c(
            "tabs",
            30,
            3,
            "a\tb\tc\x1b[3g\x1b[1;5H\x1bH\r\tX\x1b[2;1H\x1b[2Iy\x1b[Zz",
        ),
        c(
            "origin_mode",
            10,
            6,
            "\x1b[2;4r\x1b[?6h\x1b[1;1Ho\x1b[10;1Hb\x1b[?6l\x1b[r",
        ),
        c(
            "save_restore",
            10,
            4,
            "\x1b[2;3H\x1b[1;31m\x1b7\x1b[0m\x1b[4;8Hx\x1b8y\x1b[s\x1b[1;1Hz\x1b[uw",
        ),
        c("decaln", 6, 3, "\x1b#8"),
        c("insert_mode", 10, 2, "abcdef\x1b[1;2H\x1b[4hXY\x1b[4l"),
        c(
            "autowrap_off",
            6,
            3,
            "\x1b[?7labcdefghij\x1b[?7h\r\nabcdefghij",
        ),
        c("repeat_char", 10, 2, "x\x1b[5b"),
        c(
            "cursor_motion",
            10,
            5,
            "\x1b[3;3Ha\x1b[2Ab\x1b[3Bc\x1b[4Dd\x1b[9Ce\x1b[Ff\x1b[2Eg\x1b[5Gh\x1b[2di",
        ),
        c(
            "backspace_edges",
            6,
            2,
            "\x08\x08ab\x08\x08\x08c\x1b[1;6Hz\x08y",
        ),
        c(
            "reverse_index_top",
            6,
            3,
            "a\r\nb\r\nc\x1b[1;1H\x1bM\x1bMtop",
        ),
        c("next_line_index", 6, 3, "a\x1bEb\x1bDc"),
        // Colors and attributes.
        c(
            "sgr_basic",
            40,
            2,
            "\x1b[1mb\x1b[2md\x1b[3mi\x1b[4mu\x1b[5mk\x1b[7mr\x1b[8mh\x1b[9ms\x1b[0mn\x1b[21mD\x1b[22;23;24;27;28;29mx",
        ),
        c(
            "sgr_colors",
            40,
            2,
            "\x1b[31mr\x1b[92mg\x1b[44mb\x1b[38;5;200mi\x1b[48;5;17mj\x1b[38;2;10;20;30mt\x1b[48;2;1;2;3mu\x1b[39;49md",
        ),
        c(
            "sgr_colon_forms",
            40,
            2,
            "\x1b[38:2::10:20:30ma\x1b[38:5:99mb\x1b[4:3mc\x1b[4:0md\x1b[58:2::1:2:3me\x1b[59mf",
        ),
        c(
            "erase_uses_bg",
            10,
            3,
            "\x1b[44m\x1b[2J\x1b[2;3H\x1b[41m\x1b[K\x1b[0m",
        ),
        // Unicode.
        c("wide_cjk", 10, 3, "中文字符测试abc"),
        c("wide_at_edge", 5, 3, "abcd中文"),
        c("overwrite_wide_half", 10, 2, "中文\x1b[1;2Hx"),
        c("emoji", 10, 2, "a😀b"),
        c("combining", 10, 2, "e\u{301}a\u{308}\u{323}x"),
        c("zwj_family", 12, 2, "👨\u{200d}👩\u{200d}👧!"),
        c("vs16", 10, 2, "\u{2764}\u{fe0f}x\u{263a}\u{fe0f}y"),
        c(
            "zwj_family_mode2027",
            12,
            2,
            "\x1b[?2027h👨\u{200d}👩\u{200d}👧!",
        ),
        // Origin mode: setting or resetting it homes the cursor (VT100); xterm and Alacritty on set.
        c("origin_mode_set_homes_cursor", 20, 5, "abc\x1b[?6h"),
        c(
            "origin_mode_region_set_reset",
            10,
            6,
            "\x1b[2;4r\x1b[1;1Habc\x1b[?6hX\x1b[3;3Hy\x1b[?6lZ\x1b[r",
        ),
        // Blank lines take only the current background (xterm's background color erase).
        c("blank_line_delete_inverse", 20, 5, "\x1b[7m\x1b[M\x1b[0m"),
        c(
            "blank_line_erase_display_inverse",
            20,
            5,
            "\x1b[7m\x1b[2J\x1b[0m",
        ),
        c(
            "blank_line_scroll_underline",
            10,
            4,
            "\x1b[4m1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[0m",
        ),
        c(
            "blank_line_region_scroll_bce",
            10,
            6,
            "x\x1b[2;4r\x1b[48;2;1;2;3m\x1b[2;1H\x1b[1T\x1b[4;1H\n\x1b[0m\x1b[r",
        ),
        // Harness check: a rio-vt background-only cell keeps its blue channel where other cells
        // keep an extras id, so a blue of 1 must not read as extras slot 1 (the combining mark).
        c(
            "bg_only_cells_beside_combining_mark",
            10,
            2,
            "\x1b[48;2;0;0;1m\x1b[2Je\u{301}\x1b[0m",
        ),
        // Fuzz difference classes (issue #110), one minimal case each.
        // Writing over the right half of a wide char blanks its left half; xterm keeps that
        // cell's colors and Ghostty gives it the current background (both blue here).
        c(
            "overwrite_wide_right_half_bce",
            10,
            2,
            "\x1b[44m中\x1b[1;2Hx\x1b[0m",
        ),
        // Insert mode pushes 😀 past the right margin and rotates its head to the cursor;
        // overwriting that stray head unmarks the next cell, here the head of 中.
        c(
            "insert_mode_wide_past_margin",
            4,
            1,
            "中😀\x1b[1;1H\x1b[4hxy\x1b[4l",
        ),
        // Erasing from the right half of a wide char erases the whole char.
        c("erase_line_from_wide_right_half", 6, 2, "中\x1b[1;2H\x1b[K"),
        // A variation selector with no character before it on the row.
        c("vs16_at_column_zero", 10, 2, "❤\x1b[1;1H\u{fe0f}"),
    ];

    // Reflow on resize.
    let long = "The quick brown fox jumps over the lazy dog 0123456789 ".repeat(3);
    v.push(Case {
        name: "reflow_narrow_then_wide".into(),
        cols: 30,
        rows: 6,
        steps: vec![
            Step::Bytes(format!("{long}\r\nshort\r\n{long}").into_bytes()),
            Step::Resize(17, 6),
            Step::Resize(41, 6),
        ],
    });
    v.push(Case {
        name: "reflow_wide_chars".into(),
        cols: 11,
        rows: 4,
        steps: vec![
            Step::Bytes("中文字符测试中文字符测试".as_bytes().to_vec()),
            Step::Resize(7, 4),
            Step::Resize(13, 4),
        ],
    });
    v.push(Case {
        name: "resize_rows_with_history".into(),
        cols: 10,
        rows: 5,
        steps: vec![
            Step::Bytes(
                (1..=20)
                    .fold(String::new(), |s, i| s + &format!("line{i}\r\n"))
                    .into_bytes(),
            ),
            Step::Resize(10, 3),
            Step::Resize(10, 8),
        ],
    });
    // Rows erased with a background color, then a narrower window: rio-vt's no-reflow fast path
    // drops the colored cells that its full reflow path would wrap.
    v.push(Case {
        name: "resize_narrow_bce_erased_rows".into(),
        cols: 6,
        rows: 2,
        steps: vec![
            Step::Bytes(b"\x1b[44m\x1b[2J\x1b[0m".to_vec()),
            Step::Resize(3, 2),
        ],
    });
    v.push(Case {
        name: "resize_cursor_mid_screen".into(),
        cols: 10,
        rows: 6,
        steps: vec![
            Step::Bytes(b"1\r\n2\r\n3\x1b[2;1H".to_vec()),
            Step::Resize(10, 2),
            Step::Resize(10, 6),
        ],
    });

    // More distinct styles than a u16 style id can name, all kept in scrollback.
    let mut many = Vec::new();
    for i in 0..70_000u32 {
        many.extend_from_slice(
            format!(
                "\x1b[38;2;{};{};{}mx",
                i & 0xff,
                (i >> 8) & 0xff,
                (i >> 16) & 0xff
            )
            .as_bytes(),
        );
        if i % 100 == 99 {
            many.extend_from_slice(b"\r\n");
        }
    }
    v.push(Case::bytes("styles_over_65536", 100, 10, many));

    for (name, p) in bench_payloads(103, 28) {
        v.push(Case::bytes(
            format!("bench_{name}"),
            103,
            28,
            p[..p.len().min(256 * 1024)].to_vec(),
        ));
    }
    v
}

#[allow(clippy::cast_possible_truncation)] // `% 26` fits u8
/// The Plan B parse payloads (crates/jetty-term/benches/pipeline.rs), about 1 MiB each.
pub fn bench_payloads(cols: usize, rows: usize) -> Vec<(&'static str, Vec<u8>)> {
    const N: usize = 1 << 20;
    let mut scrolling = Vec::new();
    while scrolling.len() < N {
        scrolling.extend_from_slice(b"y\r\n");
    }
    let mut full = Vec::new();
    while full.len() < N {
        for letter in b'A'..=b'Z' {
            full.extend(std::iter::repeat_n(letter, cols));
            full.extend_from_slice(b"\r\n");
        }
    }
    let mut dense = Vec::new();
    let mut offset = 0usize;
    while dense.len() < N {
        let letter = char::from(b'A' + (offset % 26) as u8);
        dense.extend_from_slice(b"\x1b[H");
        for line in 1..=rows {
            for column in 1..=cols {
                let index = line + column + offset;
                let fg = index % 156 + 100;
                let bg = 255 - index % 156 + 100;
                dense.extend_from_slice(
                    format!("\x1b[38;5;{fg};48;5;{bg};1;3;4m{letter}").as_bytes(),
                );
            }
        }
        offset += 1;
    }
    let mut text = Vec::new();
    let mut line = 0usize;
    while text.len() < N {
        text.extend((0..80).map(|i| b'a' + ((line + i) % 26) as u8));
        text.extend_from_slice(b"\r\n");
        line += 1;
    }
    let mut unicode = Vec::new();
    while unicode.len() < N {
        unicode.extend_from_slice("héllo wörld 中文字符 😀 ∑∫√ ".as_bytes());
        unicode.extend_from_slice(b"\r\n");
    }
    vec![
        ("scrolling", scrolling),
        ("scrolling_fullscreen", full),
        ("dense_cells", dense),
        ("text", text),
        ("unicode", unicode),
    ]
}

/// xorshift64*: deterministic, no dependency.
pub(crate) struct Rng(u64);
impl Rng {
    /// A generator for `seed`; the seed is mixed so neighbouring seeds give unrelated streams.
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[allow(clippy::cast_possible_truncation)] // values are below small bounds (rows, cols, table lengths)
/// A random stream of well-formed sequences on a small grid, with occasional resizes.
pub fn random(seed: u64) -> Case {
    let mut g = Rng::new(seed);
    let (cols, rows) = (8 + g.below(16) as usize, 3 + g.below(8) as usize);
    let mut steps = Vec::new();
    let texts = [
        "abc",
        "hello",
        "x",
        "中",
        "文字",
        "😀",
        "e\u{301}",
        "\u{2764}\u{fe0f}",
        "  ",
        "0123456789",
    ];
    for _ in 0..(20 + g.below(200)) {
        let n = |g: &mut Rng, m: u64| g.below(m);
        let s = match n(&mut g, 30) {
            0..=7 => texts[n(&mut g, texts.len() as u64) as usize].to_string(),
            8 => "\r".into(),
            9 => "\n".into(),
            10 => "\r\n".into(),
            11 => "\x08".into(),
            12 => "\t".into(),
            13 => format!(
                "\x1b[{};{}H",
                n(&mut g, rows as u64 + 2),
                n(&mut g, cols as u64 + 2)
            ),
            14 => format!(
                "\x1b[{}{}",
                n(&mut g, 4),
                ["A", "B", "C", "D", "E", "F", "G", "d"][n(&mut g, 8) as usize]
            ),
            15 => format!("\x1b[{}{}", n(&mut g, 4), ["J", "K"][n(&mut g, 2) as usize]),
            16 => format!(
                "\x1b[{}{}",
                n(&mut g, 4),
                ["L", "M", "@", "P", "X", "S", "T", "b"][n(&mut g, 8) as usize]
            ),
            17 => {
                let top = 1 + n(&mut g, rows as u64);
                format!("\x1b[{};{}r", top, top + n(&mut g, rows as u64))
            }
            18 => "\x1b[r".into(),
            19 => {
                ["\x1bM", "\x1bD", "\x1bE", "\x1b7", "\x1b8", "\x1bH"][n(&mut g, 6) as usize].into()
            }
            20 => format!(
                "\x1b[{}m",
                [0, 1, 2, 3, 4, 7, 9, 22, 24, 27, 31, 42, 93, 104, 39, 49][n(&mut g, 16) as usize]
            ),
            21 => format!("\x1b[38;5;{}m", n(&mut g, 256)),
            22 => format!(
                "\x1b[48;2;{};{};{}m",
                n(&mut g, 256),
                n(&mut g, 256),
                n(&mut g, 256)
            ),
            23 => ["\x1b[?1049h", "\x1b[?1049l", "\x1b[?47h", "\x1b[?47l"][n(&mut g, 4) as usize]
                .into(),
            24 => [
                "\x1b[4h", "\x1b[4l", "\x1b[?7l", "\x1b[?7h", "\x1b[?6h", "\x1b[?6l",
            ][n(&mut g, 6) as usize]
                .into(),
            25 => ["\x1b[g", "\x1b[3g", "\x1b[2I", "\x1b[Z"][n(&mut g, 4) as usize].into(),
            26 => "\x1b#8".into(),
            27 => "\x1b[s".into(),
            28 => "\x1b[u".into(),
            _ => {
                steps.push(Step::Resize(
                    4 + g.below(24) as usize,
                    2 + g.below(10) as usize,
                ));
                continue;
            }
        };
        steps.push(Step::Bytes(s.into_bytes()));
    }
    Case {
        name: format!("random_{seed}"),
        cols,
        rows,
        steps,
    }
}

/// Streams that are not well-formed: raw bytes; sequences cut off where the stream ends; invalid and overlong UTF-8;
/// C1 bytes; NUL runs; parameters past `u16` and `u32`; a long unterminated OSC; and a resize to 1x1 or another tiny
/// grid, often while a sequence is still open.
#[allow(clippy::cast_possible_truncation, clippy::too_many_lines)] // small bounds; a table of generators
pub fn random_bytes(seed: u64) -> Case {
    const INVALID_UTF8: [&[u8]; 12] = [
        b"\x80",
        b"\xc0\x80",
        b"\xc1\xbf",
        b"\xe0\x80\x80",
        b"\xed\xa0\x80",
        b"\xf4\x90\x80\x80",
        b"\xf8\x88\x80\x80\x80",
        b"\xe4\xb8",
        b"\xf0\x9f\x98",
        b"\xff",
        b"\xfe",
        b"\xef\xbf\xbe",
    ];
    const FINALS: &[u8] = b"HABCDGJKLMPXSTrmdfhl@cnqstuIZ";
    const HUGE: [&str; 6] = [
        "99999999999999999999",
        "4294967296",
        "4294967295",
        "65536",
        "65535",
        "-1",
    ];
    const OPENERS: [&[u8]; 7] = [
        b"\x1b",
        b"\x1b[",
        b"\x1b[1;",
        b"\x1b]0;ti",
        b"\x1bP1$",
        b"\xe4\xb8",
        b"\x1b[?",
    ];
    let mut g = Rng::new(seed ^ 0x6d61_6c66_6f72_6d65);
    let (cols, rows) = (1 + g.below(30) as usize, 1 + g.below(10) as usize);
    let mut steps = Vec::new();
    let mut bytes: Vec<u8> = Vec::new();
    for _ in 0..(10 + g.below(50)) {
        match g.below(14) {
            0..=2 => {
                for _ in 0..=g.below(16) {
                    bytes.push(g.below(256) as u8);
                }
            }
            3 => {
                bytes.extend_from_slice(b"\x1b[");
                for _ in 0..g.below(40) {
                    bytes.push(b"0123456789;:?<=>!\" $"[g.below(20) as usize]);
                }
                if g.below(2) == 0 {
                    bytes.push(FINALS[g.below(FINALS.len() as u64) as usize]);
                }
            }
            4 | 5 => bytes.extend_from_slice(INVALID_UTF8[g.below(12) as usize]),
            6 => {
                bytes.push(0x80 + g.below(32) as u8);
                if g.below(2) == 0 {
                    bytes.extend_from_slice(b"1;2Hx");
                }
            }
            7 => bytes.extend(std::iter::repeat_n(0u8, 1 + g.below(300) as usize)),
            8 => {
                bytes.extend_from_slice(b"\x1b[");
                for k in 0..=g.below(5) {
                    if k > 0 {
                        bytes.push(b';');
                    }
                    bytes.extend_from_slice(HUGE[g.below(6) as usize].as_bytes());
                }
                bytes.push(FINALS[g.below(FINALS.len() as u64) as usize]);
            }
            9 => {
                // Unterminated strings: OSC, DCS, APC, PM, SOS.
                let opener: &[u8] = [
                    &b"\x1b]0;"[..],
                    b"\x1b]52;c;",
                    b"\x1bP",
                    b"\x1b_",
                    b"\x1b^",
                    b"\x1bX",
                ][g.below(6) as usize];
                bytes.extend_from_slice(opener);
                let len = 100 + g.below(4000) as usize;
                bytes.extend((0..len).map(|i| b'a' + (i % 26) as u8));
            }
            10 => {
                if !bytes.is_empty() {
                    steps.push(Step::Bytes(std::mem::take(&mut bytes)));
                }
                steps.push(if g.below(2) == 0 {
                    Step::Resize(1, 1)
                } else {
                    Step::Resize(1 + g.below(6) as usize, 1 + g.below(4) as usize)
                });
            }
            11 => bytes.extend_from_slice(
                ["héllo", "中文", "😀", "e\u{301}", "abc\r\n"][g.below(5) as usize].as_bytes(),
            ),
            12 => bytes.push(g.below(32) as u8),
            _ => bytes.extend_from_slice(b"\x1b[H\x1b[2J\x1b[?7h\x1b[?1049h"),
        }
    }
    if g.below(2) == 0 {
        bytes.extend_from_slice(OPENERS[g.below(7) as usize]);
    }
    if !bytes.is_empty() {
        steps.push(Step::Bytes(bytes));
    }
    Case {
        name: format!("random_bytes_{seed}"),
        cols,
        rows,
        steps,
    }
}
