//! Typed choices for the native field editor. Keep the text command as the
//! interchange format and validate it with the same parser as CLI changes.
use super::Changes;
#[path = "current_fields.rs"]
mod current;
use crate::blocks::{Quotes, SplitError, split};
use anyhow::{Context, Result, ensure};
pub use current::{CODECS, Current};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Text,
    Flag,
    Compression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub input: Input,
    pub example: &'static str,
}

const fn text(name: &'static str, example: &'static str) -> Field {
    Field {
        name,
        input: Input::Text,
        example,
    }
}

const fn flag(name: &'static str) -> Field {
    Field {
        name,
        input: Input::Flag,
        example: "1",
    }
}

pub const FIELDS: &[Field] = &[
    text("InhabitedTime", "1200"),
    text("LastUpdate", "72000"),
    text("Status", "minecraft:full"),
    text("Biome", "plains"),
    text("ReplaceBlocks", "stone=gold_block"),
    text("DeleteSections", "-4:-2,6"),
    text("DeleteStructureReference", "mineshaft,village"),
    flag("LightPopulated"),
    flag("RemoveLightingInfo"),
    flag("DeleteEntities"),
    flag("FixStatus"),
    flag("FixHeightmaps"),
    flag("FixStructureReferences"),
    flag("PreventRetrogen"),
    flag("ForceBlend"),
    flag("TerrainPopulated"),
    flag("isLightOn"),
    text("DataVersion", "3465"),
    text("Timestamp", "1700000000"),
    Field {
        name: "Compression",
        input: Input::Compression,
        example: "ZLIB",
    },
    text("Custom", r#"region.putLong("InhabitedTime", 1200)"#),
    text("CustomEntities", r#"entities.remove("extra")"#),
    text("CustomPOI", r#"poi.remove("extra")"#),
];

pub const BLEND_NOTICE: &str = "ForceBlend resets DataVersion 4317–4323 to 4189.";
pub const BLEND_CONFLICT: &str =
    "ForceBlend can change DataVersion. Apply these fields separately.";
pub const STATUS_CONFLICT: &str =
    "Status and FixStatus depend on DataVersion. Apply these fields separately.";

/// Preview version changes without compiling user scripts on the UI thread.
pub fn blend_notice(input: &str) -> bool {
    if input.trim_start().starts_with("Script:")
        || memchr::memchr2(b'F', b'f', input.as_bytes()).is_none()
    {
        return false;
    }
    split(input, ',').is_ok_and(|parts| {
        blends(
            parts
                .into_iter()
                .filter_map(|clause| assignment(clause).ok()),
        )
    })
}

fn blends<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let mut enabled = false;
    for (name, value) in fields {
        if name.eq_ignore_ascii_case("ForceBlend") {
            enabled = super::flag(value).unwrap_or(false);
        } else if enabled && name.eq_ignore_ascii_case("Custom") {
            // Only Custom starts a new batch. A later ForceBlend=0 cannot
            // cancel the version change applied before the script.
            return true;
        }
    }
    enabled
}

impl Field {
    fn quoted_code(self) -> bool {
        self.name == "ReplaceBlocks" || self.name.starts_with("Custom")
    }

    fn append(self, value: &str, out: &mut String) {
        out.push_str(self.name);
        out.push('=');
        // Quoting a complete value keeps embedded commas in a single
        // assignment. The CLI unescapes quotes only in these four fields.
        if self.quoted_code() {
            out.push('"');
            out.push_str(&value.replace('"', "\\\""));
            out.push('"');
        } else if value.contains(',') || value.trim() != value {
            out.push('"');
            out.push_str(value);
            out.push('"');
        } else {
            out.push_str(value);
        }
    }

    /// Use the same quoting as the editor when showing a complete assignment.
    pub fn example_command(self) -> String {
        let mut command = String::new();
        self.append(self.example, &mut command);
        command
    }
}

#[derive(Debug)]
pub struct DuplicateField(pub &'static str);

impl std::fmt::Display for DuplicateField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            "CustomEntities" | "CustomPOI" => f.write_str("only one script per layer"),
            name => write!(f, "specify {name} once"),
        }
    }
}

