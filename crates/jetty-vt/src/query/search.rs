//! Searching the text.

mod matcher;

use std::ops::{ControlFlow, RangeInclusive};

use regex_automata::MatchKind;
use regex_automata::hybrid::dfa::{Config as DfaConfig, DFA};
use regex_automata::nfa::thompson;
use regex_automata::util::syntax;

use self::matcher::{CellMatch, Matcher};
use super::lines::{Lines, head};
use super::{Direction, QueryError, TextRange, active_point, to_position};
use crate::grid::{Point, Position};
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
    forward: DFA,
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

/// Looks for `search` from `from`, visiting at most `budget` rows (0 behaves as 1).
///
/// The match must start after `from` going forward and before it going backward. The logical line holding `from`
/// is always searched; then whole logical lines until `budget` rows of them were searched.
pub(crate) fn search(
    screens: &Screens,
    search: &Search,
    from: Position,
    direction: Direction,
    budget: usize,
) -> Result<SearchStep, QueryError> {
    let from = active_point(screens, from)?;
    let lines = Lines::new(&screens.active().grid);
    let col = lines.row(from.row).map_or(from.col, |row| {
        u16::try_from(head(row, usize::from(from.col))).unwrap_or(from.col)
    });
    let driver = Driver {
        lines,
        direction,
        from: Point { col, ..from },
    };
    let mut matcher = Matcher::new(search);
    match driver.run(&mut matcher, budget.max(1)) {
        Step::Found(m) => Ok(SearchStep::Found(TextRange {
            start: to_position(screens, m.start)?,
            end: to_position(screens, m.end)?,
        })),
        Step::NotFound => Ok(SearchStep::NotFound),
        Step::More(point) => Ok(SearchStep::More(to_position(screens, point)?)),
    }
}

/// How a search over cells ended, before positions are named.
enum Step {
    Found(CellMatch),
    NotFound,
    More(Point),
}

fn rows_in(line: &RangeInclusive<i64>) -> usize {
    usize::try_from(line.end() - line.start() + 1).unwrap_or(usize::MAX)
}

/// Walks logical lines away from `from` until one has a match or the budget is spent.
struct Driver<'a> {
    lines: Lines<'a>,
    direction: Direction,
    /// `from`, moved to the cell holding its character.
    from: Point,
}

impl Driver<'_> {
    fn run(&self, matcher: &mut Matcher<'_>, budget: usize) -> Step {
        let mut line = self.lines.logical(self.from.row);
        if !self.nothing_beyond()
            && let Some(m) = self.find_in(matcher, line.clone())
        {
            return Step::Found(m);
        }
        let mut searched = 0;
        while let Some(next) = self.next_line(&line) {
            if let Some(m) = self.find_in(matcher, next.clone()) {
                return Step::Found(m);
            }
            searched += rows_in(&next);
            line = next;
            if searched >= budget {
                return match self.next_line(&line) {
                    Some(_) => Step::More(self.resume_point(&line)),
                    None => Step::NotFound,
                };
            }
        }
        Step::NotFound
    }

    /// Whether `from` is where its line ends in the direction searched.
    fn nothing_beyond(&self) -> bool {
        let line = self.lines.logical(self.from.row);
        match self.direction {
            Direction::Forward => {
                self.from.row == *line.end() && self.from.col == self.lines.cols().saturating_sub(1)
            }
            Direction::Backward => self.from.row == *line.start() && self.from.col == 0,
        }
    }

    /// The logical line after `line` in the direction searched.
    fn next_line(&self, line: &RangeInclusive<i64>) -> Option<RangeInclusive<i64>> {
        match self.direction {
            Direction::Forward => {
                let row = line.end() + 1;
                (row <= self.lines.bottom()).then(|| self.lines.logical(row))
            }
            Direction::Backward => {
                let row = line.start() - 1;
                (row >= self.lines.top()).then(|| self.lines.logical(row))
            }
        }
    }

    /// Where the next call starts after `line` was the last one searched.
    fn resume_point(&self, line: &RangeInclusive<i64>) -> Point {
        match self.direction {
            Direction::Forward => Point {
                row: *line.end(),
                col: self.lines.cols().saturating_sub(1),
            },
            Direction::Backward => Point {
                row: *line.start(),
                col: 0,
            },
        }
    }

    /// The first match of `line` after `from` going forward, the last before it going backward.
    fn find_in(&self, matcher: &mut Matcher<'_>, line: RangeInclusive<i64>) -> Option<CellMatch> {
        let from = (self.from.row, self.from.col);
        let mut found = None;
        matcher.for_each(self.lines, line, |m| {
            let start = (m.start.row, m.start.col);
            match self.direction {
                Direction::Forward if start > from => {
                    found = Some(m);
                    ControlFlow::Break(())
                }
                Direction::Backward if start < from => {
                    found = Some(m);
                    ControlFlow::Continue(())
                }
                Direction::Backward => ControlFlow::Break(()),
                Direction::Forward => ControlFlow::Continue(()),
            }
        });
        found
    }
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
