//! Structured replacement diagnostics. Only a failed rule needs a source
//! range. Never reparse a script or search the entire command for a value.
use super::split;
use std::{fmt, ops::Range};

#[derive(Debug)]
pub enum PropertyProblem {
    Unknown(Vec<&'static str>),
    Value(Vec<&'static str>),
    NotString,
}

#[derive(Debug)]
pub struct BlockPropertyError {
    pub block: String,
    pub key: String,
    pub problem: PropertyProblem,
    span: Option<Range<usize>>,
}

impl fmt::Display for BlockPropertyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            block,
            key,
            problem,
            ..
        } = self;
        match problem {
            PropertyProblem::Unknown(_) => write!(f, "unknown {block} property {key}"),
            PropertyProblem::Value(values) => {
                write!(f, "invalid {block} {key}, expected {}", values.join(" or "))
            }
            PropertyProblem::NotString => f.write_str("block properties must be strings"),
        }
    }
}

impl std::error::Error for BlockPropertyError {}

impl BlockPropertyError {
    pub(super) fn new(block: &str, key: &str, problem: PropertyProblem) -> Self {
        Self {
            block: block.into(),
            key: key.into(),
            problem,
            span: None,
        }
    }

    // The parsed property may occur in several rules or inside a nested
    // block entity. Use the state slice from the actual failing rule.
    pub(super) fn locate(&mut self, text: &str, state: &str) {
        let Some((_, properties)) = member(state, &["Properties", "properties"]) else {
            return;
        };
        let Some((key, value)) = member(properties, &[&self.key]) else {
            return;
        };
        let token = match self.problem {
            PropertyProblem::Unknown(_) => key,
            _ => value,
        };
        self.span = text.substr_range(token).map(Into::into);
    }

    /// Byte range within the decoded ReplaceBlocks row.
    pub fn span(&self) -> Option<Range<usize>> {
        self.span.clone()
    }

    /// Map both ends back across the escaped double quotes removed by
    /// Changes::parse_located. Keep any escapes on the selected token.
    pub(crate) fn command_span(&self, raw: &str) -> Option<Range<usize>> {
        let mut span = self.span()?;
        for (at, _) in raw.match_indices("\\\"") {
            if at >= span.end {
                break;
            }
            if at < span.start {
                span.start += 1;
            }
            span.end += 1;
        }
        raw.get(span.clone())?;
        Some(span)
    }
}

// Use the command parser's quote, escape and bracket handling. If a key
// is ambiguous or requires SNBT escape decoding, keep the field selection.
fn member<'a>(compound: &'a str, keys: &[&str]) -> Option<(&'a str, &'a str)> {
    let body = compound.strip_prefix('{')?.strip_suffix('}')?;
    let mut result = None;
    for item in split(body, ',').ok()? {
        let (key, value) = item.split_once(':')?;
        let key = key.trim();
        let name = match key.chars().next()? {
            quote @ ('\'' | '"') => key.strip_prefix(quote)?.strip_suffix(quote)?,
            _ => key,
        };
        if keys.contains(&name) {
            if result.is_some() {
                return None;
            }
            result = Some((key, value.trim()));
        }
    }
    result
}