impl std::error::Error for DuplicateField {}

#[derive(Debug)]
pub enum Problem {
    Assignment,
    Name(String),
    Value(Field),
    Missing(String),
    Extra(char),
    Mismatch { found: char, expected: char },
}

/// Attached to a failure in the free-form editor. The byte range is valid
/// only in the original text, never in a later revision of the command.
#[derive(Debug)]
pub struct InvalidAssignment {
    pub index: usize,
    pub span: std::ops::Range<usize>,
    pub problem: Problem,
}

impl std::fmt::Display for InvalidAssignment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        InvalidRow(self.index).fmt(f)
    }
}

impl InvalidAssignment {
    // Only run on errors. Keep the CLI's single depth counter on the success
    // path and collect the actual bracket types only for a correction.
    fn delimiter(text: &str, replacement: bool) -> Option<Self> {
        let mut index = 0;
        let mut quotes = Quotes::default();
        let mut brackets = Vec::new();
        let mut chars = text.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            // Mirror the unescaping in Changes without losing byte positions
            // in the original, possibly multiline, field command.
            if replacement && c == '\\' && chars.peek().is_some_and(|&(_, next)| next == '"') {
                continue;
            }
            if quotes.consumes(c) {
                continue;
            }
            match c {
                '[' => brackets.push(']'),
                '{' => brackets.push('}'),
                ']' | '}' => {
                    let problem = match brackets.pop() {
                        Some(expected) if c == expected => continue,
                        Some(expected) => Problem::Mismatch { found: c, expected },
                        None => Problem::Extra(c),
                    };
                    return Some(Self {
                        index,
                        span: i..i + 1,
                        problem,
                    });
                }
                ',' if brackets.is_empty() => index += 1,
                _ => {}
            }
        }
        let close = quotes.open.or_else(|| brackets.pop())?;
        let end = text.trim_end().len();
        Some(Self {
            index,
            span: end..end,
            problem: Problem::Missing(if replacement && close == '"' {
                "\\\"".into()
            } else {
                close.to_string()
            }),
        })
    }

    fn split_error(input: &str, error: anyhow::Error) -> anyhow::Error {
        if error.is::<SplitError>()
            && let Some(issue) = Self::delimiter(input, false)
        {
            error.context(issue)
        } else {
            error
        }
    }

    fn locate(input: &str, index: usize, clause: &str, error: Option<&anyhow::Error>) -> Self {
        let (token, problem) = match clause.split_once('=') {
            None => (clause, Problem::Assignment),
            Some((key, value)) => {
                let name = key.trim();
                let field = FIELDS
                    .iter()
                    .copied()
                    .find(|f| f.name.eq_ignore_ascii_case(name));
                if let Some(field) = field.filter(|f| f.name == "ReplaceBlocks")
                    && let Ok((_, raw)) = assignment(clause)
                {
                    let start = input.substr_range(raw).expect("replacement slice").start;
                    if let Some(issue) = Self::delimiter(raw, true) {
                        return Self {
                            index,
                            span: start + issue.span.start..start + issue.span.end,
                            problem: issue.problem,
                        };
                    }
                    if let Some(issue) =
                        error.and_then(|e| e.downcast_ref::<super::BlockPropertyError>())
                        && let Some(range) = issue.command_span(raw)
                    {
                        let span = start + range.start..start + range.end;
                        return Self {
                            index,
                            span,
                            problem: Problem::Value(field),
                        };
                    }
                }
                match field {
                    Some(field) => (value.trim(), Problem::Value(field)),
                    None => (name, Problem::Name(name.to_owned())),
                }
            }
        };
        Self {
            index,
            span: input
                .substr_range(token)
                .expect("field slice from input")
                .into(),
            problem,
        }
    }
}

