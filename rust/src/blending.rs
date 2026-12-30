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
    let (min, max) = bounds(body, sections)?;
    let data = fastnbt::nbt!({"min_section":min, "max_section":max});
    let mut changed = body.remove("Heightmaps").is_some();
    changed |= body.remove("isLightOn").is_some();
    if body.get("blending_data") != Some(&data) {
        body.insert("blending_data".into(), data);
        changed = true;
    }
    Ok(changed)
}

fn coordinate(value: &Value) -> Option<i32> {
    match value {
        Value::Byte(y) => Some(i32::from(*y)),
        Value::Short(y) => Some(i32::from(*y)),
        Value::Int(y) => Some(*y),
        Value::Long(y) => i32::try_from(*y).ok(),
        _ => None,
    }
}

/// Minecraft writes one PostProcessing row per build section. The sections
/// list may omit empty terrain or include light data beyond either end.
/// BlendingData's upper bound is exclusive.
fn bounds(body: &Tags, sections: &[Value]) -> Result<(i32, i32)> {
    let mut fallback = (-4, 20);
    let mut terrain: Option<(i32, i32)> = None;
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section for ForceBlend")
        };
        let has_terrain = tags.contains_key("block_states")
            || tags.contains_key("biomes")
            || tags.contains_key("noise_biomes");
        let Some(value) = tags.get("Y") else {
            ensure!(!has_terrain, "terrain section missing Y for ForceBlend");
            continue;
        };
        let y = coordinate(value).context("invalid section Y for ForceBlend")?;
        fallback.0 = fallback.0.min(y);
        fallback.1 = fallback.1.max(y);
        if has_terrain {
            ensure!(i8::try_from(y).is_ok(), "terrain Y outside section range");
            let (low, high) = terrain.get_or_insert((y, y + 1));
            *low = (*low).min(y);
            *high = (*high).max(y + 1);
        }
    }

    let origin = match body.get("yPos") {
        Some(value) => {
            let y = coordinate(value).context("invalid yPos for ForceBlend")?;
            Some(i32::from(
                i8::try_from(y).context("yPos outside section range")?,
            ))
        }
        None => None,
    };
    let rows = match body.get("PostProcessing") {
        Some(Value::List(rows)) if !rows.is_empty() => Some(rows),
        None | Some(Value::List(_)) => None,
        _ => bail!("invalid PostProcessing for ForceBlend"),
    };
    if let (Some(min), Some(rows)) = (origin, rows) {
        ensure!(
            rows.len() <= 256 && rows.iter().all(|row| matches!(row, Value::List(_))),
            "invalid PostProcessing for ForceBlend"
        );
        let end = min + rows.len() as i32;
        ensure!(end <= 128, "ForceBlend height outside section range");
        ensure!(
            terrain.is_none_or(|(low, high)| min <= low && high <= end),
            "terrain outside saved height range for ForceBlend"
        );
        return Ok((min, end));
    }
    let Some((low, high)) = terrain else {
        // Without either a saved range or terrain, retain Java's estimate.
        return Ok(fallback);
    };
    let min = origin.unwrap_or(low.min(-4));
    ensure!(min <= low, "terrain below yPos for ForceBlend");
    Ok((min, high.max(20)))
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
    fn blend_uses_the_saved_range_even_with_light_borders_or_sparse_terrain() -> Result<()> {
        let rows = vec![nbt!([]); 16];
        for min in [-128, -4, 0, 4, 112] {
            let mut chunk = nbt!({
                "DataVersion":5141, "yPos":min, "PostProcessing":rows.clone(),
                "sections":[
                    {"Y": min - 1, "BlockLight":[B;0]},
                    {"Y": min + 3, "block_states":{}},
                    {"Y": min + 16, "SkyLight":[B;0]}
                ]
            });
            let result = edit(chunk.clone(), "ForceBlend=1")?.unwrap();
            let Value::Compound(ref mut tags) = chunk else {
                unreachable!()
            };
            tags.insert(
                "blending_data".into(),
                nbt!({"min_section":min,"max_section":min+16}),
            );
            assert_eq!(result, chunk);
            assert_eq!(edit(result, "ForceBlend=1")?, None);
        }
        Ok(())
    }

    #[test]
    fn tall_blend_includes_the_highest_terrain_section_without_processing_rows() -> Result<()> {
        let root = nbt!({"DataVersion":3465, "yPos":-8, "sections":[
            {"Y":-9i8,"SkyLight":[B;0]}, {"Y":31i8,"biomes":{}}, {"Y":-8i8,"block_states":{}}
        ]});
        let Some(Value::Compound(changed)) = edit(root, "ForceBlend=1")? else {
            unreachable!()
        };
        assert_eq!(
            changed["blending_data"],
            nbt!({"min_section":-8,"max_section":32})
        );
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_or_malformed_inputs() {
        for root in [
            nbt!({"DataVersion":2843,"sections":[]}),
            nbt!({"DataVersion":5141,"yPos":0,"PostProcessing":[[]],"sections":[{"Y":1,"block_states":{}}]}),
            nbt!({"DataVersion":5141,"yPos":0,"sections":[{"Y":-1,"biomes":{}}]}),
            nbt!({"DataVersion":5141,"yPos":127,"PostProcessing":[[],[]],"sections":[]}),
            nbt!({"DataVersion":5141,"sections":[{"Y":128,"block_states":{}}]}),
            nbt!({"DataVersion":5141,"sections":[{"noise_biomes":{}}]}),
            nbt!({"DataVersion":5141,"yPos":0.5,"sections":[]}),
            nbt!({"DataVersion":5141,"yPos":0,"sections":[],"PostProcessing":"bad"}),
            nbt!({"DataVersion":5141,"yPos":0,"sections":[],"PostProcessing":[1]}),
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
