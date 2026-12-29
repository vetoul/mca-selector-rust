//! Query syntax shared by the text parser and the visual editor.
//! Parsing never reads a player directory or CSV, or compiles a script.
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    All,
    None,
    Any,
    Disjoint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FieldSpec {
    pub name: &'static str,
    pub operators: &'static [Op],
    pub initial: &'static str,
}

const NUMBER: &[Op] = &[Op::Eq, Op::Ne, Op::Lt, Op::Le, Op::Gt, Op::Ge];
// Keep set comparisons for filters saved by earlier Rust builds.
const STATUS: &[Op] = &[Op::Eq, Op::Ne, Op::Any, Op::All, Op::None];
const NAMES: &[Op] = &[Op::All, Op::None, Op::Any, Op::Disjoint, Op::Eq, Op::Ne];
const SET: &[Op] = &[Op::All, Op::None];
const EQUALITY: &[Op] = &[Op::Eq, Op::Ne];
const fn field(name: &'static str, operators: &'static [Op], initial: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        operators,
        initial,
    }
}

pub use crate::chunk_status::STATUS_NAMES;

pub const FIELDS: &[FieldSpec] = &[
    field("InhabitedTime", NUMBER, "0"),
    field("LastUpdate", NUMBER, "0"),
    field("DataVersion", NUMBER, "3465"),
    field("Timestamp", NUMBER, "0"),
    field("Compression", NUMBER, "ZLIB"),
    field("xPos", NUMBER, "0"),
    field("yPos", NUMBER, "-4"),
    field("zPos", NUMBER, "0"),
    field("Circle", SET, "0;0;16"),
    field("Rectangle", SET, "0;0;31;31"),
    field("Border", NUMBER, "1"),
    field("Biome", NAMES, "plains"),
    field("Palette", NAMES, "stone"),
    field("Status", STATUS, "full"),
    field("LightPopulated", NUMBER, "1"),
    field("Entities", NAMES, "villager"),
    field("#Entities", NUMBER, "0"),
    field("#ProtoEntities", NUMBER, "0"),
    field("#TileEntities", NUMBER, "0"),
    field("Structures", NAMES, "village"),
    field("StructureStarts", NAMES, "village"),
    field("PlayerLocation", SET, "@world"),
    field("PlayerSpawn", SET, "@world"),
    field("Selection", EQUALITY, ""),
    field("Custom", EQUALITY, "return true"),
];

/// The desktop offers corrections from the same field table as the parser.
/// The CLI and the Details dialog retain the original diagnostic.
#[derive(Debug)]
pub enum FilterInput {
    Field(String),
    Comparator(&'static FieldSpec, String),
    Unsupported(&'static FieldSpec, Op),
    Value(&'static FieldSpec, Op),
}

impl std::fmt::Display for FilterInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Field(name) => write!(f, "unknown filter {name}"),
            Self::Comparator(_, op) => write!(f, "invalid comparator {op}"),
            Self::Unsupported(field, op) => {
                write!(f, "{} does not support {}", field.name, op.label())
            }
            Self::Value(field, _) => write!(f, "invalid value for {}", field.name),
        }
    }
}
impl std::error::Error for FilterInput {}

/// Structural failures retain their precise CLI message. Desktop callers can
/// distinguish incomplete input from a file or script with the same error text.
#[derive(Debug)]
pub enum SyntaxProblem {
    Script,
    Trailing,
    Representation,
    Quote,
    Length,
    Depth,
    Parenthesis,
    Incomplete,
    MissingOperator(&'static FieldSpec),
    MissingValue(&'static FieldSpec, Op),
    ReservedValue(&'static FieldSpec, Op),
}

impl std::fmt::Display for SyntaxProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Script => "Use text mode to edit a script",
            Self::Trailing => "unexpected trailing query text",
            Self::Representation => "Value cannot be represented in query syntax",
            Self::Quote => "unterminated quote",
            Self::Length => "query too long",
            Self::Depth => "filter nesting is too deep",
            Self::Parenthesis => "expected closing parenthesis",
            Self::Incomplete | Self::MissingOperator(_) | Self::MissingValue(..) => {
                "incomplete filter"
            }
            Self::ReservedValue(..) => "Enter a value after the filter comparison",
        })
    }
}
impl std::error::Error for SyntaxProblem {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    And(Box<Rule>, Box<Rule>),
    Or(Box<Rule>, Box<Rule>),
    Not(Box<Rule>),
    Check(&'static FieldSpec, Op, String),
}

impl Op {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "=" => Self::Eq,
            "!=" | "≠" => Self::Ne,
            "<" => Self::Lt,
            ">" => Self::Gt,
            "<=" | "≤" => Self::Le,
            ">=" | "≥" => Self::Ge,
            _ if word == "⊃" || word.eq_ignore_ascii_case("contains") => Self::All,
            _ if word == "⊅" || word.eq_ignore_ascii_case("!contains") => Self::None,
            _ if word == "∩" || word.eq_ignore_ascii_case("intersects") => Self::Any,
            _ if word == "∩\u{0338}" || word.eq_ignore_ascii_case("!intersects") => {
                Self::Disjoint
            }
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::All => "contains",
            Self::None => "!contains",
            Self::Any => "intersects",
            Self::Disjoint => "!intersects",
        }
    }
}