/// Retain the failing clause for the desktop without changing CLI errors
/// or compiling any inline scripts a second time.
pub fn parse_for_editor(input: &str, force: bool) -> Result<Changes> {
    let mut location = None;
    Changes::parse_located(input, force, &mut location).map_err(|error| match location {
        Some((index, clause)) => {
            let issue = InvalidAssignment::locate(input, index, clause, Some(&error));
            error.context(issue)
        }
        None => InvalidAssignment::split_error(input, error),
    })
}

/// Split only the first '='. ReplaceBlocks and scripts can contain more.
pub(super) fn assignment(clause: &str) -> Result<(&str, &str)> {
    let (name, value) = clause.split_once('=').context("Expected field=value")?;
    let value = value.trim();
    let inner = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    Ok((name.trim(), inner))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub field: Field,
    pub value: String,
}

/// Zero-based index into the draft. Attached only to errors in a single row.
#[derive(Debug)]
pub struct InvalidRow(pub usize);

impl std::fmt::Display for InvalidRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Field {}", self.0 + 1)
    }
}

/// Byte offsets in an unescaped ReplaceBlocks value. A simple destination
/// can be swapped without rebuilding adjacent rules or their SNBT.
#[derive(Debug, PartialEq)]
pub enum BlockDestination {
    New,
    Simple(std::ops::Range<usize>),
    Manual(std::ops::Range<usize>),
}

impl Row {
    /// Find an exact source using the command parser's quoting, delimiter
    /// and namespace rules. A regex can coexist with an exact override.
    pub fn block_destination(&self, source: &str) -> Result<BlockDestination> {
        ensure!(self.field.name == "ReplaceBlocks", "expected ReplaceBlocks");
        let wanted = crate::blocks::id(source)?;
        let mut found = BlockDestination::New;
        let value = self.value.trim_end();
        if value.is_empty() {
            return Ok(found);
        }
        let rules = split(value, ',')?;
        for (index, rule) in rules.iter().enumerate() {
            if rule.is_empty() && index + 1 == rules.len() {
                break;
            }
            let (from, to) = rule.split_once('=').context("expected source=target")?;
            if !crate::blocks::id(from).is_ok_and(|id| id == wanted) {
                continue;
            }
            ensure!(found == BlockDestination::New, "duplicate replacement rule");
            let target = to.trim();
            let span = self
                .value
                .substr_range(target)
                .expect("replacement slice")
                .into();
            found = if target.is_empty() || crate::blocks::id(target).is_ok() {
                BlockDestination::Simple(span)
            } else {
                BlockDestination::Manual(span)
            };
        }
        Ok(found)
    }

    /// A row holds the already decoded value. Use its own offsets for the
    /// caret, never the ones from the escaped command sent to the parser.
    pub fn delimiter_error(&self, index: usize) -> Option<InvalidAssignment> {
        if self.field.input != Input::Text || self.field.name.starts_with("Custom") {
            return None;
        }
        let issue = InvalidAssignment::delimiter(&self.value, false)?;
        Some(InvalidAssignment { index, ..issue })
    }

    /// Keep the warning visible while another field is selected in the draft.
    pub fn blend_notice(rows: &[Self]) -> bool {
        blends(rows.iter().map(|row| (row.field.name, row.value.as_str())))
    }

