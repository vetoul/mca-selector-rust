use super::{edit, get, list, read, store};
use anyhow::Result;
use fastnbt::{LongArray, Value, nbt};

fn queue(rows: usize, row: usize, updates: &[i16]) -> Vec<Value> {
    let mut result = vec![nbt!([]); rows];
    result[row] = Value::List(updates.iter().copied().map(Value::Short).collect());
    result
}

#[test]
fn packed_ticks_follow_the_original_position_and_preserve_other_queues() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    // x=2, y=3, z=4 has block index 0x342 but tick coordinate 0x432.
    let mut words = vec![0i64; 256];
    for index in [0, 0x342, 0xfff] {
        words[index / 16] |= 1 << (index % 16 * 4);
    }
    let mut ticks = queue(16, 3, &[0, 0x432, 0x342, 0x432, 0x433, 0x342, 0xfff]);
    ticks[4] = nbt!([0x432i16]);
    let kept = nbt!({"x":-14,"y":52,"z":3,"i":"gravel","t":20});
    let original = nbt!({"DataVersion":2586,"Level":{"xPos":-1,"zPos":0,"Status":"features",
        "Sections":[{"Y":3i8,"Palette":[{"Name":"minecraft:gravel"},{"Name":"minecraft:sand"}],
            "BlockStates":LongArray::new(words)}],
        "ToBeTicked":ticks.clone(),"LiquidsToBeTicked":ticks.clone(),"PostProcessing":ticks.clone(),
        "TileTicks":[{"x":-14,"y":51,"z":4,"i":"sand","t":12},kept.clone()] }});
    store(&src, "region", original.clone())?;
    edit(&src, &dst, "ReplaceBlocks=sand=stone")?;
    let result = read(&dst, "region")?;
    let body = get(&result, "Level").unwrap();
    assert_eq!(list(body, "TileTicks"), &[kept]);
    assert_eq!(list(body, "PostProcessing"), ticks);
    ticks[3] = nbt!([0x342i16, 0x433i16, 0x342i16]);
    for key in ["ToBeTicked", "LiquidsToBeTicked"] {
        assert_eq!(list(body, key), ticks);
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn packed_ticks_keep_compatible_block_and_water_updates_independently() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    // A 21w08b protochunk has 24 rows starting at section -4, without yPos.
    let mut updates = queue(24, 2, &[0, 1, 2, 3, 4]);
    updates[0] = nbt!([1i16]);
    let mut data = vec![0i64; 256];
    data[0] = 0x43210;
    let original = nbt!({"DataVersion":2698,"Level":{"xPos":-1,"zPos":0,"Status":"features",
        "Sections":[{"Y":-2i8,"Palette":[
            {"Name":"minecraft:oak_button","Properties":{"face":"wall","facing":"east","powered":"true"}},
            {"Name":"minecraft:lantern","Properties":{"hanging":"false","waterlogged":"true"}},
            {"Name":"minecraft:lantern","Properties":{"hanging":"false","waterlogged":"false"}},
            {"Name":"minecraft:water","Properties":{"level":"2"}},
            {"Name":"minecraft:dirt"}],"BlockStates":LongArray::new(data)}],
        "ToBeTicked":updates.clone(),"LiquidsToBeTicked":updates.clone(),"PostProcessing":vec![nbt!([]);24]}});
    store(&src, "region", original)?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="oak_button=stone_button,lantern=soul_lantern,water=stone""#,
    )?;
    let result = read(&dst, "region")?;
    let body = get(&result, "Level").unwrap();
    updates[2] = nbt!([0i16, 4i16]);
    assert_eq!(list(body, "ToBeTicked"), updates);
    updates[2] = nbt!([1i16, 4i16]);
    assert_eq!(list(body, "LiquidsToBeTicked"), updates);
    Ok(())
}

