//! Splitting a command line into words, shell style, without a shell.

/// Splits `s` into words the way a POSIX shell reads quoting, and no more.
///
/// Whitespace separates words. Single quotes keep their contents literally. Inside double quotes a backslash
/// escapes only `"`, `\`, `$` and `` ` ``; any other backslash stays. Outside quotes a backslash escapes the next
/// character. Nothing is expanded: `$`, `~` and globs are ordinary characters. Adjacent quoted and unquoted pieces
/// join into one word, and `''` makes an empty word.
///
/// Returns `None` for an unclosed quote or a trailing lone backslash.
#[must_use]
pub fn split(s: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    // A word is open once any character or quote pair has been seen, so `''` is an empty word.
    let mut open = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if open {
                    words.push(std::mem::take(&mut word));
                    open = false;
                }
            }
            '\'' => {
                open = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            e @ ('"' | '\\' | '$' | '`') => word.push(e),
                            other => {
                                word.push('\\');
                                word.push(other);
                            }
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                open = true;
                word.push(chars.next()?);
            }
            c => {
                open = true;
                word.push(c);
            }
        }
    }
    if open {
        words.push(word);
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Option<Vec<String>> {
        split(s)
    }

    #[test]
    fn quotes_and_backslashes() {
        assert_eq!(
            words("a 'b c' d\\ e"),
            Some(vec!["a".into(), "b c".into(), "d e".into()])
        );
    }

    #[test]
    fn an_unclosed_quote_is_none() {
        assert_eq!(words("a 'b"), None);
        assert_eq!(words("a \"b"), None);
    }

    #[test]
    fn a_trailing_backslash_is_none() {
        assert_eq!(words("a \\"), None);
    }

    #[test]
    fn empty_and_blank_are_no_words() {
        assert_eq!(words(""), Some(vec![]));
        assert_eq!(words("  \t "), Some(vec![]));
    }

    #[test]
    fn adjacent_pieces_join() {
        assert_eq!(words("a'b'\"c\""), Some(vec!["abc".into()]));
    }

    #[test]
    fn an_empty_quoted_word_is_a_word() {
        assert_eq!(
            words("a '' b"),
            Some(vec!["a".into(), String::new(), "b".into()])
        );
    }

    #[test]
    fn double_quote_escapes() {
        assert_eq!(
            words(r#""a\"b\\c\$d\`e\n""#),
            Some(vec!["a\"b\\c$d`e\\n".to_owned()])
        );
    }

    #[test]
    fn single_quotes_are_literal() {
        assert_eq!(words(r"'a\b$c'"), Some(vec![r"a\b$c".into()]));
    }

    #[test]
    fn nothing_expands() {
        assert_eq!(
            words("~ $HOME *.rs"),
            Some(vec!["~".into(), "$HOME".into(), "*.rs".into()])
        );
    }
}
