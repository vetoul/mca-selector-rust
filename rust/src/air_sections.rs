//! Missing storage in an existing section range represents ordinary air.
//! Populate it only for an explicit replacement of minecraft:air. The
//! normal replacement pass handles block entities, POIs, ticks and heights.
use super::{Replacements, Tags};
use crate::heights::Span;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{ByteArray, Value, nbt};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Numeric,
    Palette,
    Nested,
}

/// Clearing a modern section leaves its biome grid and any extension tags
/// in place. Only the packed block indices and their palette are replaced.
pub(crate) fn clear_blocks(section: &mut Tags, version: i64) -> Result<bool> {
    ensure!(
        matches!(Layout::storage(section)?, None | Some(Layout::Nested)),
        "cannot clear mixed block storage"
    );
    // Lighting rows and extension-only records have no blocks to clear.
    if !crate::heights::has_terrain(section) {
        return Ok(false);
    }
    write_air(section, version)?;
    Ok(true)
}

fn write_air(section: &mut Tags, version: i64) -> Result<()> {
    let states = section
        .entry("block_states".into())
        .or_insert_with(|| Value::Compound(Tags::new()));
    let Value::Compound(states) = states else {
        bail!("invalid block_states")
    };
    states.remove("data");
    let palette = if version >= 5009 {
        nbt!([{"":"minecraft:air"}])
    } else {
        nbt!([{"Name":"minecraft:air"}])
    };
    states.insert("palette".into(), palette);
    Ok(())
}

impl Layout {
    fn storage(t: &Tags) -> Result<Option<Self>> {
        let numeric = t.contains_key("Blocks");
        let palette = t.contains_key("Palette");
        let nested = t.contains_key("block_states");
        ensure!(
            !numeric || (!palette && !nested),
            "mixed numeric and palette section"
        );
        ensure!(!palette || !nested, "multiple block palettes in section");
        ensure!(
            numeric || !(t.contains_key("Data") || t.contains_key("Add")),
            "block metadata without numeric blocks"
        );
        ensure!(
            palette || !t.contains_key("BlockStates"),
            "packed indices without a palette"
        );
        Ok(if numeric {
            Some(Self::Numeric)
        } else if palette {
            Some(Self::Palette)
        } else if nested {
            Some(Self::Nested)
        } else {
            None
        })
    }

    fn insert(self, tags: &mut Tags, version: i64, pending: bool) -> Result<()> {
        match self {
            Self::Numeric => {
                for (key, size) in [("Blocks", 4096), ("Data", 2048)] {
                    tags.insert(key.into(), Value::ByteArray(ByteArray::new(vec![0; size])));
                }
            }
            Self::Palette => {
                tags.insert("Palette".into(), nbt!([{"Name":"minecraft:air"}]));
            }
            Self::Nested => {
                write_air(tags, version)?;
                // Retain either stored grid. Only supply a default when this
                // section has no biome data for the active generation stage.
                if !tags.contains_key("biomes") {
                    let key = if pending { "noise_biomes" } else { "biomes" };
                    tags.entry(key.into())
                        .or_insert_with(|| nbt!({"palette":["minecraft:plains"]}));
                }
            }
        }
        Ok(())
    }
}

