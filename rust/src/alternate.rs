//! Compatibility with the optional command parser in MCA Selector 2.9.
//! A quoted token starts only at a word boundary. Backslashes outside quotes
//! are ordinary characters, including those in Windows paths.
pub(super) const FLAG: &str = "--use-alternative-command-parsing";

// Java Character.isWhitespace differs from Unicode White_Space on controls
// and non-breaking spaces. A path can contain either kind.
fn separator(c: char) -> bool {
    matches!(c, '\u{1c}'..='\u{1f}')
        || c.is_whitespace() && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}

pub(super) fn split(line: &str) -> Result<Vec<String>, &'static str> {
    let mut chars = line.chars().peekable();
    let mut words = Vec::new();
    while let Some(first) = chars.next() {
        if separator(first) {
            continue;
        }
        let mut word = String::new();
        if matches!(first, '"' | '\'') {
            loop {
                match chars.next() {
                    Some(c) if c == first => break,
                    Some('\\') => match chars.next() {
                        Some(c) if c == first || c == '\\' => word.push(c),
                        Some(_) => {
                            return Err("Only the surrounding quote or a backslash can be escaped");
                        }
                        None => return Err("Missing end quote"),
                    },
                    Some(c) => word.push(c),
                    None => return Err("Missing end quote"),
                }
            }
        } else {
            word.push(first);
            while let Some(c) = chars.next_if(|&c| !separator(c)) {
                word.push(c);
            }
        }
        words.push(word);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_arguments_and_paths_use_the_java_escape_rules() {
        assert_eq!(
            split(r#"  -w "C:\\My Worlds\\雪" -q 'Status = "full"' -o C:\out.csv "#).unwrap(),
            [
                "-w",
                r"C:\My Worlds\雪",
                "-q",
                r#"Status = "full""#,
                "-o",
                r"C:\out.csv"
            ]
        );
        assert_eq!(
            split(r#""a\"b"'' 'it\'s' x'y "#).unwrap(),
            ["a\"b", "", "it's", "x'y"]
        );
        assert_eq!(
            split("a\u{a0}b\u{2007}c\u{202f}d\u{85}e\u{1c}f\u{2000}g").unwrap(),
            ["a\u{a0}b\u{2007}c\u{202f}d\u{85}e", "f", "g"]
        );
    }

    #[test]
    fn invalid_escape_and_unclosed_quotes_fail() {
        for input in [r#""C:\Users\world""#, r"'oops\", "'no end", r#"'\"'"#] {
            assert!(split(input).is_err(), "{input}");
        }
    }
}