    pub fn parse(input: &str) -> Result<Vec<Row>> {
        if input.trim().is_empty() {
            return Ok(Vec::new());
        }
        ensure!(
            !input.trim_start().starts_with("Script:"),
            "Use the text editor for a standalone script"
        );
        let parts =
            split(input, ',').map_err(|error| InvalidAssignment::split_error(input, error))?;
        ensure!(
            parts.len() <= 128,
            "Use the text editor for more than 128 fields"
        );
        parts
            .into_iter()
            .enumerate()
            .map(|(index, clause)| {
                let locate = || InvalidAssignment::locate(input, index, clause, None);
                let (name, value) = assignment(clause).with_context(locate)?;
                let field = *FIELDS
                    .iter()
                    .find(|f| f.name.eq_ignore_ascii_case(name))
                    .with_context(|| format!("Unknown field {name}"))
                    .with_context(locate)?;
                let value = if field.quoted_code() {
                    value.replace("\\\"", "\"")
                } else {
                    value.to_owned()
                };
                Ok(Self { field, value })
            })
            .collect()
    }

    /// Accept text into the row editor only if it can be represented and
    /// applied with the current settings. Diagnostics refer to the input,
    /// which may use different spacing, casing or quotes from the output.
    pub fn from_command(input: &str, force: bool) -> Result<Vec<Self>> {
        ensure!(input.len() <= 65536, "Field command exceeds 64 KiB");
        let rows = Self::parse(input)?;
        if let Err(error) = Self::command(&rows, force) {
            if let Some(&InvalidRow(i)) = error.downcast_ref::<InvalidRow>()
                && let Some(clause) = split(input, ',')?.get(i)
            {
                let issue = InvalidAssignment::locate(input, i, clause, Some(&error));
                return Err(error.context(issue));
            }
            return Err(error);
        }
        Ok(rows)
    }

    /// A row can still be incomplete when switching to the text editor.
    /// Check that it stays one assignment and defer validation to submission.
    pub fn editor_source(rows: &[Self]) -> Result<String> {
        Self::serialize(rows, true)
    }

    fn serialize(rows: &[Self], allow_incomplete: bool) -> Result<String> {
        ensure!(!rows.is_empty(), "Add a field first");
        let mut out = String::new();
        ensure!(
            rows.len() <= 128,
            "Use the text editor for more than 128 fields"
        );
        for (index, row) in rows.iter().enumerate() {
            let name = row.field.name;
            if !allow_incomplete && row.value.trim().is_empty() {
                return Err(anyhow::anyhow!("Enter a value for {name}")).context(InvalidRow(index));
            }
            if !out.is_empty() {
                out.push(',');
            }
            let start = out.len();
            row.field.append(&row.value, &mut out);
            ensure!(out.len() <= 65536, "Field command exceeds 64 KiB");
            // Require each row to round-trip in isolation. A missing quote in
            // one value must never consume a comma from the next assignment.
            let decoded = Self::parse(&out[start..]).context(InvalidRow(index))?;
            if decoded != std::slice::from_ref(row) {
                return Err(anyhow::anyhow!(
                    "Cannot preserve the entered quoting. Use the text editor."
                ))
                .context(InvalidRow(index));
            }
        }
        Ok(out)
    }