#[derive(Clone, Copy)]
enum Layout {
    Inline,
    Lines,
    Preview(usize),
}

impl Rule {
    pub fn new(field: &'static FieldSpec) -> Self {
        Self::Check(field, field.operators[0], field.initial.into())
    }

    pub fn parse(source: &str) -> Result<Self> {
        ensure!(
            !source.trim_start().starts_with("Script:"),
            SyntaxProblem::Script
        );
        let mut parser = Parser {
            words: tokenize(source)?.into_iter().peekable(),
        };
        let rule = parser.expr(0, 0)?;
        ensure!(parser.words.next().is_none(), SyntaxProblem::Trailing);
        Ok(rule)
    }

    /// Serialize for the text editor. Check the token limit and exact grouping
    /// before replacing an existing query, including values with escaped quotes.
    pub fn source(&self) -> Result<String> {
        self.checked_source(Layout::Inline)
    }

    /// Break only at boolean operators, never inside quoted values.
    pub fn editor_source(&self) -> Result<String> {
        self.checked_source(Layout::Lines)
    }

    fn checked_source(&self, layout: Layout) -> Result<String> {
        let mut text = String::new();
        self.write(&mut text, 0, layout);
        ensure!(Self::parse(&text)? == *self, SyntaxProblem::Representation);
        Ok(text)
    }

    /// Bounded, display-only prefix. Do not parse or resolve a draft on paint.
    pub fn preview(&self, bytes: usize) -> String {
        let mut text = String::new();
        self.write(&mut text, 0, Layout::Preview(bytes));
        if text.len() > bytes {
            text.truncate(text.floor_char_boundary(bytes));
            text.push('…');
        }
        text.replace(['\n', '\r', '\t'], " ")
    }

    fn write(&self, out: &mut String, parent: u8, layout: Layout) {
        if matches!(layout, Layout::Preview(limit) if out.len() > limit) {
            return;
        }
        let precedence = match self {
            Self::Or(..) => 1,
            Self::And(..) => 2,
            Self::Not(..) => 3,
            Self::Check(..) => 4,
        };
        if precedence < parent {
            out.push('(');
        }
        match self {
            Self::And(left, right) | Self::Or(left, right) => {
                left.write(out, precedence, layout);
                out.push(if matches!(layout, Layout::Lines) {
                    '\n'
                } else {
                    ' '
                });
                out.push_str(if matches!(self, Self::And(..)) {
                    "AND "
                } else {
                    "OR "
                });
                right.write(out, precedence + 1, layout);
            }
            Self::Not(inner) => {
                out.push_str("!(");
                inner.write(out, 0, layout);
                out.push(')');
            }
            Self::Check(field, op, value) => {
                out.push_str(field.name);
                out.push(' ');
                out.push_str(op.label());
                out.push(' ');
                let visible = match layout {
                    Layout::Preview(limit) => {
                        &value[..value.ceil_char_boundary(limit.saturating_add(1))]
                    }
                    _ => value.as_str(),
                };
                if value.parse::<i64>().is_ok() {
                    out.push_str(visible);
                } else {
                    out.push('"');
                    out.push_str(&visible.replace('"', "\\\""));
                    out.push('"');
                }
            }
        }
        if precedence < parent {
            out.push(')');
        }
    }
}

/// A quoted value is data even when its text looks like filter syntax.
/// For example a selection file can be named "AND".
struct Token {
    text: String,
    quoted: bool,
}

impl Token {
    fn is(&self, word: &str) -> bool {
        !self.quoted && self.text.eq_ignore_ascii_case(word)
    }

