//! Typed choices for the native field editor. Keep the text command as the
//! interchange format and validate it with the same parser as CLI changes.
use super::Changes;
#[path = "current_fields.rs"]
mod current;
use crate::blocks::split;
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

impl Row {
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
        let parts = split(input, ',')?;
        ensure!(
            parts.len() <= 128,
            "Use the text editor for more than 128 fields"
        );
        parts
            .into_iter()
            .map(|clause| {
                let (name, value) = assignment(clause)?;
                let field = *FIELDS
                    .iter()
                    .find(|f| f.name.eq_ignore_ascii_case(name))
                    .with_context(|| format!("Unknown field {name}"))?;
                let value = if field.quoted_code() {
                    value.replace("\\\"", "\"")
                } else {
                    value.to_owned()
                };
                Ok(Self { field, value })
            })
            .collect()
    }

    pub fn command(rows: &[Self], force: bool) -> Result<String> {
        ensure!(!rows.is_empty(), "Add a field first");
        let mut out = String::new();
        ensure!(
            rows.len() <= 128,
            "Use the text editor for more than 128 fields"
        );
        for (index, row) in rows.iter().enumerate() {
            let name = row.field.name;
            if row.value.trim().is_empty() {
                return Err(anyhow::anyhow!("Enter a value for {name}")).context(InvalidRow(index));
            }
            if !out.is_empty() {
                out.push(',');
            }
            let start = out.len();
            out.push_str(name);
            out.push('=');
            // Quoting a complete value keeps embedded commas in a single
            // assignment. The CLI unescapes quotes only in these four fields.
            if row.field.quoted_code() {
                out.push('"');
                out.push_str(&row.value.replace('"', "\\\""));
                out.push('"');
            } else if row.value.contains(',') || row.value.trim() != row.value {
                out.push('"');
                out.push_str(&row.value);
                out.push('"');
            } else {
                out.push_str(&row.value);
            }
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
        let mut location = None;
        if let Err(error) = Changes::parse_located(&out, force, &mut location) {
            return Err(match location {
                Some(index) => error.context(InvalidRow(index)),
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
    fn every_field_example_round_trips_through_the_change_parser() -> Result<()> {
        for &field in FIELDS {
            let row = Row {
                field,
                value: field.example.to_string(),
            };
            let source =
                Row::command(std::slice::from_ref(&row), false).with_context(|| field.name)?;
            assert_eq!(Row::parse(&source)?, [row]);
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
