//! Searching the text.

use regex_automata::MatchKind;
use regex_automata::hybrid::dfa::{Config as DfaConfig, DFA};
use regex_automata::nfa::thompson;
use regex_automata::util::syntax;

use super::{Direction, QueryError, TextRange};
use crate::grid::Position;
use crate::state::Screens;

/// How a pattern is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternKind {
    /// The pattern is the text to find.
    Literal,
    /// The pattern is a regular expression.
    Regex,
}

/// Whether letter case matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    /// Case matters.
    Sensitive,
    /// Case never matters.
    Insensitive,
    /// Case matters only when the pattern has an uppercase letter.
    Smart,
}

/// Why a pattern was rejected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SearchError {
    /// The pattern does not compile.
    #[error("invalid pattern: {0}")]
    Pattern(String),
}

/// A compiled search. Cheap to keep and reuse across calls to `Terminal::search`.
#[derive(Debug)]
pub struct Search {
    #[expect(dead_code, reason = "used by plan 06 Task 5")]
    forward: DFA,
    #[expect(dead_code, reason = "used by plan 06 Task 5")]
    reverse: DFA,
}

impl Search {
    /// Prepares a search for `pattern`.
    ///
    /// Unicode word boundaries (`\b`, `\B`) cannot be searched byte by byte and are rejected; the ASCII forms
    /// (`(?-u:\b)`) work.
    ///
    /// # Errors
    ///
    /// [`SearchError::Pattern`] when a regular expression does not compile.
    pub fn new(pattern: &str, kind: PatternKind, case: CaseMode) -> Result<Search, SearchError> {
        let regex = match kind {
            PatternKind::Literal => escape_literal(pattern),
            PatternKind::Regex => pattern.to_owned(),
        };
        let syntax =
            syntax::Config::new().case_insensitive(is_case_insensitive(pattern, kind, case));
        let build = |config: DfaConfig, thompson: thompson::Config| {
            DFA::builder()
                .syntax(syntax)
                .thompson(thompson)
                .configure(config)
                .build(&regex)
                .map_err(|err| SearchError::Pattern(err.to_string()))
        };
        let never_give_up = DFA::config().minimum_cache_clear_count(None);
        Ok(Search {
            forward: build(never_give_up.clone(), thompson::Config::new())?,
            reverse: build(
                never_give_up.match_kind(MatchKind::All),
                thompson::Config::new().reverse(true),
            )?,
        })
    }
}

/// Whether `pattern` is matched without regard to case under `case`.
fn is_case_insensitive(pattern: &str, kind: PatternKind, case: CaseMode) -> bool {
    match case {
        CaseMode::Sensitive => false,
        CaseMode::Insensitive => true,
        CaseMode::Smart => !has_unescaped_uppercase(pattern, kind),
    }
}

/// Whether `pattern` has an uppercase char that is not part of a regex escape.
fn has_unescaped_uppercase(pattern: &str, kind: PatternKind) -> bool {
    if kind == PatternKind::Literal {
        return pattern.chars().any(char::is_uppercase);
    }
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some('p' | 'P') = chars.next() {
                    skip_property_name(&mut chars);
                }
            }
            c if c.is_uppercase() => return true,
            _ => {}
        }
    }
    false
}

/// Skips what follows `\p` or `\P`: a `{...}` group or a single letter.
fn skip_property_name(chars: &mut std::str::Chars<'_>) {
    let mut rest = chars.clone();
    match rest.next() {
        Some('{') => {
            for c in rest.by_ref() {
                if c == '}' {
                    break;
                }
            }
            *chars = rest;
        }
        Some(_) => *chars = rest,
        None => {}
    }
}

/// `pattern` with every regex meta character escaped.
fn escape_literal(pattern: &str) -> String {
    let mut escaped = String::with_capacity(pattern.len());
    for c in pattern.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// How far a search got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStep {
    /// The first match.
    Found(TextRange),
    /// There is no match in the direction searched.
    NotFound,
    /// The row budget ran out; call again from this position.
    More(Position),
}

/// Looks for `search` from `from`, visiting at most `budget` rows. Body: plan 06.
#[expect(clippy::unnecessary_wraps, reason = "body: plan 06")]
pub(crate) fn search(
    _screens: &Screens,
    _search: &Search,
    _from: Position,
    _direction: Direction,
    _budget: usize,
) -> Result<SearchStep, QueryError> {
    Ok(SearchStep::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_case_is_insensitive_without_unescaped_uppercase() {
        use CaseMode::{Insensitive, Sensitive, Smart};
        use PatternKind::{Literal, Regex};
        let cases = [
            ("foo", Literal, Smart, true),
            ("Foo", Literal, Smart, false),
            ("\\S", Literal, Smart, false),
            (r"\Sfoo", Regex, Smart, true),
            (r"\p{Lu}x", Regex, Smart, true),
            (r"\pLx", Regex, Smart, true),
            (r"a\\B", Regex, Smart, false),
            ("Foo", Regex, Insensitive, true),
            ("foo", Regex, Sensitive, false),
        ];
        for (pattern, kind, case, expected) in cases {
            assert_eq!(
                is_case_insensitive(pattern, kind, case),
                expected,
                "{pattern:?} {kind:?} {case:?}"
            );
        }
    }

    #[test]
    fn escape_literal_escapes_exactly_the_meta_characters() {
        assert_eq!(
            escape_literal(r"a.c*(x)\|[]{}^$#&-~+?"),
            r"a\.c\*\(x\)\\\|\[\]\{\}\^\$\#\&\-\~\+\?"
        );
        assert_eq!(escape_literal("%<>!é"), "%<>!é");
    }

    #[test]
    fn invalid_regex_is_an_error() {
        let Err(SearchError::Pattern(message)) =
            Search::new("(", PatternKind::Regex, CaseMode::Sensitive)
        else {
            panic!("expected a pattern error");
        };
        assert_ne!(message, "");
    }

    #[test]
    fn unicode_word_boundary_is_an_error() {
        let Err(SearchError::Pattern(message)) =
            Search::new(r"\bfoo", PatternKind::Regex, CaseMode::Sensitive)
        else {
            panic!("expected a pattern error");
        };
        assert!(message.contains("Unicode word boundaries"), "{message}");
        assert!(Search::new(r"(?-u:\b)foo", PatternKind::Regex, CaseMode::Sensitive).is_ok());
    }

    #[test]
    fn literal_metacharacters_compile() {
        assert!(Search::new("a.c(", PatternKind::Literal, CaseMode::Sensitive).is_ok());
        assert!(Search::new("", PatternKind::Literal, CaseMode::Smart).is_ok());
    }

    #[test]
    fn search_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Search>();
    }
}