    pub fn command(rows: &[Self], force: bool) -> Result<String> {
        let out = Self::serialize(rows, false)?;
        let mut location = None;
        if let Err(error) = Changes::parse_located(&out, force, &mut location) {
            return Err(match location {
                Some((index, _)) => error.context(InvalidRow(index)),
                None => error,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_destinations_follow_exact_rules_in_a_decoded_value() -> Result<()> {
        let mut row = Row::parse("ReplaceBlocks=stone=dirt")?.remove(0);
        let nbt = r#"chest;{id:chest,CustomName:"雪, stone=air",Items:[]}"#;
        let state = "{Name:oak_stairs,Properties:{facing:'east',half:'top'}}";
        row.value = format!(
            "barrel={nbt}, (sand|stone)=glass, minecraft:stone = 'minecraft:dirt' , oak_stairs={state}"
        );
        let BlockDestination::Simple(span) = row.block_destination("stone")? else {
            panic!()
        };
        assert_eq!(&row.value[span], "'minecraft:dirt'");
        assert_eq!(row.block_destination("sand")?, BlockDestination::New);
        for (id, expected) in [("barrel", nbt), ("oak_stairs", state)] {
            let BlockDestination::Manual(span) = row.block_destination(id)? else {
                panic!()
            };
            assert_eq!(&row.value[span], expected);
        }
        for value in ["", " ", "sand=dirt, "] {
            row.value = value.into();
            assert_eq!(row.block_destination("stone")?, BlockDestination::New);
        }
        for value in ["stone=", "sand=dirt,stone=   "] {
            row.value = value.into();
            let BlockDestination::Simple(span) = row.block_destination("stone")? else {
                panic!()
            };
            assert!(span.is_empty() && span.start >= value.find("stone=").unwrap() + 6);
        }
        for value in ["stone=dirt,minecraft:stone=grass_block", "stone={", "stone"] {
            row.value = value.into();
            assert!(row.block_destination("stone").is_err());
        }
        Ok(())
    }

    #[test]
    fn property_errors_select_only_the_failed_rule_in_each_editor() -> Result<()> {
        use super::super::BlockPropertyError;
        let prefix = r#"LastUpdate=8, rEpLaCeBlOcKs = "stone=chest;{id:\"chest\",Text:\"雪, fcaing, up, 3\",Items:[]}, oak_stairs={Name:\"oak_stairs\", \"Properties\":{half:'top', "#;
        for (before, bad, after, good, message) in [
            (
                "",
                "fcaing",
                ":west",
                "facing",
                "unknown minecraft:oak_stairs property fcaing",
            ),
            (
                "facing:",
                r#"\"up\""#,
                "",
                "west",
                "invalid minecraft:oak_stairs facing, expected north or south or east or west",
            ),
            (
                "waterlogged:",
                "3",
                "",
                "'false'",
                "block properties must be strings",
            ),
        ] {
            let head = format!("{prefix}{before}");
            let tail = format!("{after}}}}}, sand=dirt\",InhabitedTime=17");
            let source = format!("{head}{bad}{tail}");
            let direct = Changes::parse(&source, false).err().expect("bad state");
            assert_eq!(format!("{direct:#}"), message);
            for error in [
                parse_for_editor(&source, false).err().unwrap(),
                Row::from_command(&source, false).unwrap_err(),
            ] {
                let issue = error.downcast_ref::<InvalidAssignment>().unwrap();
                assert_eq!(issue.index, 1);
                assert_eq!(issue.span.start, head.len());
                assert_eq!(&source[issue.span.clone()], bad);
                assert!(format!("{error:#}").ends_with(message));
            }
            let rows = Row::parse(&source)?;
            let error = Row::command(&rows, false).unwrap_err();
            let range = error
                .downcast_ref::<BlockPropertyError>()
                .unwrap()
                .span()
                .unwrap();
            assert_eq!(&rows[1].value[range], bad.replace("\\\"", "\""));
            let fixed = format!("{head}{good}{tail}");
            parse_for_editor(&fixed, false)?;
            Row::from_command(&fixed, false)?;
        }
        Ok(())
    }

    #[test]
    fn combined_drafts_keep_quotes_and_report_the_original_utf8_span() -> Result<()> {
        let source = r#"Custom="region.putString(\"Key\", \"雪, a=b\")",DeleteSections="-4:-2,6",LastUpdate="#;
        let rows = Row::parse(source)?;
        assert_eq!(Row::editor_source(&rows)?, source);
        assert!(Row::command(&rows, false).is_err());
        let text = format!("{source}  bad");
        let error = Row::from_command(&text, false).unwrap_err();
        let issue = error.downcast_ref::<InvalidAssignment>().unwrap();
        assert_eq!((issue.index, &text[issue.span.clone()]), (2, "bad"));
        let fixed = format!("{source}  47");
        let parsed = Row::from_command(&fixed, false)?;
        assert_eq!(&parsed[..2], &rows[..2]);
        assert_eq!(parsed[2].value, "47");
        let repeated = Row::from_command("LastUpdate=1,LastUpdate=2", false)?;
        assert_eq!(Row::command(&repeated, false)?, "LastUpdate=1,LastUpdate=2");
        assert!(
            Row::from_command("ReplaceBlocks=stone=dirt,ReplaceBlocks=sand=glass", false).is_err()
        );
        assert!(Row::from_command("Script: return true", false).is_err());
        Ok(())
    }

    #[test]
    fn every_field_example_round_trips_through_the_change_parser() -> Result<()> {
        for &field in FIELDS {
            let row = Row {
                field,
                value: field.example.to_string(),
            };
            let source =
                Row::command(std::slice::from_ref(&row), false).with_context(|| field.name)?;
            assert_eq!(Row::parse(&source)?, [row]);
            assert_eq!(field.example_command(), source);
            parse_for_editor(&source, false)?;
        }
        Ok(())
    }

    #[test]
    fn free_form_failures_point_into_the_original_utf8_command() -> Result<()> {
        let prefix = r#"Custom="region.putString(\"名字\", \"Ø,=😀\")",Timestamp=2,"#;
        for (left, token, right, editable) in [
            (" ", "LastUdpate", "  = 1", true),
            ("  ", "地形", " = 3", true),
            (" ", "", "= 3", true),
            (" ", "LastUpdate", " ", true),
            ("", "", "", true),
            ("", "", "   ", true),
            (" LastUpdate =", "", "  ", false),
            (" DeleteSections = ", "\"bad,3\"", " ", false),
            (" ReplaceBlocks = ", "stone", " ", false),
        ] {
            let source = format!("{prefix}{left}{token}{right},FixStatus=1");
            let direct = Changes::parse(&source, false)
                .err()
                .expect("invalid CLI command");
            assert!(!direct.is::<InvalidAssignment>());
            let err = parse_for_editor(&source, false)
                .err()
                .expect("invalid command");
            assert_eq!(format!("{err:#}"), format!("Field 3: {direct:#}"));
            let issue = err.downcast_ref::<InvalidAssignment>().unwrap();
            assert_eq!(issue.index, 2);
            assert_eq!(&source[issue.span.clone()], token);
            let start = prefix.len() + left.len();
            assert_eq!(issue.span, start..start + token.len(), "{source:?}");
            if editable {
                let opened = Row::parse(&source).unwrap_err();
                assert_eq!(
                    opened.downcast_ref::<InvalidAssignment>().unwrap().span,
                    issue.span
                );
            } else {
                Row::parse(&source)?;
            }
        }
        for source in ["Status=full,DataVersion=1", "Script: oops(", "Script: \""] {
            assert!(
                !parse_for_editor(source, false)
                    .err()
                    .unwrap()
                    .is::<InvalidAssignment>()
            );
        }
        Ok(())
    }

    #[test]
    fn delimiter_spans_refer_to_the_original_command_even_inside_a_quoted_rule() -> Result<()> {
        let prefix = "Custom=\"region.putString(\\\"名前\\\", \\\"🌍, x=y\\\")\",\nTimestamp=2, ";
        for (left, selected, right, fix) in [
            ("Biome=\"plains", "", "  ", "\""),
            ("Status='minecraft:full", "", "", "'"),
            ("LastUpdate=5", "]", ",DeleteEntities=1", ""),
            ("ReplaceBlocks=stone={Name:'dirt'", "", "", "}"),
            (r#" ReplaceBlocks = "stone={Name:\"dirt\""#, "", "\"  ", "}"),
            (
                r#" ReplaceBlocks = "stone={Name:\"dirt\""#,
                "]",
                "\",FixStatus=1",
                "}",
            ),
            (
                r#"ReplaceBlocks="stone=chest;{id:\"chest\",Items:["#,
                "}",
                "}\"",
                "]",
            ),
        ] {
            let mut source = format!("{prefix}{left}{selected}{right}");
            let start = prefix.len() + left.len();
            let range = start..start + selected.len();
            let direct = Changes::parse(&source, false).err().unwrap();
            assert!(!direct.is::<InvalidAssignment>());
            for error in [
                parse_for_editor(&source, false).err().unwrap(),
                Row::from_command(&source, false).unwrap_err(),
            ] {
                let issue = error
                    .downcast_ref::<InvalidAssignment>()
                    .unwrap_or_else(|| panic!("{source:?} missing location for {error:#}"));
                assert_eq!(issue.index, 2);
                assert_eq!(issue.span, range, "{source}");
            }
            source.replace_range(range, fix);
            Changes::parse(&source, false)?;
            Row::from_command(&source, false)?;
        }
        Ok(())
    }

    #[test]
    fn preserves_quoted_commas_compounds_and_embedded_equals() -> Result<()> {
        let input = r#"inhabitedtime=1 hour,ReplaceBlocks="barrel={Name:\"minecraft:chest\",Properties:{facing:\"east\"}};{id:\"minecraft:chest\"},sand=gold_block",DeleteStructureReference="village,mineshaft",Custom="region.putString(\"key\", \"a=b,c\");""#;
        let rows = Row::parse(input)?;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].field.name, "InhabitedTime");
        assert_eq!(rows[3].value, r#"region.putString("key", "a=b,c");"#);
        let text = Row::command(&rows, true)?;
        assert_eq!(Row::parse(&text)?, rows);
        Ok(())
    }

    #[test]
    fn reports_only_the_failing_row_and_keeps_parser_details() -> Result<()> {
        for (text, index) in [
            ("Status=full,InhabitedTime=1,Timestamp=", 2),
            ("LastUpdate=1,Compression=99,Status=full", 1),
            ("FixStatus=2,FixStatus=1", 0),
            (
                "Status=empty,ReplaceBlocks=stone=dirt,ReplaceBlocks=sand=stone",
                2,
            ),
            ("DataVersion=3465,DeleteSections=xyz", 1),
            ("LastUpdate=2,CustomPOI=oops(", 1),
        ] {
            let rows = Row::parse(text)?;
            let error = Row::command(&rows, false).unwrap_err();
            assert_eq!(
                error.downcast_ref::<InvalidRow>().map(|r| r.0),
                Some(index),
                "{text}"
            );
            if !rows[index].value.is_empty() {
                let direct = Changes::parse(text, false).err().unwrap();
                assert_eq!(
                    error.root_cause().to_string(),
                    direct.root_cause().to_string()
                );
                assert!(direct.downcast_ref::<InvalidRow>().is_none());
            }
        }
        let mut rows = Row::parse("FixStatus=1,Status=empty,InhabitedTime=1200")?;
        rows[1].value = "'unclosed".into();
        let error = Row::command(&rows, false).unwrap_err();
        assert_eq!(error.downcast_ref::<InvalidRow>().unwrap().0, 1);
        let rows = Row::parse("ForceBlend=1,DataVersion=4318")?;
        let error = Row::command(&rows, false).unwrap_err();
        assert!(error.downcast_ref::<InvalidRow>().is_none());
        assert!(error.to_string().contains("ForceBlend"));
        Ok(())
    }

    #[test]
    fn aborts_invalid_commands_and_never_splits_a_value_into_extra_fields() -> Result<()> {
        assert!(Row::parse("Script: region.remove(\"extra\")").is_err());
        assert!(Row::parse("Other=value").is_err());
        for raw in [
            "Compression=99",
            "InhabitedTime=",
            "FixStatus=2",
            "DeleteSections=xyz",
        ] {
            assert!(Row::command(&Row::parse(raw)?, true).is_err(), "{raw}");
        }
        let mut rows = Row::parse("InhabitedTime=1200")?;
        rows[0].value = "1200,DeleteEntities=1".into();
        assert!(Row::command(&rows, true).is_err());
        Ok(())
    }
}
