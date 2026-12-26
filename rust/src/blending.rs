//! MCA Selector 2.9 uses a version workaround starting at 25w02a.
//! 1.21.5-rc2 restores the original blending method.
use super::Tags;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

pub(super) fn apply(body: &mut Tags, legacy: bool) -> Result<bool> {
    ensure!(!legacy, "ForceBlend requires modern chunk data");
    let Some(Value::Int(version)) = body.get("DataVersion") else {
        bail!("ForceBlend requires an integer DataVersion");
    };
    ensure!(
        *version >= 2844,
        "ForceBlend requires DataVersion 2844 or later"
    );
    if (4317..4324).contains(version) {
        body.insert("DataVersion".into(), Value::Int(4189));
        return Ok(true);
    }

    let Some(sections) = body.get("sections") else {
        return Ok(false);
    };
    let Value::List(sections) = sections else {
        bail!("invalid sections for ForceBlend");
    };
    let (mut min, mut max) = (-4, 20);
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section for ForceBlend")
        };
        if let Some(value) = tags.get("Y") {
            let y = match value {
                Value::Byte(y) => i32::from(*y),
                Value::Short(y) => i32::from(*y),
                Value::Int(y) => *y,
                Value::Long(y) => i32::try_from(*y).context("section Y outside i32")?,
                _ => bail!("invalid section Y for ForceBlend"),
            };
            min = min.min(y);
            max = max.max(y);
        }
    }
    let data = fastnbt::nbt!({"min_section":min, "max_section":max});
    let mut changed = body.remove("Heightmaps").is_some();
    changed |= body.remove("isLightOn").is_some();
    if body.get("blending_data") != Some(&data) {
        body.insert("blending_data".into(), data);
        changed = true;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::super::{
        Changes,
        fields::{Row, blend_notice},
    };
    use anyhow::Result;
    use fastnbt::{Value, nbt};

    fn edit(root: Value, fields: &str) -> Result<Option<Value>> {
        let changes = Changes::parse(fields, false)?;
        let bytes = fastnbt::to_bytes(&root)?;
        let changed = changes.apply(&bytes, "region", (0, 0), None)?;
        Ok(changed.as_deref().map(fastnbt::from_bytes).transpose()?)
    }

    #[test]
    fn workaround_has_two_boundaries_and_preserves_existing_metadata() -> Result<()> {
        for v in [2844, 4316, 4317, 4323, 4324, 4440] {
            let original = nbt!({"DataVersion":v, "sections":[{"Y":-8i8},{"Y":24i8}],
                "Heightmaps":{"test":1},"isLightOn":1i8,"blending_data":{"test":1}});
            let expected = if matches!(v, 4317 | 4323) {
                nbt!({"DataVersion":4189,"sections":[{"Y":-8i8},{"Y":24i8}],
                    "Heightmaps":{"test":1},"isLightOn":1i8,"blending_data":{"test":1}})
            } else {
                nbt!({"DataVersion":v,"sections":[{"Y":-8i8},{"Y":24i8}],
                    "blending_data":{"min_section":-8,"max_section":24}})
            };
            assert_eq!(edit(original, "ForceBlend=true")?, Some(expected), "{v}");
        }
        assert_eq!(
            edit(nbt!({"DataVersion":4324,"isLightOn":1i8}), "ForceBlend=1")?,
            None
        );
        let done = nbt!({"DataVersion":3465,"sections":[],"blending_data":{"min_section":-4,"max_section":20}});
        assert_eq!(edit(done, "ForceBlend=1")?, None);
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_or_malformed_inputs() {
        for root in [
            nbt!({"DataVersion":2843,"sections":[]}),
            nbt!({"DataVersion":4317i64,"sections":[]}),
            nbt!({"sections":[]}),
            nbt!({"DataVersion":4324,"sections":"invalid"}),
            nbt!({"DataVersion":4324,"sections":[{"Y":4294967296i64}]}),
        ] {
            assert!(edit(root, "ForceBlend=true").is_err());
        }
        assert!(Changes::parse("DataVersion=4317,ForceBlend=1", true).is_err());
    }

    #[test]
    fn warning_matches_command_including_quoted_fields() -> Result<()> {
        for (text, expected) in [
            ("forceblend=TRUE", true),
            (r#"ForceBlend="1",Status=full"#, true),
            ("ForceBlend=0", false),
            ("ForceBlend=true,forceblend=false", false),
            ("ForceBlend=1,cUsToM=1,ForceBlend=0", true),
            ("ForceBlend=0,Custom=1,ForceBlend=true", true),
            ("ForceBlend=1,ForceBlend=0,Custom=1,ForceBlend=0", false),
            ("ForceBlend=1,CustomPOI=1,ForceBlend=0", false),
            ("ForceBlend=1,CustomEntities=1,ForceBlend=0", false),
            (
                r#"ForceBlend=1,Status="'x,Custom=1,y'",ForceBlend=0"#,
                false,
            ),
            (r#"Status="'unused,ForceBlend=true,unused'""#, false),
        ] {
            assert_eq!(
                Changes::parse(text, false)?.forces_blending(),
                expected,
                "{text}"
            );
            assert_eq!(blend_notice(text), expected, "{text}");
            assert_eq!(Row::blend_notice(&Row::parse(text)?), expected, "{text}");
        }
        assert!(!blend_notice(
            r#"Script: region.putString("notes","ForceBlend=true")"#
        ));
        Ok(())
    }
}