#[test]
fn last_wrapped_palettes_use_the_dimension_floor_for_ticks_and_heights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (rows, row, floor) in [(16, 0, 0), (24, 4, -4)] {
        let path = tmp.path().join(rows.to_string());
        let src = path.join("src");
        let dst = path.join("dst");
        // Both dimensions store section 0. The shorter tick queue and
        // sparse terrain cannot distinguish them. PostProcessing can.
        let mut ticks = queue(6, 0, &[0, 4095]);
        ticks[4] = nbt!([1i16, 4094i16]);
        let chunk = nbt!({"DataVersion":2840,"Level":{"xPos":-1,"zPos":0,
            "Status":"full","Sections":[{"Y":0i8,
                "block_states":{"palette":[{"Name":"minecraft:sand"}]},
                "biomes":{"palette":["minecraft:plains"]}}],
            "PostProcessing":vec![nbt!([]);rows],
            "ToBeTicked":ticks.clone(),"LiquidsToBeTicked":ticks.clone()}});
        store(&src, "region", chunk)?;
        edit(&src, &dst, "ReplaceBlocks=sand=stone,FixHeightmaps=true")?;
        let fixed = read(&dst, "region")?;
        let level = get(&fixed, "Level").unwrap();
        ticks[row] = nbt!([]);
        for name in ["ToBeTicked", "LiquidsToBeTicked"] {
            assert_eq!(list(level, name), ticks);
        }
        let maps = get(level, "Heightmaps").unwrap();
        let Some(Value::LongArray(surface)) = get(maps, "WORLD_SURFACE") else {
            panic!("no surface")
        };
        assert_eq!(surface[0] & 511, (1 - floor) * 16);
    }
    Ok(())
}

#[test]
fn biome_only_bounds_pin_a_shifted_dimension_before_tick_cleanup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    let mut ticks = queue(24, 4, &[0]);
    ticks[8] = nbt!([0i16]);
    let biome = nbt!({"palette":["minecraft:plains"]});
    let chunk = nbt!({"DataVersion":2840,"Level":{"xPos":-1,"zPos":0,"Status":"surface",
        "Sections":[{"Y":-8i8,"biomes":biome.clone()},
          {"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:sand"}]}},
          {"Y":15i8,"biomes":biome},{"Y":16i8,"SkyLight":[B;0i8]}],
        "PostProcessing":vec![nbt!([]);24],"ToBeTicked":ticks.clone()}});
    store(&src, "region", chunk)?;
    edit(&src, &dst, "ReplaceBlocks=sand=stone")?;
    let fixed = read(&dst, "region")?;
    let level = get(&fixed, "Level").unwrap();
    ticks[8] = nbt!([]);
    assert_eq!(list(level, "ToBeTicked"), ticks);
    assert!(get(level, "Heightmaps").is_none());
    Ok(())
}

#[test]
fn packed_ticks_use_root_version_then_fall_back_to_level() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (n, (root, nested)) in [(None, 2586), (Some(2586), 2844)].into_iter().enumerate() {
        let path = tmp.path().join(n.to_string());
        let src = path.join("src");
        let dst = path.join("dst");
        let mut chunk = nbt!({"Level":{"DataVersion":nested,"xPos":-1,"zPos":0,"Status":"surface",
            "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:sand"}]}],
            "ToBeTicked":[[0i16]]}});
        if let Some(version) = root
            && let Value::Compound(tags) = &mut chunk
        {
            tags.insert("DataVersion".into(), Value::Int(version));
        }
        store(&src, "region", chunk)?;
        edit(&src, &dst, "ReplaceBlocks=sand=stone")?;
        let fixed = read(&dst, "region")?;
        let level = get(&fixed, "Level").unwrap();
        assert_eq!(list(level, "ToBeTicked"), &[nbt!([])]);
    }
    Ok(())
}

#[test]
fn a_sparse_tick_queue_cannot_identify_a_custom_dimension_floor() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    let chunk = nbt!({"DataVersion":2730,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:sand"}]}],
        "LiquidsToBeTicked":[[],[],[1i16]]}});
    store(&src, "region", chunk.clone())?;
    let err = edit(&src, &dst, "ReplaceBlocks=sand=stone").unwrap_err();
    assert!(
        format!("{err:#}").contains("cannot locate LiquidsToBeTicked"),
        "{err:#}"
    );
    assert!(!dst.exists());
    assert_eq!(read(&src, "region")?, chunk);
    Ok(())
}

#[test]
fn invalid_packed_ticks_do_not_publish_an_edit_or_block_unrelated_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (i, row) in [nbt!([4096i16]), nbt!([-1i16]), nbt!([1i32]), nbt!(5i32)]
        .into_iter()
        .enumerate()
    {
        let path = tmp.path().join(i.to_string());
        let src = path.join("src");
        let dst = path.join("dst");
        let chunk = nbt!({"DataVersion":2586,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:sand"}]}],
            "ToBeTicked":[row]}});
        store(&src, "region", chunk.clone())?;
        let err = edit(&src, &dst, "ReplaceBlocks=sand=stone").unwrap_err();
        assert!(format!("{err:#}").contains("ToBeTicked"), "{err:#}");
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, chunk);
        edit(&src, &dst, "ReplaceBlocks=water=stone")?;
        assert_eq!(read(&dst, "region")?, chunk);
    }
    Ok(())
}
