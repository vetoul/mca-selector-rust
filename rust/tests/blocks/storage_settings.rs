//! End-to-end settings changes through the staged region writer.
use super::*;
use fastnbt::ByteArray;

const HONEY: &str = r#"ReplaceBlocks="bee_nest={Name:bee_nest,Properties:{honey_level:'0'}}""#;

fn chunk(level: &str, top: i64) -> Value {
    let mut words = vec![0; 256];
    // First block is air. The nest and a stone neighbor are at X=-15 and -14.
    words[0] = 0x210;
    let mut heights = vec![0; 37];
    heights[0] = (top << 9) | (65 << 18);
    let map = LongArray::new(heights);
    nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,"Status":"minecraft:full",
          "Heightmaps":{"WORLD_SURFACE":map.clone(),"OCEAN_FLOOR":map.clone(),
            "MOTION_BLOCKING":map.clone(),"MOTION_BLOCKING_NO_LEAVES":map},
          "isLightOn":1i8,
          "sections":[{"Y":0i8,"SkyLight":ByteArray::new(vec![-1;2048]),
            "BlockLight":ByteArray::new(vec![0;2048]),
            "block_states":{"palette":[{"Name":"minecraft:air"},
                {"Name":"minecraft:bee_nest","Properties":{"honey_level":level,"facing":"west"}},
                {"Name":"minecraft:stone"}],"data":LongArray::new(words)}}],
          "block_ticks":[{"i":"minecraft:bee_nest","x":-15,"y":0,"z":0,"t":6,"p":1}],
          "block_entities":[{"id":"minecraft:beehive","x":-15,"y":0,"z":0,
            "Bees":[{"EntityData":{"id":"minecraft:bee","HasNectar":1i8},"TicksInHive":45}]}]})
}

fn rewrite(input: &Value, fields: &str) -> Result<Value> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("out");
    store(&src, "region", input.clone())?;
    edit(&src, &dst, fields)?;
    assert_eq!(read(&src, "region")?, *input);
    read(&dst, "region")
}

#[test]
fn resetting_honey_preserves_maps_light_bees_and_updates() -> Result<()> {
    let original = chunk("5", 65);
    let changed = rewrite(&original, HONEY)?;
    assert_eq!(changed, chunk("0", 65));
    assert_eq!(rewrite(&changed, HONEY)?, changed);
    assert_eq!(rewrite(&changed, &HONEY.replace("'0'", "'5'"))?, original);
    Ok(())
}

#[test]
fn missing_and_short_maps_are_repaired_and_explicit_requests_still_win() -> Result<()> {
    let mut input = chunk("5", 65);
    let Value::Compound(tags) = &mut input else {
        unreachable!()
    };
    tags.remove("Heightmaps");
    assert_eq!(rewrite(&input, HONEY)?, chunk("0", 65));

    let mut short = chunk("5", 65);
    let Value::Compound(tags) = &mut short else {
        unreachable!()
    };
    let Some(Value::Compound(maps)) = tags.get_mut("Heightmaps") else {
        unreachable!()
    };
    maps.insert(
        "OCEAN_FLOOR".into(),
        Value::LongArray(LongArray::new(vec![0; 36])),
    );
    assert_eq!(rewrite(&short, HONEY)?, chunk("0", 65));

    let stale = chunk("5", 3);
    assert_eq!(
        rewrite(&stale, &format!("{HONEY},FixHeightmaps=true"))?,
        chunk("0", 65)
    );
    let dark = rewrite(&stale, &format!("{HONEY},RemoveLightingInfo=true"))?;
    assert_eq!(get(&dark, "isLightOn").and_then(Value::as_i64), Some(0));
    let section = &list(&dark, "sections")[0];
    assert!(get(section, "SkyLight").is_none() && get(section, "BlockLight").is_none());
    Ok(())
}

#[test]
fn mixed_changes_repair_heights_without_removing_neighbor_updates() -> Result<()> {
    let input = chunk("5", 65);
    let changed = rewrite(
        &input,
        r#"ReplaceBlocks="bee_nest={Name:bee_nest,Properties:{honey_level:'0'}},stone=air""#,
    )?;
    let maps = get(&changed, "Heightmaps").unwrap();
    let Some(Value::LongArray(surface)) = get(maps, "WORLD_SURFACE") else {
        unreachable!()
    };
    assert_eq!(surface[0], 65 << 9);
    assert_eq!(
        get(&changed, "block_entities"),
        get(&input, "block_entities")
    );
    assert_eq!(get(&changed, "block_ticks"), get(&input, "block_ticks"));
    assert!(get(&changed, "isLightOn").is_none());
    assert!(get(&list(&changed, "sections")[0], "SkyLight").is_none());
    Ok(())
}