    fn value(self, field: &'static FieldSpec, op: Op) -> Result<String> {
        // The rule editor puts double quotes around name lists. Check their
        // individual entries too. Explicit single quotes preserve literal names.
        let missing = if matches!(
            field.name,
            "Status" | "Palette" | "Biome" | "Entities" | "Structures" | "StructureStarts"
        ) {
            self.text.split(',').any(|name| reserved(name.trim()))
        } else {
            !self.quoted && reserved(&self.text)
        };
        ensure!(!missing, SyntaxProblem::ReservedValue(field, op));
        Ok(self.text)
    }
}

fn reserved(value: &str) -> bool {
    matches!(value, "(" | ")" | "!")
        || value.eq_ignore_ascii_case("AND")
        || value.eq_ignore_ascii_case("OR")
        || value.eq_ignore_ascii_case("NOT")
        || Op::parse(value).is_some()
}

fn tokenize(s: &str) -> Result<Vec<Token>> {
    let mut p = s.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = p.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut token = String::new();
        if c == '"' {
            loop {
                match p.next() {
                    Some('"') => break,
                    Some('\\') if p.peek() == Some(&'"') => token.push(p.next().unwrap()),
                    Some(c) => token.push(c),
                    None => bail!(SyntaxProblem::Quote),
                }
            }
        } else {
            token.push(c);
            if "<>!".contains(c) && p.peek() == Some(&'=') {
                token.push(p.next().unwrap());
            } else if !"()=<>".contains(c) {
                while p
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && !"()=<>!\"".contains(*c))
                {
                    token.push(p.next().unwrap());
                }
            }
        }
        tokens.push(Token {
            text: token,
            quoted: c == '"',
        });
        ensure!(tokens.len() <= 512, SyntaxProblem::Length);
    }
    Ok(tokens)
}

