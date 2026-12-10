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

/// Whether `s` is a usable `[links] editor` template: it splits, its first word (the program) holds no
/// `{file}`, `{line}` or `{col}` placeholder (a path from terminal output must never be run), it is not a shell
/// running a command string ([`runs_shell_command`]: output text must never reach a shell command line), and a
/// later word holds `{file}`.
#[must_use]
pub fn editor_template_is_valid(s: &str) -> bool {
    let Some(words) = split(s) else { return false };
    let has = |w: &String, p: &str| w.contains(p);
    let Some((program, rest)) = words.split_first() else {
        return false;
    };
    ["{file}", "{line}", "{col}"]
        .iter()
        .all(|p| !has(program, p))
        && !program.is_empty()
        && !runs_shell_command(&words)
        && rest.iter().any(|w| has(w, "{file}"))
}

/// The shells whose `-c` runs its argument as a command line.
const SHELLS: [&str; 9] = [
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "csh", "tcsh",
];

/// Whether the command line `words` (program first) is a shell running a command string: the program's file name
/// is a known shell and a later word is `-c`, or an option holding `c` (combined short options such as `-lc`;
/// any such option is refused, failing closed).
#[must_use]
pub fn runs_shell_command(words: &[String]) -> bool {
    let Some((program, rest)) = words.split_first() else {
        return false;
    };
    let name = program.rsplit('/').next().unwrap_or(program);
    SHELLS.contains(&name) && rest.iter().any(|w| w.starts_with('-') && w.contains('c'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Option<Vec<String>> {
        split(s)
    }

    #[test]
    fn editor_templates_need_a_plain_program_and_a_file_word() {
        for ok in [
            "nvim +{line} {file}",
            "code -g {file}:{line}:{col}",
            "'my ed' {file}",
        ] {
            assert!(editor_template_is_valid(ok), "{ok:?}");
        }
        for bad in [
            "",
            "  ",
            "vim 'x {file}",
            "{file}",
            "{file} --x",
            "{file}x",
            "{line} {file}",
            "vim",
            "vim {line}",
            "{file} {file}",
        ] {
            assert!(!editor_template_is_valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_shell_running_a_command_string_is_no_template() {
        for bad in [
            "sh -c 'nvim {file}'",
            "/bin/bash -c 'nvim +{line} {file}'",
            "bash -lc 'nvim {file}'",
            "zsh -i -c 'x {file}'",
            "fish -c 'x {file}'",
            "dash -c 'x {file}'",
            "ksh -c 'x {file}'",
            "mksh -c 'x {file}'",
            "csh -c 'x {file}'",
            "/usr/bin/tcsh -fc 'x {file}'",
        ] {
            assert!(!editor_template_is_valid(bad), "{bad:?}");
        }
        for ok in [
            // Not a shell: its -c is its own.
            "nvim -c 'set ft=rust' {file}",
            "bash-language-server {file}",
            // A shell with no command string runs the file, as any program may get it.
            "bash {file}",
        ] {
            assert!(editor_template_is_valid(ok), "{ok:?}");
        }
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
