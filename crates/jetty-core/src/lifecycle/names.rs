//! Readable names for new workspaces: `<adjective>-<noun>`, like `brave-otter`.
//! Pure: the caller supplies the seed.

use crate::model::cut_chars;

const ADJECTIVES: &[&str] = &[
    "able", "airy", "bold", "brave", "bright", "brisk", "calm", "clever", "cool", "cosy", "crisp",
    "eager", "early", "easy", "fair", "fast", "fine", "firm", "fresh", "gentle", "glad", "golden",
    "great", "green", "happy", "hardy", "honest", "jolly", "keen", "kind", "lively", "lucky",
    "merry", "mild", "modest", "neat", "nimble", "noble", "plain", "polite", "proud", "quick",
    "quiet", "ready", "rosy", "round", "sharp", "shiny", "silver", "smart", "smooth", "snug",
    "soft", "solid", "steady", "sunny", "sweet", "swift", "tidy", "warm", "wise", "witty", "young",
    "zesty",
];

const NOUNS: &[&str] = &[
    "badger", "bay", "birch", "bison", "brook", "canyon", "cedar", "cliff", "clover", "comet",
    "coral", "crane", "creek", "daisy", "deer", "delta", "dune", "eagle", "elm", "falcon", "fern",
    "finch", "fjord", "forest", "fox", "glade", "grove", "hare", "harbor", "hawk", "heron", "hill",
    "island", "ivy", "lake", "lark", "lemon", "lily", "maple", "meadow", "moss", "oak", "orchid",
    "otter", "owl", "panda", "pebble", "pine", "pond", "rabbit", "reef", "ridge", "river", "robin",
    "sparrow", "spruce", "stream", "summit", "tulip", "valley", "willow", "wolf", "wren",
];

/// Draws names from a seeded splitmix64 sequence.
#[derive(Clone, Debug)]
pub(crate) struct NameGen {
    state: u64,
}

/// Random draws tried before walking the pairs in order.
const DRAWS: usize = 64;

/// Numeric suffixes tried before giving up on uniqueness.
const SUFFIXES: usize = 10_000;

impl NameGen {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A pick index below `len`.
    #[allow(clippy::cast_possible_truncation)] // Reduced modulo a small length first.
    fn below(&mut self, len: usize) -> usize {
        (self.next_u64() % len as u64) as usize
    }

    /// A name `taken` rejects not, at most `cap` characters: a random pair, else the first free pair in list
    /// order, else the first pair with a numeric suffix. `taken` is applied to the trimmed name.
    pub(crate) fn next_free(&mut self, taken: impl Fn(&str) -> bool, cap: usize) -> String {
        let fits = |name: &str| {
            let cut = cut_chars(name, cap);
            (!taken(cut)).then(|| cut.to_owned())
        };
        for _ in 0..DRAWS {
            let (a, n) = (self.below(ADJECTIVES.len()), self.below(NOUNS.len()));
            if let Some(name) = fits(&format!("{}-{}", ADJECTIVES[a], NOUNS[n])) {
                return name;
            }
        }
        for a in ADJECTIVES {
            for n in NOUNS {
                if let Some(name) = fits(&format!("{a}-{n}")) {
                    return name;
                }
            }
        }
        let base = format!("{}-{}", ADJECTIVES[0], NOUNS[0]);
        // Bounded so it always returns. A cap shorter than the suffix trims it, so a name can repeat only when
        // `cap` is too small to tell 10 000 workspaces apart; the cap is 256 in practice.
        let candidate = |k: usize| {
            let suffix = format!("-{k}");
            let room = cap.saturating_sub(suffix.len());
            cut_chars(&format!("{}{suffix}", cut_chars(&base, room)), cap).to_owned()
        };
        (2..SUFFIXES)
            .map(candidate)
            .find(|name| !taken(name))
            .unwrap_or_else(|| candidate(SUFFIXES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_pair(n: &str) -> bool {
        let mut parts = n.split('-');
        let ok = |p: Option<&str>| {
            p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase()))
        };
        ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
    }

    fn first_five(seed: u64) -> Vec<String> {
        let mut g = NameGen::new(seed);
        (0..5).map(|_| g.next_free(|_| false, 256)).collect()
    }

    #[test]
    fn names_are_two_lowercase_words_joined_by_a_dash() {
        let mut g = NameGen::new(1);
        for _ in 0..200 {
            let n = g.next_free(|_| false, 256);
            assert!(is_pair(&n), "{n}");
            assert!(n.len() <= 24, "{n}");
        }
    }

    #[test]
    fn same_seed_same_sequence() {
        assert_eq!(first_five(7), first_five(7));
    }

    #[test]
    fn different_seeds_differ() {
        assert_ne!(first_five(1), first_five(2));
    }

    #[test]
    fn names_avoid_taken_names() {
        let first = NameGen::new(3).next_free(|_| false, 256);
        let got = NameGen::new(3).next_free(|n| n == first, 256);
        assert_ne!(got, first);
    }

    #[test]
    fn names_stay_unique_when_the_lists_are_exhausted() {
        let bare = |n: &str| is_pair(n);
        let got = NameGen::new(5).next_free(bare, 256);
        assert!(!bare(&got), "{got}");
        let (head, n) = got.rsplit_once('-').expect("suffix");
        assert!(n.parse::<u32>().is_ok(), "{got}");
        assert!(is_pair(head), "{got}");
        assert!(got.len() <= 256);
    }

    #[test]
    fn trimmed_names_are_checked_for_uniqueness() {
        let cut = NameGen::new(5).next_free(|_| false, 4);
        assert_eq!(cut.chars().count(), 4);
        let got = NameGen::new(5).next_free(|n| n == cut, 4);
        assert_ne!(got, cut);
        assert!(got.chars().count() <= 4, "{got}");
    }

    #[test]
    fn a_tiny_cap_with_everything_taken_still_returns() {
        // Every candidate is taken: the old unbounded fallback never returned (the counter turns that hang into a
        // failure).
        let calls = std::cell::Cell::new(0_u32);
        let got = NameGen::new(5).next_free(
            |_| {
                calls.set(calls.get() + 1);
                assert!(calls.get() < 100_000, "next_free is not bounded");
                true
            },
            2,
        );
        assert!(got.chars().count() <= 2, "{got}");
    }

    #[test]
    fn no_word_is_a_domain_word() {
        for bad in ["tab", "window", "terminal", "session", "workspace", "pane"] {
            assert!(!ADJECTIVES.contains(&bad) && !NOUNS.contains(&bad), "{bad}");
        }
    }
}