#[test]
fn rotating_a_lit_furnace_does_not_extinguish_it_or_discard_lighting() -> Result<()> {
    let state = |face: &str| {
        nbt!({"DataVersion":5141,"xPos":-1,"zPos":0,"yPos":-4,"isLightOn":1i8,
        "sections":[{"Y":0i8,"BlockLight":ByteArray::new(vec![-1;2048]),
        "block_states":{"palette":[{"id":"minecraft:furnace","properties":{"lit":"true","facing":face}}]}}]})
    };
    let rotated = rewrite(
        &state("west"),
        r#"ReplaceBlocks="furnace={Name:furnace,Properties:{facing:south}}""#,
    )?;
    let mut expected = state("south");
    let Value::Compound(tags) = &mut expected else {
        unreachable!()
    };
    // A full section at Y=0 has top 16, or 80 blocks above the minimum.
    let mut cells = vec![0i64; 37];
    for i in 0..256 {
        cells[i / 7] |= 80 << (9 * (i % 7));
    }
    let heights = LongArray::new(cells);
    tags.insert(
        "Heightmaps".into(),
        nbt!({"WORLD_SURFACE":heights.clone(),"OCEAN_FLOOR":heights.clone(),
        "MOTION_BLOCKING":heights.clone(),"MOTION_BLOCKING_NO_LEAVES":heights}),
    );
    assert_eq!(rotated, expected);
    let off = rewrite(
        &rotated,
        r#"ReplaceBlocks="furnace={Name:furnace,Properties:{lit:'false'}}""#,
    )?;
    assert!(get(&list(&off, "sections")[0], "BlockLight").is_none());
    assert!(get(&off, "isLightOn").is_none());
    Ok(())
}

#[test]
fn same_kind_storage_edits_preserve_light_across_both_formats() -> Result<()> {
    for (kind, property, old, new) in [
        ("beehive", "facing", "north", "south"),
        ("barrel", "open", "false", "true"),
        ("hopper", "enabled", "true", "false"),
        ("brewing_stand", "has_bottle_1", "false", "true"),
        ("smoker", "facing", "north", "east"),
        ("blast_furnace", "facing", "north", "east"),
    ] {
        let rule =
            format!(r#"ReplaceBlocks="{kind}={{Name:{kind},Properties:{{{property}:'{new}'}}}}""#);
        for compact in [false, true] {
            let saved = |value: &str| {
                let name = format!("minecraft:{kind}");
                let props =
                    Value::Compound([(property.to_owned(), Value::String(value.into()))].into());
                let state = if compact {
                    nbt!({"id":name,"properties":props})
                } else {
                    nbt!({"Name":name,"Properties":props})
                };
                nbt!({"DataVersion":if compact {5141} else {3465},"xPos":-1,"zPos":0,"yPos":-4,
                    "isLightOn":1i8,"sections":[{"Y":0i8,"SkyLight":ByteArray::new(vec![0;2048]),
                    "block_states":{"palette":[state]}}]})
            };
            let output = rewrite(&saved(old), &rule)?;
            assert_eq!(get(&output, "isLightOn"), Some(&Value::Byte(1)));
            assert_eq!(
                list(&output, "sections"),
                list(&saved(new), "sections"),
                "{kind}"
            );
        }
    }
    Ok(())
}

#[test]
fn keeping_valid_maps_allows_an_unclassified_neighbor_but_repair_remains_strict() -> Result<()> {
    let input = |level| {
        let Value::Compound(mut tags) = chunk(level, 65) else {
            unreachable!()
        };
        let Some(Value::List(sections)) = tags.get_mut("sections") else {
            unreachable!()
        };
        sections.push(nbt!({"Y":1i8,"block_states":{"palette":[{"Name":"mod:unknown"}]}}));
        Value::Compound(tags)
    };
    let original = input("5");
    assert_eq!(rewrite(&original, HONEY)?, input("0"));
    let error = rewrite(&original, &format!("{HONEY},FixHeightmaps=true")).unwrap_err();
    assert!(
        matches!(error.downcast_ref::<UnknownHeightBlock>(), Some(UnknownHeightBlock::Named(name)) if name=="mod:unknown")
    );
    Ok(())
}

#[test]
fn storage_patch_still_checks_the_last_index_before_publishing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("out");
    let mut bad = vec![0; 256];
    bad[255] = i64::MIN;
    let input = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"sections":[{"Y":0i8,
       "block_states":{"palette":[{"Name":"minecraft:bee_nest","Properties":{"honey_level":"5"}}],
        "data":LongArray::new(bad)}}]});
    store(&src, "region", input.clone())?;
    let error = edit(&src, &dst, HONEY).unwrap_err();
    assert!(
        format!("{error:#}").contains("invalid packed block index"),
        "{error:#}"
    );
    assert!(!dst.exists());
    assert_eq!(read(&src, "region")?, input);
    Ok(())
}