impl Replacements {
    pub(crate) fn prepare_air(&self, body: &mut Tags, version: i64, span: Span) -> Result<()> {
        if self
            .named
            .get("minecraft:air")
            .is_none_or(|rule| rule.identity())
            || crate::legacy::biome_placeholder(body, version)
        {
            return Ok(());
        }
        let key = if body.contains_key("sections") {
            "sections"
        } else {
            "Sections"
        };
        let has_origin = body.contains_key("yPos");
        let pending =
            crate::chunk_status::pending(version, body.get("status").and_then(Value::as_str));
        let Some(Value::List(sections)) = body.get_mut(key) else {
            return Ok(());
        };

        let mut rows = BTreeMap::new();
        let mut layout = None;
        let mut bottom = i32::MAX;
        let mut top = i32::MIN;
        for (index, section) in sections.iter().enumerate() {
            let Value::Compound(tags) = section else {
                bail!("invalid terrain section")
            };
            let y = i32::from(i8::try_from(
                tags.get("Y")
                    .and_then(Value::as_i64)
                    .context("missing section Y")?,
            )?);
            let kind = Layout::storage(tags)?;
            if let Some(kind) = kind {
                ensure!(
                    layout.is_none_or(|previous| previous == kind),
                    "mixed section storage"
                );
                layout = Some(kind);
            }
            // Height markers and light-only boundary sections can lie one
            // section beyond the build limit. Never extend terrain into them.
            if kind.is_some()
                || tags.contains_key("biomes")
                || (pending && tags.contains_key("noise_biomes"))
            {
                bottom = bottom.min(y);
                top = top.max(y);
            }
            ensure!(
                rows.insert(y, (index, kind.is_some())).is_none(),
                "duplicate section Y"
            );
        }
        let layout = layout.unwrap_or(if key == "sections" || version >= 2834 {
            Layout::Nested
        } else if version >= 1451 {
            Layout::Palette
        } else {
            Layout::Numeric
        });

        // 21w06a to 21w14a used variable heights before the temporary
        // return to 256 blocks. Respect verified custom 3D biome grids.
        let fixed = version < 2694 || (2709..2834).contains(&version);
        if (fixed || span.layers.is_some()) && layout != Layout::Nested {
            bottom = span.min;
            top = bottom + span.layers.unwrap_or(16) as i32 - 1;
        } else if has_origin {
            bottom = span.min;
        }
        if bottom > top {
            return Ok(());
        }
        ensure!(
            bottom >= -128 && top <= 127,
            "air replacement outside section range"
        );

        // Append new heights so existing records retain their wire indices,
        // including the element types of nested empty extension lists.
        for y in bottom..=top {
            match rows.get(&y) {
                Some((_, true)) => continue,
                Some(&(i, false)) => {
                    let Value::Compound(tags) = &mut sections[i] else {
                        unreachable!()
                    };
                    layout.insert(tags, version, pending)?;
                }
                None => {
                    let mut tags = Tags::from([("Y".into(), Value::Byte(y as i8))]);
                    layout.insert(&mut tags, version, pending)?;
                    sections.push(Value::Compound(tags));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{operations::Changes, query::get};
    use fastnbt::{IntArray, from_bytes, to_bytes};

    fn apply_air(chunk: Value, rules: &str) -> Result<Option<Value>> {
        let changes = Changes::parse(&format!(r#"ReplaceBlocks="{rules}""#), false)?;
        let bytes = to_bytes(&chunk)?;
        Ok(changes
            .apply(&bytes, "region", (0, 0), None)?
            .map(|out| from_bytes(&out))
            .transpose()?)
    }

    fn rows(root: &Value) -> BTreeMap<i64, &Value> {
        let body = get(root, "Level").unwrap_or(root);
        let Some(Value::List(list)) = get(body, "sections").or_else(|| get(body, "Sections"))
        else {
            panic!("no sections")
        };
        list.iter()
            .map(|row| (get(row, "Y").unwrap().as_i64().unwrap(), row))
            .collect()
    }

    #[test]
    fn missing_storage_keeps_biomes_and_leaves_boundary_markers_alone() -> Result<()> {
        let biomes = nbt!({"palette":["mod:coast"],"other":17});
        let original = nbt!({"DataVersion":3465, "yPos":-2, "sections":[
            {"Y":3i8, "SkyLight":[B;7]},
            {"Y":1i8, "biomes":biomes.clone(), "marker":"keep"},
            {"Y":0i8, "block_states":{"palette":[{"Name":"minecraft:stone"}]}},
            {"Y":-3i8, "BlockLight":[B;5]}
        ]});
        let changed = apply_air(original.clone(), "air=glass,glass=dirt")?.unwrap();
        let result = rows(&changed);
        assert_eq!(
            result.keys().copied().collect::<Vec<_>>(),
            [-3, -2, -1, 0, 1, 3]
        );
        for (y, row) in &result {
            if matches!(y, -3 | 3) {
                assert!(get(row, "block_states").is_none());
                continue;
            }
            let name = if *y == 0 {
                "minecraft:stone"
            } else {
                "minecraft:glass"
            };
            assert_eq!(
                get(row, "block_states"),
                Some(&nbt!({"palette":[{"Name":name}]}))
            );
        }
        assert_eq!(get(result[&1], "biomes"), Some(&biomes));
        assert_eq!(get(result[&1], "marker"), Some(&nbt!("keep")));
        assert!(apply_air(original.clone(), "cave_air=stone")?.is_none());
        let other = apply_air(original, "air=air,stone=dirt")?.unwrap();
        assert_eq!(rows(&other).len(), 4);
        Ok(())
    }

    #[test]
    fn pending_noise_grids_bound_air_replacement_until_conversion() -> Result<()> {
        let desert = nbt!({"palette":["minecraft:desert"], "mod":17});
        for (version, status, active) in [
            (5141, "minecraft:noise_biomes", true),
            (5116, "noise_biomes", true),
            (5141, "minecraft:full", false),
            (5115, "noise_biomes", false),
        ] {
            let original = nbt!({"DataVersion":version, "status":status, "yPos":0, "sections":[
                {"Y":0i8, "noise_biomes": desert.clone()},
                {"Y":2i8, "noise_biomes": desert.clone()},
                {"Y":3i8, "SkyLight":[B;7]}
            ]});
            let changed = apply_air(original, "air=glass")?;
            if !active {
                assert!(changed.is_none());
                continue;
            }
            let changed = changed.unwrap();
            let result = rows(&changed);
            assert_eq!(result.len(), 4);
            for y in 0..=2 {
                let expected = if y == 1 {
                    nbt!({"palette":["minecraft:plains"]})
                } else {
                    desert.clone()
                };
                assert_eq!(get(result[&y], "noise_biomes"), Some(&expected));
                assert_eq!(
                    get(result[&y], "block_states"),
                    Some(&nbt!({"palette":[{"":"minecraft:glass"}]}))
                );
            }
            // Changing blocks invalidates lighting, but the boundary
            // marker must not become a new terrain section.
            assert_eq!(result[&3], &nbt!({"Y":3i8}));
        }
        Ok(())
    }

    #[test]
    fn missing_biomes_do_not_limit_snapshot_air_fills_to_stored_sections() -> Result<()> {
        let chunk = nbt!({"DataVersion":2694,"Level":{
            "yPos":-4,"Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:stone"}]}],
            "PostProcessing":vec![nbt!([]);24]
        }});
        let filled = apply_air(chunk, "air=glass")?.unwrap();
        assert!(get(get(&filled, "Level").unwrap(), "Biomes").is_none());
        let stored = rows(&filled);
        assert!(stored.keys().copied().eq(-4..20));
        for (y, row) in stored {
            let name = if y == 0 {
                "minecraft:stone"
            } else {
                "minecraft:glass"
            };
            assert_eq!(get(row, "Palette"), Some(&nbt!([{"Name":name}])));
        }
        Ok(())
    }

    #[test]
    fn a_verified_custom_biome_grid_sets_limits_for_classic_palettes() -> Result<()> {
        let original = nbt!({"DataVersion":2730,"Level":{
            "yPos":-2,"Biomes":IntArray::new(vec![0;4*64]),"Sections":[{"Y":0i8}]
        }});
        let result = apply_air(original, "air=stone")?.unwrap();
        let sections = rows(&result);
        assert_eq!(sections.keys().copied().collect::<Vec<_>>(), [-2, -1, 0, 1]);
        for row in sections.values() {
            assert_eq!(
                get(row, "Palette"),
                Some(&nbt!([{"Name":"minecraft:stone"}]))
            );
            assert!(
                matches!(get(row,"BlockStates"),Some(Value::LongArray(words)) if words.len()==256)
            );
        }
        Ok(())
    }

    #[test]
    fn air_fill_rejects_conflicts_and_does_not_invent_a_world_height() -> Result<()> {
        for sections in [
            nbt!([{"Y":0i8},{"Y":0i8}]),
            nbt!([{"Y":0i8,"Data":[B;0]}]),
            nbt!([{"Y":0i8,"BlockStates":[L;0]}]),
            nbt!([{"Y":0i8,"block_states":{"data":[L;0]}}]),
            nbt!([{"Y":0i8,"block_states":{},"Palette":[]}]),
            nbt!([{"Y":0i8,"block_states":{}},{"Y":1i8,"Blocks":[B;1]}]),
            nbt!([{"Y":128}]),
            nbt!([{"block_states":{}}]),
        ] {
            let chunk = nbt!({"DataVersion":3465,"yPos":0,"sections":sections});
            assert!(apply_air(chunk, "air=glass").is_err());
        }
        for sections in [nbt!([]), nbt!([{"Y":-5i8,"SkyLight":[B;0]},{"Y":20i8}])] {
            let chunk = nbt!({"DataVersion":3465,"yPos":-4,"sections":sections});
            assert!(apply_air(chunk, "air=glass")?.is_none());
        }
        Ok(())
    }
}