struct Parser {
    words: std::iter::Peekable<std::vec::IntoIter<Token>>,
}
impl Parser {
    fn take(&mut self, missing: SyntaxProblem) -> Result<Token> {
        self.words.next().context(missing)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.words.peek().is_some_and(|t| t.is(s)) {
            self.words.next();
            true
        } else {
            false
        }
    }
    fn expr(&mut self, min: u8, depth: u8) -> Result<Rule> {
        ensure!(depth < 128, SyntaxProblem::Depth);
        let mut left = if self.eat("!") || self.eat("not") {
            Rule::Not(Box::new(self.expr(3, depth + 1)?))
        } else if self.eat("(") {
            let e = self.expr(0, depth + 1)?;
            ensure!(self.eat(")"), SyntaxProblem::Parenthesis);
            e
        } else {
            self.predicate()?
        };
        loop {
            if min <= 2 && self.eat("AND") {
                left = Rule::And(Box::new(left), Box::new(self.expr(3, depth + 1)?))
            } else if min <= 1 && self.eat("OR") {
                left = Rule::Or(Box::new(left), Box::new(self.expr(2, depth + 1)?))
            } else {
                break;
            }
        }
        Ok(left)
    }
    fn predicate(&mut self) -> Result<Rule> {
        let name = self.take(SyntaxProblem::Incomplete)?.text;
        let field = FIELDS
            .iter()
            .find(|field| field.name.eq_ignore_ascii_case(&name))
            .ok_or(FilterInput::Field(name))?;
        let comparator = self.take(SyntaxProblem::MissingOperator(field))?.text;
        let op = Op::parse(&comparator).ok_or(FilterInput::Comparator(field, comparator))?;
        // Earlier Rust previews used the set operators for CSV masks. Keep
        // loading those queries, and emit the original editor's syntax.
        let op = match (field.name, op) {
            ("Selection", Op::All) => Op::Eq,
            ("Selection", Op::None) => Op::Ne,
            _ => op,
        };
        let value = self
            .take(SyntaxProblem::MissingValue(field, op))?
            .value(field, op)?;
        ensure!(
            field.operators.contains(&op),
            FilterInput::Unsupported(field, op)
        );
        Ok(Rule::Check(field, op, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;

    #[test]
    fn filter_errors_identify_the_failed_token_without_rewriting_it() {
        for (source, expected) in [
            ("InhabietdTime < 5", "unknown filter InhabietdTime"),
            ("xPos equals 0", "invalid comparator equals"),
            ("Circle < 12", "Circle does not support <"),
            (
                "Circle contains 1;2;-1",
                "invalid value for Circle: expected x;z;radius",
            ),
            (
                "Compression != ZIPP",
                "invalid value for Compression: unknown codec",
            ),
        ] {
            let err = Query::parse(source).err().expect("invalid filter");
            assert!(err.is::<FilterInput>(), "{source}");
            assert_eq!(format!("{err:#}"), expected);
        }
    }

    #[test]
    fn structural_errors_retain_the_cli_diagnostic_and_exact_limits() {
        let limit = format!("NOT {}", vec!["xPos=0"; 128].join(" AND "));
        assert!(Rule::parse(&limit).is_ok()); // 512 tokens
        let deep = format!("{}xPos=0", "! ".repeat(127));
        assert!(Rule::parse(&deep).is_ok());
        for (source, expected) in [
            ("Script: x", "Use text mode to edit a script"),
            ("xPos=0 zPos=2", "unexpected trailing query text"),
            ("xPos=0 OR", "incomplete filter"),
            ("xPos", "incomplete filter"),
            ("xPos <", "incomplete filter"),
            ("xPos < AND", "Enter a value after the filter comparison"),
            ("(xPos = 0", "expected closing parenthesis"),
            ("Biome = \"plains", "unterminated quote"),
            (&format!("{limit} )"), "query too long"),
            (&format!("! {deep}"), "filter nesting is too deep"),
        ] {
            let err = Rule::parse(source).unwrap_err();
            assert!(err.is::<SyntaxProblem>(), "{source}");
            assert_eq!(format!("{err:#}"), expected);
        }
    }

    #[test]
    fn line_breaks_and_bounded_previews_respect_quoted_values() -> Result<()> {
        let rule = Rule::parse(r#"!(Selection = "α AND β OR γ.csv" OR xPos = 2) AND zPos = 0"#)?;
        let source = rule.editor_source()?;
        assert_eq!(
            source,
            "!(Selection = \"α AND β OR γ.csv\"\nOR xPos = 2)\nAND zPos = 0"
        );
        assert_eq!(Rule::parse(&source)?, rule);
        let full = rule.source()?;
        for n in 0..=full.len() {
            let mut prefix = full[..full.floor_char_boundary(n)].to_owned();
            if n < full.len() {
                prefix.push('…');
            }
            assert_eq!(rule.preview(n), prefix);
        }
        Ok(())
    }

    #[test]
    fn round_trips_grouping_and_unresolved_external_inputs() -> Result<()> {
        for query in [
            "xPos=1 OR zPos=-5 AND NOT (DataVersion >= 2000 OR #Entities ≠ 0)",
            "(xPos >= 0 OR InhabitedTime < \"1 hour\") AND !(Biome ∩ \"plains,forest\")",
            "xPos=1 AND (xPos=2 AND xPos=3)",
            r#"Rectangle !contains "-53;-51;46;48, 128;128;96;96" OR Status = full"#,
            r#"Selection contains "D:\missing files\my.csv" OR PlayerSpawn !contains "path;1""#,
            r#"Custom = "return region.getInt(\"DataVersion\") >= 0""#,
            "Circle contains \"0;1;2\" AND ! (Palette !contains \"stone\")",
        ] {
            let tree = Rule::parse(query)?;
            assert_eq!(Rule::parse(&tree.source()?)?, tree);
        }
        Ok(())
    }

    #[test]
    fn disjoint_comparisons_only_apply_to_name_lists() -> Result<()> {
        for field in FIELDS {
            let name = field.name;
            let allowed = matches!(
                name,
                "Palette" | "Biome" | "Entities" | "Structures" | "StructureStarts"
            );
            for op in ["!INTERSECTS", "∩\u{0338}"] {
                let parsed = Rule::parse(&format!("{name} {op} example:item"));
                if allowed {
                    let rule = parsed?;
                    assert_eq!(
                        rule.source()?,
                        format!(r#"{name} !intersects "example:item""#)
                    );
                    assert_eq!(Rule::parse(&rule.editor_source()?)?, rule);
                } else {
                    assert!(matches!(
                        parsed.unwrap_err().downcast_ref::<FilterInput>(),
                        Some(FilterInput::Unsupported(_, Op::Disjoint))
                    ));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn missing_values_cannot_consume_operators_or_parens() -> Result<()> {
        for token in [
            "(",
            ")",
            "!",
            "And",
            "OR",
            "not",
            "=",
            "!=",
            "≠",
            ">",
            "<",
            "<=",
            ">=",
            "≤",
            "≥",
            "contains",
            "!CONTAINS",
            "intersects",
            "!intersects",
            "∩\u{0338}",
            "⊃",
            "⊅",
            "∩",
        ] {
            for query in [
                format!("Status != {token}"),
                format!("!(Palette contains {token})"),
                format!("Biome !contains \"plains,{token}\""),
                format!("Selection != {token}"),
                format!("Entities !contains {token} OR Status = empty"),
            ] {
                assert!(Rule::parse(&query).is_err(), "{query}");
            }
            let csv = format!("Selection != \"{token}\"");
            assert_eq!(Rule::parse(&csv)?.source()?, csv);
        }
        assert!(Rule::parse(r#"Status = full "AND" xPos = 1"#).is_err());
        assert!(Rule::parse(r#"(Status = full ")""#).is_err());
        Rule::parse("Palette contains minecraft:and")?;
        Query::parse("Palette contains mod:and")?;
        Query::parse("Palette contains 'contains'")?;
        Query::parse("Status != 'AND'")?;
        Ok(())
    }

    #[test]
    fn status_typos_require_explicit_literal_names() -> Result<()> {
        for name in [
            "ful",
            "minecraft:ful",
            "minecraft:",
            "'full",
            "full'",
            "full,ful",
            "full,mod:",
        ] {
            for op in ["!=", "!contains", "intersects"] {
                let text = format!("Status {op} \"{name}\"");
                assert!(Query::parse(&text).is_err(), "{text}");
            }
        }
        for &stage in STATUS_NAMES {
            Query::parse(&format!("Status != minecraft:{stage} OR Status = {stage}"))?;
        }
        for op in ["=", "!="] {
            let source = format!("Status {op} \"full,empty\"");
            assert!(Query::parse(&source).is_err());
        }
        Query::parse("Status != full AND Status != empty")?;
        Query::parse(r#"Status intersects "full,mod:phase""#)?;
        for name in ["mod:phase", "'legacy'", "'minecraft:ful'"] {
            Query::parse(&format!("Status != \"{name}\""))?;
        }
        Ok(())
    }

    #[test]
    fn numeric_limits_apply_before_negation_or_comparison() -> Result<()> {
        for (field, low, high) in [
            ("LightPopulated", 0, 1),
            ("Border", 0, 9),
            ("DataVersion", 0, i32::MAX),
            ("#Entities", 0, i32::MAX),
            ("#ProtoEntities", 0, i32::MAX),
            ("#TileEntities", 0, i32::MAX),
            ("xPos", i32::MIN, i32::MAX),
            ("yPos", i32::MIN, i32::MAX),
            ("zPos", i32::MIN, i32::MAX),
        ] {
            for n in [low, high] {
                Query::parse(&format!("{field} != {n}"))?;
            }
            for n in [i64::from(low) - 1, i64::from(high) + 1] {
                for expr in [format!("{field} != {n}"), format!("!({field} < {n})")] {
                    let err = Query::parse(&expr).err().expect(&expr);
                    assert!(err.is::<crate::query::FilterRange>(), "{expr}: {err}");
                }
            }
        }
        for value in i8::MIN..=i8::MAX {
            let valid = Query::parse(&format!("Compression != {value}")).is_ok();
            assert_eq!(valid, (value as u8 & 0x7f) <= 4);
        }
        for query in [
            "Compression != ZLIB_EXT_EXT",
            "Compression != NONE_EXT_EXT",
            r#"InhabitedTime != "2 minutess""#,
            r#"LastUpdate >= "3 hourss""#,
        ] {
            assert!(Query::parse(query).is_err(), "{query}");
        }
        Query::parse("Compression != zlib_ext AND LastUpdate = -1")?;
        Query::parse(r#"InhabitedTime < "1 hour 2 minutes" AND Timestamp < -1"#)?;
        Ok(())
    }

    #[test]
    fn all_listed_comparators_work_for_their_fields() -> Result<()> {
        for field in FIELDS {
            for &op in field.operators {
                let source = Rule::Check(field, op, field.initial.to_owned()).source()?;
                // Paths are resolved when a scan starts, after editing.
                if !matches!(field.initial, "" | "@world") {
                    Query::parse(&source).with_context(|| source)?;
                }
            }
        }
        for invalid in [
            "xPos contains 0",
            "Circle = 1",
            "Rectangle = 0;0;1;1",
            "Palette >= stone",
            "foo = 1",
            "xPos = 1 OR",
        ] {
            assert!(Rule::parse(invalid).is_err(), "{invalid}");
        }
        assert!(Rule::parse(&format!("{} xPos = 1", "! ".repeat(500))).is_err());
        Ok(())
    }
}
