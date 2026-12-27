use super::{edit, get, list, numeric_chunk, read, store};
use anyhow::Result;
use fastnbt::{IntArray, Value, nbt};
use std::fs;

fn map(height: i32) -> Value {
    Value::IntArray(IntArray::new(vec![height; 256]))
}

#[test]
fn empty_sections_clear_the_single_array_across_the_flattening() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for version in [0, 1343, 1451, 1483, 1484, 1631, 2730] {
        let dir = tmp.path().join(version.to_string());
        let src = dir.join("source");
        let dst = dir.join("repair");
        let again = dir.join("again");
        let chunk = |height| {
            let level = nbt!({"xPos":-1,"zPos":0,
                "Sections":[],"HeightMap":map(height),"TerrainPopulated":1i8,"extra":29i64});
            if version == 0 {
                nbt!({"Level":level})
            } else {
                nbt!({"DataVersion":version,"Level":level})
            }
        };
        let original = chunk(64);
        store(&src, "region", original.clone())?;
        edit(&src, &dst, "FixHeightmaps=1")?;
        assert_eq!(read(&src, "region")?, original);
        assert_eq!(read(&dst, "region")?, chunk(0));
        edit(&dst, &again, "FixHeightmaps=1")?;
        let region = "region/r.-1.0.mca";
        assert!(fs::read(dst.join(region))? == fs::read(again.join(region))?);
    }
    Ok(())
}

#[test]
fn deleting_the_last_section_then_repairing_uses_the_original_layout() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (name, original) in [
        ("numeric", numeric_chunk(false, false)),
        (
            "palette",
            nbt!({"DataVersion":2567,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":3i8,"Palette":[{"Name":"minecraft:stone"}]}],
            "HeightMap":map(64)}}),
        ),
    ] {
        let src = tmp.path().join(name);
        let dst = tmp.path().join(format!("{name}-fixed"));
        store(&src, "region", original.clone())?;
        edit(&src, &dst, "DeleteSections=3,FixHeightmaps=true")?;
        let fixed = read(&dst, "region")?;
        let level = get(&fixed, "Level").unwrap();
        assert!(list(level, "Sections").is_empty());
        assert_eq!(get(level, "HeightMap"), Some(&map(0)));
        assert!(get(level, "Heightmaps").is_none());
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn early_palettes_use_light_opacity_and_keep_the_integer_array() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for version in [1451, 1483] {
        let dir = tmp.path().join(version.to_string());
        let src = dir.join("in");
        let fixed = dir.join("fixed");
        let replaced = dir.join("replaced");
        let original = nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":1i8,"Palette":[{"Name":"minecraft:stone"}]},
                        {"Y":3i8,"Palette":[{"Name":"minecraft:glass"}]},
                        {"Y":4i8,"Palette":[{"Name":"minecraft:cave_air"}]}],
            "HeightMap":map(9)}});
        store(&src, "region", original.clone())?;
        edit(&src, &fixed, "FixHeightmaps=1")?;
        edit(&fixed, &replaced, "ReplaceBlocks=glass=stone")?;
        for (dst, expected) in [(&fixed, 32), (&replaced, 64)] {
            let result = read(dst, "region")?;
            let level = get(&result, "Level").unwrap();
            assert_eq!(get(level, "HeightMap"), Some(&map(expected)));
            assert!(get(level, "Heightmaps").is_none());
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn early_generation_without_a_live_map_stays_unchanged() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (version, status) in [(1466, "empty"), (1483, "carved"), (1484, "base")] {
        let dir = tmp.path().join(version.to_string());
        let src = dir.join("in");
        let dst = dir.join("out");
        store(
            &src,
            "region",
            nbt!({"DataVersion":version,"Level":{
            "xPos":-1,"zPos":0,"Status":status,"Sections":[]}}),
        )?;
        edit(&src, &dst, "FixHeightmaps=true")?;
        let region = "region/r.-1.0.mca";
        assert!(fs::read(src.join(region))? == fs::read(dst.join(region))?);
    }
    Ok(())
}

#[test]
fn incomplete_or_ambiguous_blocks_are_never_treated_as_air() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (name, rows) in [
        ("metadata", nbt!([{"Y":2i8,"Data":[B;1]}])),
        ("missing", nbt!([{"Y":2i8,"BlockStates":[L;1]}])),
        (
            "mixed",
            nbt!([
                list(get(&numeric_chunk(false, false),"Level").unwrap(),"Sections")[0].clone(),
                {"Y":4i8,"Palette":[{"Name":"minecraft:stone"}]}
            ]),
        ),
    ] {
        let dir = tmp.path().join(name);
        let src = dir.join("in");
        let dst = dir.join("out");
        let original = nbt!({"DataVersion":1631,"Level":{"xPos":-1,"zPos":0,
            "Sections":rows,"HeightMap":map(64)}});
        store(&src, "region", original.clone())?;
        assert!(edit(&src, &dst, "FixHeightmaps=1").is_err(), "{name}");
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}
