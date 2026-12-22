//! Color the active script without compiling it. One byte per source byte
//! keeps clipped rows in sync even inside strings and multiline comments.
//! Only the visible excerpts become GPUI text runs.
use super::FG;
use std::ops::Range;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
enum Ink {
    #[default]
    Plain,
    Keyword,
    Text,
    Comment,
    Function,
    Literal,
}

impl Ink {
    fn rgb(self) -> u32 {
        match self {
            Self::Plain => FG,
            Self::Keyword => 0xd6adff,
            Self::Text => 0x88e1b8,
            Self::Comment => 0xa2b4c6,
            Self::Function => 0x88ceff,
            Self::Literal => 0xffcc8a,
        }
    }
}

#[derive(Default)]
pub(super) struct Colors {
    source: String,
    ink: Vec<Ink>,
    breaks: Vec<usize>,
}

impl Colors {
    pub fn update(&mut self, text: &str) {
        if self.source == text {
            return;
        }
        self.source.clear();
        self.source.push_str(text);
        self.breaks.clear();
        let bytes = text.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n')) {
                self.breaks.push(i);
            }
        }
        self.ink.clear();
        self.ink.resize(bytes.len(), Ink::Plain);
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            let color = match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'/') => {
                    i += 2;
                    while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                        i += 1;
                    }
                    Ink::Comment
                }
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    let mut depth = 1;
                    while i < bytes.len() && depth > 0 {
                        match &bytes[i..] {
                            [b'/', b'*', ..] => {
                                depth += 1;
                                i += 2;
                            }
                            [b'*', b'/', ..] => {
                                depth -= 1;
                                i += 2;
                            }
                            _ => i += 1,
                        }
                    }
                    Ink::Comment
                }
                quote @ (b'"' | b'\'' | b'\x60') => {
                    i += 1;
                    while i < bytes.len() {
                        let b = bytes[i];
                        i += 1;
                        if b == quote {
                            break;
                        }
                        if b == b'\\' && i < bytes.len() {
                            i += 1;
                        }
                    }
                    Ink::Text
                }
                b'0'..=b'9' => {
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    Ink::Literal
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | 128.. => {
                    i += 1;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'_' | b'$' | 128..))
                    {
                        i += 1;
                    }
                    match &text[start..i] {
                        "true" | "false" | "null" => Ink::Literal,
                        "Script" | "let" | "const" | "fn" | "if" | "else" | "switch" | "case"
                        | "for" | "in" | "return" | "while" | "do" | "loop" | "until" | "break"
                        | "continue" | "import" | "export" | "as" | "try" | "catch" | "throw"
                        | "private" | "public" | "static" | "final" | "def" | "void" | "int"
                        | "long" | "boolean" | "new" | "class" => Ink::Keyword,
                        _ if text[i..].trim_start().starts_with('(') => Ink::Function,
                        _ => Ink::Plain,
                    }
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            self.ink[start..i].fill(color);
        }
    }

    pub fn line(&self, at: usize) -> usize {
        1 + self.breaks.partition_point(|&b| b < at)
    }

    pub fn runs(&self, range: Range<usize>) -> impl Iterator<Item = (usize, u32)> {
        self.ink[range]
            .chunk_by(|a, b| a == b)
            .map(|run| (run.len(), run[0].rgb()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_numbers_and_color_boundaries_survive_unicode_and_crlf() {
        let text = "Script: let 世界 = \"a\\\"//雪\";\r\n/* a\n/* nested */ b */\rreturn getLong(42); // 🌎\n";
        let mut colors = Colors::default();
        colors.update(text);
        for (word, line, ink) in [
            ("let", 1, Ink::Keyword),
            ("世界", 1, Ink::Plain),
            ("//雪", 1, Ink::Text),
            ("/* a", 2, Ink::Comment),
            ("b */", 3, Ink::Comment),
            ("return", 4, Ink::Keyword),
            ("getLong", 4, Ink::Function),
            ("42", 4, Ink::Literal),
            ("🌎", 4, Ink::Comment),
        ] {
            let i = text.find(word).unwrap();
            assert_eq!(colors.line(i), line);
            assert_eq!(
                colors.runs(i..i + word.len()).collect::<Vec<_>>(),
                [(word.len(), ink.rgb())]
            );
        }
        assert_eq!(colors.line(text.len()), 5);
        let mut end = 0;
        for (count, _) in colors.runs(0..text.len()) {
            end += count;
            assert!(text.is_char_boundary(end));
        }
        assert_eq!(end, text.len());
        colors.update("/* incomplete");
        assert!(colors.ink.iter().all(|ink| *ink == Ink::Comment));
        colors.update("let name");
        assert_eq!(colors.line(8), 1);
        assert_eq!(colors.ink[0], Ink::Keyword);
    }
}
