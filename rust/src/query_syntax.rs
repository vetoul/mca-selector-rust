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
const NAMES: &[Op] = &[Op::All, Op::None, Op::Any, Op::Eq, Op::Ne];
const SET: &[Op] = &[Op::All, Op::None];
const EQUALITY: &[Op] = &[Op::Eq, Op::Ne];
const fn field(name: &'static str, operators: &'static [Op], initial: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        operators,
        initial,
    }
}

/// Built-in generation stages shared by the editor and the in-memory filter index.
pub const STATUS_NAMES: &[&str] = &[
    "full",
    "empty",
    "noise_biomes",
    "biomes",
    "structure_starts",
    "structure_references",
    "terrain",
    "features",
    "initialize_light",
    "light",
    "spawn",
    "noise",
    "surface",
    "carvers",
    "liquid_carvers",
    "heightmaps",
    "base",
    "carved",
    "decorated",
    "finalized",
    "fullchunk",
    "lighted",
    "liquid_carved",
    "mobs_spawned",
    "postprocessed",
];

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    And(Box<Rule>, Box<Rule>),
    Or(Box<Rule>, Box<Rule>),
    Not(Box<Rule>),
    Check(&'static FieldSpec, Op, String),
}

impl Op {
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
        }
    }
}

impl Rule {
    pub fn new(field: &'static FieldSpec) -> Self {
        Self::Check(field, field.operators[0], field.initial.into())
    }

    pub fn parse(source: &str) -> Result<Self> {
        ensure!(
            !source.trim_start().starts_with("Script:"),
            "Use text mode to edit a script"
        );
        let mut parser = Parser {
            words: tokenize(source)?.into_iter().peekable(),
        };
        let rule = parser.expr(0, 0)?;
        ensure!(
            parser.words.next().is_none(),
            "unexpected trailing query text"
        );
        Ok(rule)
    }

    /// Serialize for the text editor. Check the token limit and exact grouping
    /// before replacing an existing query, including values with escaped quotes.
    pub fn source(&self) -> Result<String> {
        let mut text = String::new();
        self.write(&mut text, 0);
        ensure!(
            Self::parse(&text)? == *self,
            "Value cannot be represented in query syntax"
        );
        Ok(text)
    }

    fn write(&self, out: &mut String, parent: u8) {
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
                left.write(out, precedence);
                out.push_str(if matches!(self, Self::And(..)) {
                    " AND "
                } else {
                    " OR "
                });
                right.write(out, precedence + 1);
            }
            Self::Not(inner) => {
                out.push_str("!(");
                inner.write(out, 0);
                out.push(')');
            }
            Self::Check(field, op, value) => {
                out.push_str(field.name);
                out.push(' ');
                out.push_str(op.label());
                out.push(' ');
                if value.parse::<i64>().is_ok() {
                    out.push_str(value);
                } else {
                    out.push('"');
                    out.push_str(&value.replace('"', "\\\""));
                    out.push('"');
                }
            }
        }
        if precedence < parent {
            out.push(')');
        }
    }
}

fn tokenize(s: &str) -> Result<Vec<String>> {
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
                    None => bail!("unterminated quote"),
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
        tokens.push(token);
        ensure!(tokens.len() <= 512, "query too long");
    }
    Ok(tokens)
}

struct Parser {
    words: std::iter::Peekable<std::vec::IntoIter<String>>,
}
impl Parser {
    fn take(&mut self) -> Result<String> {
        self.words.next().context("incomplete filter")
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.words.peek().is_some_and(|t| t.eq_ignore_ascii_case(s)) {
            self.words.next();
            true
        } else {
            false
        }
    }
    fn expr(&mut self, min: u8, depth: u8) -> Result<Rule> {
        ensure!(depth < 128, "filter nesting is too deep");
        let mut left = if self.eat("!") || self.eat("not") {
            Rule::Not(Box::new(self.expr(3, depth + 1)?))
        } else if self.eat("(") {
            let e = self.expr(0, depth + 1)?;
            ensure!(self.eat(")"), "expected closing parenthesis");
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
        let name = self.take()?;
        let field = FIELDS
            .iter()
            .find(|field| field.name.eq_ignore_ascii_case(&name))
            .with_context(|| format!("unknown filter {name}"))?;
        let op = match self.take()?.to_ascii_lowercase().as_str() {
            "=" => Op::Eq,
            "!=" | "≠" => Op::Ne,
            "<" => Op::Lt,
            ">" => Op::Gt,
            "<=" | "≤" => Op::Le,
            ">=" | "≥" => Op::Ge,
            "contains" | "⊃" => Op::All,
            "!contains" | "⊅" => Op::None,
            "intersects" | "∩" => Op::Any,
            s => bail!("invalid comparator {s}"),
        };
        // Earlier Rust previews used the set operators for CSV masks. Keep
        // loading those queries, and emit the original editor's syntax.
        let op = match (field.name, op) {
            ("Selection", Op::All) => Op::Eq,
            ("Selection", Op::None) => Op::Ne,
            _ => op,
        };
        let value = self.take()?;
        ensure!(
            field.operators.contains(&op),
            "{} does not support {}",
            field.name,
            op.label()
        );
        Ok(Rule::Check(field, op, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;

    #[test]
    fn round_trips_grouping_and_unresolved_external_inputs() -> Result<()> {
        for query in [
            "xPos=1 OR zPos=-5 AND NOT (DataVersion >= 2000 OR #Entities ≠ 0)",
            "(xPos >= 0 OR InhabitedTime < \"1 hour\") AND !(Biome ∩ \"plains,forest\")",
            "xPos=1 AND (xPos=2 AND xPos=3)",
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
