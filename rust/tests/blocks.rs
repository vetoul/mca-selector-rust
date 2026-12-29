use anyhow::Result;
use fastnbt::{LongArray, Value, nbt};
use mca_selector::{
    changes::UnknownHeightBlock,
    operations::{Changes, Edit, apply},
    query::get,
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

#[path = "blocks/banners.rs"]
mod banners;
#[path = "blocks/command_modes.rs"]
mod command_modes;
#[path = "blocks/doors.rs"]
mod doors;
#[path = "blocks/heads.rs"]
mod heads;
#[path = "blocks/legacy_heights.rs"]
mod legacy_heights;
#[path = "blocks/notes.rs"]
mod notes;
#[path = "blocks/pistons.rs"]
mod pistons;
#[path = "blocks/pots.rs"]
mod pots;
#[path = "blocks/storage_settings.rs"]
mod storage_settings;
#[path = "blocks/structure_modes.rs"]
mod structure_modes;

fn store(src: &Path, layer: &str, root: Value) -> Result<()> {
    let dir = src.join(layer);
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.-1.0.mca"))?;
    writer.push(31, 1234, &encode(&fastnbt::to_bytes(&root)?)?)?;
    writer.finish()
}
fn read(dst: &Path, layer: &str) -> Result<Value> {
    let mut reader = Reader::open(&dst.join(layer), Region(-1, 0))?;
    let mut data = vec![];
    reader.decode(31, &mut vec![], &mut data)?;
    assert_eq!(reader.slots[31].timestamp, 1234);
    Ok(fastnbt::from_bytes(&data)?)
}
fn edit(src: &Path, dst: &Path, fields: &str) -> Result<()> {
    let mut selection = Selection::default();
    selection.set(-1, 0, true);
    apply(
        &World::open(src)?,
        &selection,
        Edit::Change(&Changes::parse(fields, false)?),
        dst,
    )
}
fn list<'a>(tag: &'a Value, k: &str) -> &'a [Value] {
    let Some(Value::List(values)) = get(tag, k) else {
        panic!("no list {k}")
    };
    values
}
fn numeric_chunk(mod_id: bool, truncated: bool) -> Value {
    use fastnbt::ByteArray;
    let mut blocks = vec![1i8; 4096];
    blocks[3840] = 35;
    blocks[3841] = 35;
    let mut data = vec![0i8; 2048];
    data[1920] = 0xbeu8 as i8;
    data[1921] = 0x10;
    if truncated {
        data.pop();
    }
    let mut add = vec![0i8; 2048];
    if mod_id {
        add[1921] = 1;
    }
    let mut biomes = vec![1i8; 256];
    biomes[31] = 129u8 as i8;
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(blocks),
            "Data":ByteArray::new(data),"Add":ByteArray::new(add),"BlockLight":[B;1]}],
        "Biomes":ByteArray::new(biomes),"HeightMap":fastnbt::IntArray::new(vec![0;256]),
        "TileTicks":[{"x":-16,"y":63,"z":0},{"x":-15,"y":63,"z":0}]}})
}

#[test]
fn legacy_replacements_distinguish_similar_materials_and_write_valid_targets() -> Result<()> {
    use fastnbt::ByteArray;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("output");
    let mut ids = vec![0i8; 4096];
    let mut data = vec![0i8; 2048];
    // Each pair used to share a rule even though the modern names differ.
    // Exercise both source lookup and target metadata in the same pass.
    ids[..12].copy_from_slice(&[1, 43, 50, 50, 75, 76, 99, 100, 17, 17, 44, 126]);
    data[..6].copy_from_slice(&[0x80u8 as i8, 0x25, 0x53, 0x1au8 as i8, 0xc4u8 as i8, 0x02]);
    let old = nbt!({"DataVersion": 1343, "Level": {"xPos": -1, "zPos": 0,
        "Sections":[{"Y": 2i8, "Blocks": ByteArray::new(ids), "Data": ByteArray::new(data)}]}});
    store(&src, "region", old.clone())?;
    let rules = [
        "stone=smooth_stone",
        "smooth_stone=stone",
        "torch=wall_torch",
        "wall_torch=torch",
        "redstone_wall_torch=redstone_torch",
        "redstone_torch=redstone_wall_torch",
        "mushroom_stem=red_mushroom_block",
        "red_mushroom_block=mushroom_stem",
        "oak_log=oak_wood",
        "oak_wood=oak_log",
        "petrified_oak_slab=oak_slab",
        "oak_slab=petrified_oak_slab",
    ];
    edit(
        &src,
        &dst,
        &format!(r#"ReplaceBlocks="{}""#, rules.join(",")),
    )?;
    let new = read(&dst, "region")?;
    let section = &list(get(&new, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(data)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(
        &ids[..12],
        &[43, 1, 50, 50, 76, 76, 100, 99, 17, 17, 126, 44]
    );
    assert_eq!(&data[..6], &[8, 0x51, 0x15, 0xa1u8 as i8, 12, 0x20]);
    assert!(ids[12..].iter().chain(&data[6..]).all(|&b| b == 0));
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn numeric_height_repair_distinguishes_unassigned_ids_from_structure_blocks() -> Result<()> {
    use fastnbt::{ByteArray, IntArray};

    let root = tempfile::tempdir()?;
    for id in [253u8, 254, 255] {
        for covered in [false, true] {
            let dir = root.path().join(format!("{id}-{covered}"));
            let src = dir.join("input");
            let mut blocks = vec![0i8; 4096];
            blocks[0] = 1;
            blocks[512] = id as i8;
            if covered {
                blocks[768] = 1;
            }
            let original = nbt!({"DataVersion":1343, "Level":{"xPos":-1, "zPos":0,
                "HeightMap":IntArray::new(vec![0; 256]),
                "Sections":[{"Y":3i8, "Blocks":ByteArray::new(blocks), "Data":ByteArray::new(vec![0; 2048])}]}});
            store(&src, "region", original.clone())?;
            for (name, field) in [
                ("repair", "FixHeightmaps=true"),
                ("change", "ReplaceBlocks=stone=dirt"),
            ] {
                let dst = dir.join(name);
                let result = edit(&src, &dst, field);
                if !covered && id != 255 {
                    let failure = result.unwrap_err();
                    assert_eq!(
                        failure.downcast_ref::<UnknownHeightBlock>(),
                        Some(&UnknownHeightBlock::Numeric(u16::from(id)))
                    );
                    let error = format!("{failure:#}");
                    assert!(
                        error.contains("chunk (-1, 0)")
                            && error.contains("opacity")
                            && error.contains(&id.to_string()),
                        "{error}"
                    );
                    assert!(!dst.exists());
                } else {
                    result?;
                    let out = read(&dst, "region")?;
                    let mut heights = vec![0; 256];
                    heights[0] = if covered { 52 } else { 51 };
                    assert_eq!(
                        get(get(&out, "Level").unwrap(), "HeightMap"),
                        Some(&Value::IntArray(IntArray::new(heights)))
                    );
                }
                assert_eq!(read(&src, "region")?, original);
            }
        }
    }
    Ok(())
}

#[test]
fn numeric_light_heights_use_opacity_for_snow_webs_and_translucent_blocks() -> Result<()> {
    use fastnbt::{ByteArray, IntArray};

    let root = tempfile::tempdir()?;
    let src = root.path().join("input");
    let mut blocks = vec![0i8; 4096];
    blocks[..256].fill(1);
    blocks[255] = 3; // Dirt for an unrelated replacement at the same height.
    for id in [10u8, 11, 30, 36, 78, 90, 112, 118, 122, 165, 166, 219, 234] {
        blocks[3840 + usize::from(id)] = id as i8;
    }
    let original = nbt!({"DataVersion":1343, "Level":{"xPos":-1, "zPos":0,
        "HeightMap":IntArray::new(vec![7; 256]),
        "Sections":[{"Y":4i8, "Blocks":ByteArray::new(blocks), "Data":ByteArray::new(vec![0; 2048])}]}});
    store(&src, "region", original.clone())?;
    let mut expected = vec![65; 256];
    expected[30] = 80; // Cobwebs attenuate light.
    expected[112] = 80; // Nether bricks are opaque.
    for (name, field) in [
        ("repair", "FixHeightmaps=true"),
        ("change", "ReplaceBlocks=dirt=stone"),
    ] {
        let dst = root.path().join(name);
        edit(&src, &dst, field)?;
        let result = read(&dst, "region")?;
        let level = get(&result, "Level").unwrap();
        assert_eq!(
            get(level, "HeightMap"),
            Some(&Value::IntArray(IntArray::new(expected.clone()))),
            "{name}"
        );
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn grouped_single_slabs_keep_height_and_explicit_halves_can_move() -> Result<()> {
    use fastnbt::ByteArray;
    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let dst = root.path().join("result");
    let mut ids = vec![0i8; 4096];
    let mut meta = vec![0i8; 2048];
    // Lower spruce / upper dark oak, upper / lower red sandstone,
    // upper brick / lower cobblestone, unused wood metadata / air.
    ids[..7].copy_from_slice(&[126, 126, -74, -74, 44, 44, 126]);
    meta[..4].copy_from_slice(&[0xd1u8 as i8, 0x08, 0x3c, 6]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(meta)}]}});
    store(&src, "region", old.clone())?;
    edit(
        &src,
        &dst,
        concat!(
            r#"ReplaceBlocks="wooden_slab=brick_slab,stone_slab2=purpur_slab,"#,
            r#"brick_slab_top=oak_slab,cobblestone_slab=oak_slab_top""#
        ),
    )?;
    let result = read(&dst, "region")?;
    let section = &list(get(&result, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(meta)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&ids[..7], &[44, 44, -51, -51, 126, 126, 126]);
    assert_eq!(&meta[..4], &[0xc4u8 as i8, 0x08, 0x80u8 as i8, 6]);
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn double_slabs_keep_their_height_but_smooth_blocks_use_the_target_default() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::overlay::{Metric, Overlay};

    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let dst = root.path().join("result");
    let mut ids = vec![0i8; 4096];
    let mut meta = vec![0i8; 2048];
    // Stone/smooth stone, quartz/smooth quartz, spruce/dark oak,
    // red/smooth red sandstone, purpur/stone top, petrified oak top/double.
    ids[..12].copy_from_slice(&[43, 43, 43, 43, 125, 125, -75, -75, -52, 44, 44, 43]);
    // Pair seamless and ordinary brick doubles, then switch a seamless
    // cobblestone double to quartz and a lower birch slab to an upper.
    ids[12..16].copy_from_slice(&[43, 43, 43, 126]);
    meta[6..8].copy_from_slice(&[0xc4u8 as i8, 0x2b]);
    meta[..6].copy_from_slice(&[
        0x80u8 as i8,
        0xf7u8 as i8,
        0x51,
        0x80u8 as i8,
        0x80u8 as i8,
        0xaau8 as i8,
    ]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(meta)}]}});
    store(&src, "region", old.clone())?;
    let count = |name: &str| -> Result<i64> {
        Ok(Overlay::preset(Metric::Blocks)
            .with_data(name)?
            .read(&src, Region(-1, 0))?[31])
    };
    for name in [
        "stone_slab",
        "stone_slab_top",
        "smooth_stone",
        "quartz_slab",
        "smooth_quartz",
        "spruce_slab",
        "dark_oak_slab",
        "red_sandstone_slab",
        "smooth_red_sandstone",
        "purpur_slab",
        "petrified_oak_slab_top",
        "petrified_oak_slab",
    ] {
        assert_eq!(count(name)?, 1, "{name}");
    }
    edit(
        &src,
        &dst,
        concat!(
            r#"ReplaceBlocks="stone_slab=smooth_quartz,smooth_quartz=quartz_slab,"#,
            "spruce_slab=oak_slab,smooth_red_sandstone=purpur_slab,petrified_oak_slab=stone_slab,",
            "brick_slab=stone_brick_slab,cobblestone_slab=quartz_slab,",
            r#"birch_slab=purpur_slab_top""#
        ),
    )?;
    let result = read(&dst, "region")?;
    let section = &list(get(&result, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(meta)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(
        &ids[..12],
        // Smooth quartz and smooth red sandstone use the single slab default.
        // Spruce and petrified oak are doubles. Their replacements stay full.
        &[43, 43, 43, 44, 125, 125, -75, -51, -52, 44, 44, 43]
    );
    assert_eq!(&meta[..6], &[0x8fu8 as i8, 0x77, 0x50, 0, 0x80u8 as i8, 10]);
    assert_eq!(&ids[12..16], &[43, 43, 43, -51]);
    assert_eq!(&meta[6..8], &[0xd5u8 as i8, 0x87u8 as i8]);
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn numeric_ids_biomes_filter_overlay_and_edit_roundtrip() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("result");
    let old = numeric_chunk(false, false);
    store(&src, "region", old.clone())?;
    let world = World::open(&src)?;
    for (q, n) in [
        ("Biome contains plains", 1),
        ("Biome contains 129", 1),
        ("Biome = \"plains,sunflower_plains\"", 1),
        ("Biome contains forest", 0),
        ("Palette = \"stone,granite,blue_wool,red_wool\"", 1),
        ("Palette = \"stone,blue_wool,red_wool\"", 0),
        ("Palette intersects \"granite,dirt\"", 1),
        ("Palette !contains stone", 0),
    ] {
        assert_eq!(
            world.count_selected(&Query::parse(q)?.run(&world, None)?),
            n,
            "{q}"
        );
    }
    let count = |id: &str| -> Result<i64> {
        Ok(Overlay::preset(Metric::Blocks)
            .with_data(id)?
            .read(&src, Region(-1, 0))?[31])
    };
    assert_eq!(count("stone")?, 4093);
    assert_eq!(count("stone,granite")?, 4094);
    assert_eq!(count("red_wool,blue_wool")?, 2);
    assert_eq!(Metric::AverageHeight.read(&src, Region(-1, 0))?[31], 63);
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="red_wool=air,granite=red_wool",Biome=forest"#,
    )?;
    let result = read(&dst, "region")?;
    let level = get(&result, "Level").unwrap();
    let section = &list(level, "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    assert_eq!(&ids[3840..3844], &[0, 35, 1, 35]);
    let Some(Value::ByteArray(bits)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&bits[1920..1922], &[0xb0u8 as i8, 0xe0u8 as i8]);
    let Some(Value::ByteArray(biomes)) = get(level, "Biomes") else {
        panic!()
    };
    assert_eq!(&biomes[..], &[4; 256]);
    let Some(Value::IntArray(heights)) = get(level, "HeightMap") else {
        panic!()
    };
    assert_eq!(heights[0], 63);
    assert_eq!(&heights[1..], &[64; 255]);
    assert_eq!(list(level, "TileTicks").len(), 1);
    assert!(get(section, "BlockLight").is_none());
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn numeric_replacement_errors_identify_conflicts_without_publishing() -> Result<()> {
    use mca_selector::changes::NumericBlockError;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("result");
    let original = numeric_chunk(false, false);
    store(&src, "region", original.clone())?;
    let world = World::open(&src)?;
    let mut selection = Selection::default();
    selection.set(-1, 0, true);
    for (rules, names) in [
        (
            "planks=stone,oak_planks=stone",
            ["minecraft:oak_planks", "minecraft:planks"],
        ),
        (
            "nether_portal=stone,portal=gold_block",
            ["minecraft:nether_portal", "minecraft:portal"],
        ),
        (
            "bed=stone,red_bed=dirt",
            ["minecraft:bed", "minecraft:red_bed"],
        ),
    ] {
        let change = Changes::parse(&format!(r#"ReplaceBlocks="{rules}""#), false)?;
        // Reusing the lazy numeric lookup must preserve the first diagnostic.
        for _ in 0..2 {
            let error = apply(&world, &selection, Edit::Change(&change), &dst).unwrap_err();
            let Some(NumericBlockError::Overlap(pair)) = error.downcast_ref() else {
                panic!("unexpected error {error:#}")
            };
            assert_eq!(pair, &names);
            let raw = format!("{error:#}");
            assert!(names.iter().all(|s| raw.contains(s)), "{raw}");
            assert!(!dst.exists());
        }
    }
    for (rule, needle) in [
        ("stone=mod:blue_ore", "no numeric ID for mod:blue_ore"),
        (
            "stone={Name:rail,Properties:{shape:east_west,waterlogged:'false'}}",
            "these properties for minecraft:rail",
        ),
        (
            "stone={Name:stone_button,Properties:{face:floor,facing:east}}",
            "these properties for minecraft:stone_button",
        ),
        (
            "stone={Name:lever,Properties:{facing:west,face:ceiling}}",
            "these properties for minecraft:lever",
        ),
        (
            "stone={Name:tripwire,Properties:{north:'true'}}",
            "these properties for minecraft:tripwire",
        ),
        ("stone=blue_bed", "a colored bed target requires a bed half"),
    ] {
        let error = edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#)).unwrap_err();
        assert!(error.is::<NumericBlockError>(), "{error:#}");
        assert!(format!("{error:#}").contains(needle), "{error:#}");
        assert!(!dst.exists());
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn explicit_properties_select_stored_numeric_states_and_keep_neighbors() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("result");
    let original = numeric_chunk(false, false);
    store(&src, "region", original.clone())?;
    // The new rail is also a source. It must not be replaced a second time.
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="stone={Name:rail,Properties:{shape:east_west}},rail=air,red_wool={Name:oak_stairs,Properties:{half:top,facing:west}},blue_wool={Name:powered_rail,Properties:{shape:ascending_north,powered:'true'}}""#,
    )?;
    let saved = read(&dst, "region")?;
    let body = get(&saved, "Level").unwrap();
    let section = &list(body, "Sections")[0];
    let mut expected = vec![66i8; 4096];
    expected[3840] = 53;
    expected[3841] = 27;
    expected[3843] = 1; // Granite shares the same low block ID as stone.
    assert_eq!(
        get(section, "Blocks"),
        Some(&Value::ByteArray(ByteArray::new(expected)))
    );
    let mut data = vec![0x11i8; 2048];
    data[1920] = 0xc5u8 as i8;
    assert_eq!(
        get(section, "Data"),
        Some(&Value::ByteArray(ByteArray::new(data)))
    );
    assert_eq!(read(&src, "region")?, original);
    for (i, to) in [
        "powered_rail,Properties:{shape:south_east}",
        "rail,Properties:{shape:north_south,foo:bar}",
        "furnace,Properties:{facing:up}",
        "lit_furnace,Properties:{lit:'false'}",
        "wheat,Properties:{age:'8'}",
        "jukebox,Properties:{has_record:'maybe'}",
        "brewing_stand,Properties:{has_bottle_3:'true'}",
        "'minecraft:stone',Properties:{axis:x}",
        "oak_stairs,Properties:{shape:outer_left}",
        "hopper,Properties:{facing:up}",
        "red_mushroom_block,Properties:{down:'true',up:'false'}",
        "mushroom_stem,Properties:{west:'false'}",
        "oak_door,Properties:{half:upper}",
        "red_bed,Properties:{part:foot}",
        "'mod:rail',Properties:{shape:east_west}",
    ]
    .into_iter()
    .enumerate()
    {
        let out = tmp.path().join(format!("invalid-{i}"));
        let err = edit(
            &src,
            &out,
            &format!(r#"ReplaceBlocks="stone={{Name:{to}}}""#),
        )
        .unwrap_err();
        assert!(
            err.is::<mca_selector::changes::NumericBlockError>(),
            "{to} {err:#}"
        );
        assert!(!out.exists());
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn numeric_item_flags_leave_records_and_bottles_untouched() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut blocks = vec![0i8; 4096];
    blocks[..4].copy_from_slice(&[117, 117, 84, 84]);
    let mut data = vec![0i8; 2048];
    data[..2].copy_from_slice(&[0x26, 0x10]);
    let tiles = nbt!([
        {"id":"minecraft:brewing_stand","x":-16,"y":0,"z":0,"BrewTime":23i16,
         "Items":[{"Slot":0i8,"id":"minecraft:potion","Count":1i8,"tag":{"Potion":"minecraft:water"}}]},
        {"id":"minecraft:jukebox","x":-14,"y":0,"z":0,
         "RecordItem":{"id":"minecraft:record_cat","Count":1i8,"Damage":0i16}}
    ]);
    let original = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks.clone()),"Data":ByteArray::new(data.clone())}],
        "TileEntities":tiles.clone()}});
    store(&src, "region", original.clone())?;
    // Change two flags at once. The untouched high flag differs between stands.
    data[..2].copy_from_slice(&[0x15, 0x11]);
    for (i, extra) in ["", ",stone=stone;{id:'mod:marker'}"].iter().enumerate() {
        let out = tmp.path().join(format!("flags-{i}"));
        edit(
            &src,
            &out,
            &format!(
                r#"ReplaceBlocks="brewing_stand={{Name:brewing_stand,Properties:{{has_bottle_0:'true',has_bottle_1:'false'}}}},jukebox={{Name:jukebox,Properties:{{has_record:'true'}}}}{extra}""#
            ),
        )?;
        let saved = read(&out, "region")?;
        let body = get(&saved, "Level").unwrap();
        let section = &list(body, "Sections")[0];
        assert_eq!(
            get(section, "Blocks"),
            Some(&Value::ByteArray(ByteArray::new(blocks.clone())))
        );
        assert_eq!(
            get(section, "Data"),
            Some(&Value::ByteArray(ByteArray::new(data.clone())))
        );
        assert_eq!(get(body, "TileEntities"), Some(&tiles));
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn numeric_overrides_keep_compatible_inventories_and_clear_only_changed_ticks() -> Result<()> {
    use fastnbt::ByteArray;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let mut blocks = vec![0i8; 4096];
    blocks[..10].copy_from_slice(&[61, 62, 61, 62, 23, 23, 70, 70, 62, 23]);
    // Stone above the two modded IDs bounds the height calculation.
    blocks[264..266].fill(1);
    let mut data = vec![0i8; 2048];
    data[..5].copy_from_slice(&[0x32, 0x54, 0xdau8 as i8, 0x10, 0xb3u8 as i8]);
    let mut add = vec![0i8; 2048];
    add[4] = 0x11;
    let tiles: Vec<_> = [0, 1, 2, 3, 4, 5, 8, 9]
        .into_iter()
        .map(|x| {
            let id = if [4, 5, 9].contains(&x) {
                "minecraft:dispenser"
            } else {
                "minecraft:furnace"
            };
            nbt!({"id":id,"x":x-16,"y":0,"z":0,"BurnTime":42i16,
              "Items":[{"id":"minecraft:gold_ore","Count":3i8}],"CustomName":"test"})
        })
        .collect();
    let ticks: Vec<_> = (0..10)
        .map(|x| nbt!({"i":i32::from(blocks[x]),"x":x as i32-16,"y":0,"z":0}))
        .collect();
    let original = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(data.clone()),"Add":ByteArray::new(add.clone())}],
        "TileEntities":tiles.clone(),"TileTicks":ticks.clone()}});
    store(&src, "region", original.clone())?;
    let dst = temp.path().join("edited");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="furnace={Name:furnace,Properties:{lit:'false',facing:east}},dispenser={Name:dropper,Properties:{facing:west}},stone_pressure_plate=oak_pressure_plate""#,
    )?;
    let saved = read(&dst, "region")?;
    let body = get(&saved, "Level").unwrap();
    let section = &list(body, "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    assert_eq!(
        &ids[..10],
        &[61, 61, 61, 61, 158u8 as i8, 158u8 as i8, 72, 72, 62, 23]
    );
    data[..3].copy_from_slice(&[0x55, 0x55, 0xccu8 as i8]);
    assert_eq!(
        get(section, "Data"),
        Some(&Value::ByteArray(ByteArray::new(data)))
    );
    assert_eq!(
        get(section, "Add"),
        Some(&Value::ByteArray(ByteArray::new(add)))
    );
    let mut expected = tiles;
    for tile in &mut expected[4..6] {
        let Value::Compound(tag) = tile else { panic!() };
        tag.insert("id".into(), nbt!("minecraft:dropper"));
    }
    assert_eq!(list(body, "TileEntities"), expected);
    let mut expected = ticks[6..].to_vec();
    for tick in &mut expected[..2] {
        let Value::Compound(tag) = tick else { panic!() };
        tag.insert("i".into(), nbt!(72));
    }
    assert_eq!(list(body, "TileTicks"), expected);
    let second = temp.path().join("again");
    edit(
        &dst,
        &second,
        r#"ReplaceBlocks="furnace={Name:furnace,Properties:{lit:'false',facing:east}}""#,
    )?;
    assert_eq!(
        fs::read(dst.join("region/r.-1.0.mca"))?,
        fs::read(second.join("region/r.-1.0.mca"))?
    );
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn numeric_block_edits_reject_unrepresentable_targets_and_bad_lengths() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let bad = tmp.path().join("broken");
    let dst = tmp.path().join("result");
    store(&src, "region", numeric_chunk(true, false))?;
    store(&bad, "region", numeric_chunk(false, true))?;
    let count = Overlay::preset(Metric::Blocks).with_data("stone")?;
    assert_eq!(count.read(&src, Region(-1, 0))?[31], 4092);
    assert!(count.read(&bad, Region(-1, 0)).is_err());
    assert!(
        Query::parse("Palette !contains air")?
            .run(&World::open(&bad)?, None)
            .is_err()
    );
    for (source, fields) in [
        (&bad, "ReplaceBlocks=stone=dirt"),
        (&src, "ReplaceBlocks=stone=unknown:ore"),
        (&src, "ReplaceBlocks=stone=gold_block"),
        (&src, "FixHeightmaps=1"),
        (&src, "Biome=256"),
    ] {
        assert!(edit(source, &dst, fields).is_err(), "{fields}");
        assert!(!dst.exists());
    }
    Ok(())
}

#[test]
fn replacement_updates_only_matching_coordinates_across_layers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let mut data = vec![0_i64; 256];
    data[0] = 1 << 12;
    let block = |x| nbt!({"x":x,"y":-16,"z":0,"id":"minecraft:barrel"});
    let old = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,"Status":"minecraft:empty",
      "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:air"},{"Name":"minecraft:barrel"}],
      "data":LongArray::new(data)},"SkyLight":[B;1,2]}],
      "block_entities":[block(-13),block(-14)],"block_ticks":[block(-13),block(-14)],
      "fluid_ticks":[block(-13)],"Heightmaps":{"WORLD_SURFACE":[L;123]},"isLightOn":1i8});
    store(&src, "region", old.clone())?;
    let poi = |x| nbt!({"pos":[I;x,-16,0],"type":"minecraft:fisherman"});
    store(
        &src,
        "poi",
        nbt!({"Sections":{"-1":{"Records":[poi(-13),poi(-14)],"Valid":1i8},"0":{"Valid":1i8}}}),
    )?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="barrel={Name:'minecraft:chest',Properties:{facing:'east'}};{id:'minecraft:chest',CustomName:'A,B;C',x:5}",FixStatus=1"#,
    )?;
    assert_eq!(read(&src, "region")?, old);
    let result = read(&dst, "region")?;
    assert_eq!(get(&result, "Status"), Some(&nbt!("minecraft:full")));
    assert_eq!(
        list(&result, "block_entities"),
        &[
            block(-14),
            nbt!({"id":"minecraft:chest","CustomName":"A,B;C","x":-13,"y":-16,"z":0})
        ]
    );
    assert_eq!(list(&result, "block_ticks"), &[block(-14)]);
    assert!(list(&result, "fluid_ticks").is_empty());
    assert!(get(&result, "isLightOn").is_none());
    let section = &list(&result, "sections")[0];
    assert!(get(section, "SkyLight").is_none());
    assert_eq!(
        list(get(section, "block_states").unwrap(), "palette")[1],
        nbt!({"Name":"minecraft:chest","Properties":{"facing":"east"}})
    );
    assert_eq!(
        get(&read(&dst, "poi")?, "Sections"),
        Some(&nbt!({"-1":{"Records":[poi(-14)],"Valid":0i8},"0":{"Valid":1i8}}))
    );
    Ok(())
}

#[test]
fn empty_poi_arrays_survive_relocation_and_block_changes() -> Result<()> {
    use mca_selector::relocate::translate;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("in");
    let dst = temp.path().join("out");
    let terrain = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,
        "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:barrel"}]}}]});
    let sites = |valid: i8, x: i32, z: i32| {
        nbt!({"DataVersion":3465,"Sections":{
            "0":{"Records":LongArray::new(vec![]),"Valid":valid,"extra":5},
            "1":{"Records":[{"pos":[I;x,18,z],"type":"minecraft:home"}],"Valid":1i8}
        }})
    };
    let before = sites(1, -15, 3);
    let moved = translate(&fastnbt::to_bytes(&before)?, "poi", (-1, 0), (2, -3))?;
    assert_eq!(fastnbt::from_bytes::<Value>(&moved)?, sites(1, 33, -45));
    store(&src, "region", terrain)?;
    store(&src, "poi", before.clone())?;
    edit(&src, &dst, "ReplaceBlocks=barrel=stone")?;
    assert_eq!(read(&dst, "poi")?, sites(0, -15, 3));
    assert_eq!(read(&src, "poi")?, before);
    Ok(())
}

#[test]
fn unrecognized_poi_records_stop_relocation_and_block_changes() -> Result<()> {
    use mca_selector::relocate::translate;
    let temp = tempfile::tempdir()?;
    for (name, records) in [("packed", nbt!([L; 12])), ("wrong-type", nbt!([I; 12]))] {
        let dir = temp.path().join(name);
        let src = dir.join("in");
        let dst = dir.join("out");
        let terrain = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:barrel"}]}}]});
        let sites = nbt!({"DataVersion":3465,"Sections":{"0":{"Records":records,"Valid":1i8}}});
        assert!(translate(&fastnbt::to_bytes(&sites)?, "poi", (-1, 0), (2, -3)).is_err());
        store(&src, "region", terrain.clone())?;
        store(&src, "poi", sites.clone())?;
        assert!(edit(&src, &dst, "ReplaceBlocks=barrel=stone").is_err());
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, terrain);
        assert_eq!(read(&src, "poi")?, sites);
    }
    Ok(())
}

#[test]
fn village_claims_follow_the_point_of_interest_not_the_block_color() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("world");
    let mut data = vec![0_i64; 256];
    data[0] = 0x54321;
    let palette = nbt!([
        {"Name":"minecraft:air"},
        {"Name":"minecraft:red_bed","Properties":{"part":"foot"}},
        {"Name":"minecraft:red_bed","Properties":{"part":"head"}},
        {"Name":"minecraft:cauldron"},
        {"Name":"minecraft:barrel","Properties":{"facing":"east"}},
        {"Name":"minecraft:lectern"}
    ]);
    store(
        &src,
        "region",
        nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,
        "sections":[{"Y":-1i8,"block_states":{"palette":palette,"data":LongArray::new(data)}}]}),
    )?;
    let site = |x, kind: &str| nbt!({"pos":[I;x,-16,0],"type":format!("minecraft:{kind}"),"free_tickets":0});
    let sites = [
        site(-15, "home"),
        site(-14, "leatherworker"),
        site(-13, "fisherman"),
        site(-12, "librarian"),
    ];
    let points = |count, valid: i8| {
        let records = Value::List(sites[..count].to_vec());
        nbt!({"DataVersion":3465,"Sections":{"-1":{"Valid":valid,"Records":records}}})
    };
    store(&src, "poi", points(4, 1))?;
    let dst = temp.path().join("recolored");
    let edits =
        "red_bed=blue_bed,cauldron=water_cauldron,barrel={Name:barrel,Properties:{facing:west}}";
    edit(&src, &dst, &format!(r#"ReplaceBlocks="{edits}""#))?;
    assert_eq!(read(&dst, "poi")?, points(4, 1));
    let mixed = temp.path().join("mixed");
    edit(
        &src,
        &mixed,
        &format!(r#"ReplaceBlocks="{edits},lectern=air""#),
    )?;
    assert_eq!(read(&mixed, "poi")?, points(3, 0));
    for (i, target) in [
        "air",
        "mod:blue_bed",
        "{Name:blue_bed,Properties:{part:foot}}",
    ]
    .iter()
    .enumerate()
    {
        let removed = temp.path().join(format!("removed-{i}"));
        edit(
            &src,
            &removed,
            &format!(r#"ReplaceBlocks="red_bed={target}""#),
        )?;
        let result = read(&removed, "poi")?;
        let section = get(get(&result, "Sections").unwrap(), "-1").unwrap();
        assert_eq!(get(section, "Valid"), Some(&nbt!(0i8)));
        assert_eq!(list(section, "Records"), &sites[1..]);
    }
    assert_eq!(read(&src, "poi")?, points(4, 1));
    Ok(())
}

#[test]
fn replacement_uses_the_palette_after_a_custom_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("out");
    let palette = nbt!([{"Name":"minecraft:cauldron"}]);
    store(
        &src,
        "region",
        nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,
        "sections":[{"Y":0i8,"block_states":{"palette":palette}}]}),
    )?;
    let home = nbt!({"pos":[I;-16,0,0],"type":"minecraft:leatherworker","free_tickets":0});
    let sites = nbt!({"Sections":{"0":{"Records":[home],"Valid":1i8}}});
    store(&src, "poi", sites.clone())?;
    let fields = r#"Custom="region.getList(\"sections\").get(0).getCompound(\"block_states\").getList(\"palette\").get(0).putString(\"Name\",\"minecraft:water_cauldron\")",ReplaceBlocks=water_cauldron=air"#;
    edit(&src, &dst, fields)?;
    let output = read(&dst, "region")?;
    let section = &list(&output, "sections")[0];
    assert_eq!(
        list(get(section, "block_states").unwrap(), "palette"),
        &[nbt!({"Name":"minecraft:air"})]
    );
    let result = read(&dst, "poi")?;
    let sites_out = get(get(&result, "Sections").unwrap(), "0").unwrap();
    assert!(list(sites_out, "Records").is_empty());
    assert_eq!(get(sites_out, "Valid"), Some(&nbt!(0i8)));
    assert_eq!(read(&src, "poi")?, sites);
    // When the script comes last, it must see terrain and POI after cleanup.
    let after = temp.path().join("after");
    let count = r#"ReplaceBlocks=cauldron=air,Custom="region.putInt(\"claims\",poi.getCompound(\"Sections\").getCompound(\"0\").getList(\"Records\").size())""#;
    edit(&src, &after, count)?;
    assert_eq!(get(&read(&after, "region")?, "claims"), Some(&nbt!(0)));
    assert_eq!(read(&after, "poi")?, result);
    assert_eq!(read(&src, "poi")?, sites);
    let invalid = temp.path().join("invalid");
    let bad = format!(r#"{fields},CustomPOI="poi.putInt(\"Sections\",42)""#);
    assert!(edit(&src, &invalid, &bad).is_err());
    assert!(!invalid.exists());
    Ok(())
}

#[test]
fn paired_replacement_handles_disjoint_layers_and_external_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let region = Region(-1, 0);
    let layers = [
        ("region", &[31, 30, 27][..]),
        ("entities", &[26, 27, 31][..]),
        ("poi", &[28, 27, 29, 31][..]),
    ];
    let mut scope = Selection::default();
    for (name, slots) in layers {
        let dir = src.join(name);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join(region.name()))?;
        for &i in slots {
            let (x, z) = region.chunk(i);
            if i != 27 {
                scope.set(x, z, true);
            }
            let tag = match name {
                "region" => nbt!({"DataVersion":3465,"xPos":x,"zPos":z,
                    "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:cauldron"}]}}]}),
                "poi" => nbt!({"Sections":{"0":{"Valid":1i8,"Records":[{"pos":[I;x*16,0,z*16]}]}}}),
                _ => nbt!({"Position":[I;x,z],"id":i as i32}),
            };
            writer.push(i, i as u32, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        }
        writer.finish()?;
    }
    let src_world = World::open(&src)?;
    for (dir, codec) in [("external", "GZIP_EXT"), ("plain", "ZLIB")] {
        let dst = tmp.path().join(dir);
        let fields = format!("Timestamp=12345,Compression={codec},ReplaceBlocks=cauldron=air");
        let change = Changes::parse(&fields, false)?;
        apply(&src_world, &scope, Edit::Change(&change), &dst)?;
        for (name, slots) in layers {
            let mut reader = Reader::open(&dst.join(name), region)?;
            assert_eq!(reader.mask.len() as usize, slots.len());
            for &i in slots {
                let mut decoded = vec![];
                let stored = reader.decode(i, &mut vec![], &mut decoded)?;
                assert_eq!(
                    stored,
                    if dir == "external" && i != 27 {
                        0x81
                    } else {
                        2
                    }
                );
                assert_eq!(reader.slots[i].timestamp, if i == 27 { 27 } else { 12345 });
                let value: Value = fastnbt::from_bytes(&decoded)?;
                if name == "poi" {
                    let section = get(get(&value, "Sections").unwrap(), "0").unwrap();
                    assert_eq!(list(section, "Records").is_empty(), i == 31);
                    assert_eq!(get(section, "Valid"), Some(&Value::Byte(i8::from(i != 31))));
                } else if name == "entities" {
                    assert_eq!(get(&value, "id"), Some(&nbt!(i as i32)));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn remap_crossing_indices_without_chaining_rules() -> Result<()> {
    for (version, padded, size, bits) in [
        (2230, false, 19, 5),
        (2586, true, 19, 5),
        (2230, false, 31, 6),
        (2730, true, 32, 6),
        (2230, false, 14, 5),
        (2730, true, 16, 5),
    ] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("src");
        let dst = temp.path().join("dst");
        let per = 64 / bits;
        let mut words = vec![
            0u64;
            if padded {
                4096usize.div_ceil(per)
            } else {
                bits * 64
            }
        ];
        let palette = (0..size)
            .map(|i| nbt!({"Name":format!("custom:b{i}")}))
            .collect::<Vec<_>>();
        for i in 0..4096 {
            let pos = if padded {
                i / per * 64 + i % per * bits
            } else {
                i * bits
            };
            for b in 0..bits {
                words[(pos + b) / 64] |= ((((i % size) >> b) & 1) as u64) << ((pos + b) % 64);
            }
        }
        let words = LongArray::new(words.into_iter().map(|w| w as i64).collect());
        store(
            &src,
            "region",
            nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,"Sections":[{"Y":0i8,"Palette":palette,"BlockStates":words}]}}),
        )?;
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="'custom:b0'=custom:b1,custom:b1=custom:b2""#,
        )?;
        let copy = read(&dst, "region")?;
        let sec = &list(get(&copy, "Level").unwrap(), "Sections")[0];
        let palette = list(sec, "Palette");
        assert_eq!(palette.len(), size - 1);
        let Some(Value::LongArray(words)) = get(sec, "BlockStates") else {
            panic!()
        };
        assert_eq!(
            words.len(),
            if size <= 16 {
                256
            } else if padded {
                342
            } else {
                320
            }
        );
        for i in 0..4096 {
            let j =
                conic_worldmap::decode_block_index(bytemuck::cast_slice(&words[..]), size - 1, i)
                    .unwrap();
            let expected = match i % size {
                0 => 1,
                1 => 2,
                v => v,
            };
            assert_eq!(
                get(&palette[j], "Name").unwrap(),
                &nbt!(format!("custom:b{expected}"))
            );
        }
    }
    Ok(())
}

#[test]
fn single_state_and_invalid_packing() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    let modern = |states| nbt!({"DataVersion":5000,"xPos":-1,"zPos":0,"yPos":-4,"sections":[{"Y":0i8,"block_states":states}]});
    store(
        &src,
        "region",
        modern(
            nbt!({"palette":["minecraft:stone","minecraft:dirt"],"data":LongArray::new(vec![16i64;256])}),
        ),
    )?;
    edit(&src, &dst, "ReplaceBlocks=stone=dirt")?;
    let result = read(&dst, "region")?;
    let expected = modern(nbt!({"palette":["minecraft:dirt"]}));
    assert_eq!(list(&result, "sections"), list(&expected, "sections"));
    let heights = get(&result, "Heightmaps").unwrap();
    assert_eq!(column(heights, "WORLD_SURFACE", 255, true), 80);
    let bad = temp.path().join("bad");
    let out = temp.path().join("bad-copy");
    store(
        &bad,
        "region",
        modern(nbt!({"palette":["minecraft:stone","minecraft:dirt"],"data":[L;1]})),
    )?;
    assert!(edit(&bad, &out, "ReplaceBlocks=stone=dirt").is_err());
    assert!(!out.exists());
    for field in [
        "ReplaceBlocks=bad",
        "ReplaceBlocks=foo=bad:name:here",
        "ReplaceBlocks=foo=stone;{}",
        "ReplaceBlocks=\"foo=stone,foo=dirt\"",
    ] {
        assert!(Changes::parse(field, false).is_err(), "{field}");
    }
    Ok(())
}
fn column(maps: &Value, name: &str, i: usize, padded: bool) -> u16 {
    let Some(Value::LongArray(data)) = get(maps, name) else {
        panic!("missing {name}")
    };
    assert_eq!(data.len(), if padded { 37 } else { 36 });
    let base = if padded {
        i / 7 * 64 + i % 7 * 9
    } else {
        i * 9
    };
    (0..9)
        .map(|b| (((data[(base + b) / 64] >> ((base + b) % 64)) & 1) as u16) << b)
        .sum()
}

#[test]
fn heightmaps_pack_all_columns_and_distinguish_fluids_and_leaves() -> Result<()> {
    for version in [1631, 2230, 2586, 3465] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("src");
        let dst = temp.path().join("dst");
        let mut words = vec![0i64; 256];
        for i in 0..256 {
            let y = i % 14;
            words[y * 16 + i / 16] |= 1 << ((i % 16) * 4);
            words[(y + 1) * 16 + i / 16] |= (if i % 2 == 0 { 2 } else { 3 }) << ((i % 16) * 4);
        }
        let data = LongArray::new(words);
        let palette = nbt!([{"Name":"minecraft:air"},{"Name":"minecraft:stone"},{"Name":"minecraft:water"},{"Name":"minecraft:oak_leaves"}]);
        let modern = version >= 2834;
        let terrain = if modern {
            nbt!({"DataVersion":version,"yPos":-4,"sections":[{"Y":-1i8,"block_states":{"palette":palette,"data":data}}]})
        } else {
            nbt!({"DataVersion":version,"Level":{"Sections":[{"Y":3i8,"Palette":palette,"BlockStates":data}]}})
        };
        store(&src, "region", terrain)?;
        let metric = mca_selector::overlay::Metric::AverageHeight.read(&src, Region(-1, 0))?;
        assert_eq!(
            metric[31],
            (0..256)
                .map(|i| i % 14 + if modern { -15 } else { 49 })
                .sum::<i64>()
                / 256
        );
        edit(&src, &dst, "FixHeightmaps=1")?;
        let result = read(&dst, "region")?;
        let maps = get(get(&result, "Level").unwrap_or(&result), "Heightmaps").unwrap();
        for i in 0..256 {
            let top = 50 + (i % 14) as u16;
            let padded = version >= 2529;
            assert_eq!(column(maps, "WORLD_SURFACE", i, padded), top);
            assert_eq!(column(maps, "MOTION_BLOCKING", i, padded), top);
            assert_eq!(
                column(maps, "OCEAN_FLOOR", i, padded),
                top - u16::from(i % 2 == 0)
            );
            assert_eq!(
                column(maps, "MOTION_BLOCKING_NO_LEAVES", i, padded),
                top - u16::from(i % 2 == 1)
            );
        }
        let again = temp.path().join("again");
        edit(&dst, &again, "FixHeightmaps=true")?;
        assert_eq!(
            fs::read(dst.join("region/r.-1.0.mca"))?,
            fs::read(again.join("region/r.-1.0.mca"))?
        );
    }
    Ok(())
}

#[test]
fn early_113_heights_follow_the_maps_already_started_by_generation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for (i, (status, live, light, want_live, want_light)) in [
        ("base", false, false, false, false),
        ("carved", false, false, false, false),
        ("liquid_carved", false, false, false, false),
        ("liquid_carved", true, false, true, false),
        ("decorated", true, false, true, false),
        ("decorated", true, true, true, true),
        ("postprocessed", true, false, true, true),
        ("fullchunk", false, false, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let src = temp.path().join(format!("source-{i}"));
        let mut maps = nbt!({"WORLD_SURFACE_WG":[L;8],"OCEAN_FLOOR_WG":[L;32]});
        let Value::Compound(ref mut saved) = maps else {
            unreachable!()
        };
        if live {
            saved.insert("WORLD_SURFACE".into(), nbt!([L; 0]));
        }
        if light {
            saved.insert("LIGHT_BLOCKING".into(), nbt!([L; 0]));
        }
        let terrain = nbt!({"DataVersion":1631,"Level":{"xPos":-1,"zPos":0,"Status":status,
            "Sections":[{"Y":3i8,"Palette":[{"Name":"minecraft:stone"}],
                "BlockStates":LongArray::new(vec![0;256])}],"Heightmaps":maps}});
        store(&src, "region", terrain)?;
        for (j, (fields, floor)) in [("FixHeightmaps=1", 64), ("ReplaceBlocks=stone=water", 0)]
            .into_iter()
            .enumerate()
        {
            let dst = temp.path().join(format!("out-{i}-{j}"));
            edit(&src, &dst, fields)?;
            let result = read(&dst, "region")?;
            let maps = get(get(&result, "Level").unwrap(), "Heightmaps").unwrap();
            assert_eq!(get(maps, "WORLD_SURFACE_WG"), Some(&nbt!([L; 8])));
            assert_eq!(get(maps, "OCEAN_FLOOR_WG"), Some(&nbt!([L; 32])));
            for key in [
                "WORLD_SURFACE",
                "OCEAN_FLOOR",
                "MOTION_BLOCKING",
                "MOTION_BLOCKING_NO_LEAVES",
            ] {
                assert_eq!(
                    get(maps, key).is_some(),
                    want_live,
                    "{status} {fields} {key}"
                );
                if want_live {
                    assert_eq!(
                        column(maps, key, 7, false),
                        if key == "OCEAN_FLOOR" { floor } else { 64 }
                    );
                }
            }
            assert_eq!(
                get(maps, "LIGHT_BLOCKING").is_some(),
                want_light,
                "{status} {fields}"
            );
            if want_light {
                assert_eq!(column(maps, "LIGHT_BLOCKING", 255, false), 64);
            }
        }
    }
    Ok(())
}

#[test]
fn repair_skips_early_chunks_until_they_have_runtime_maps() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (i, status) in [
        "minecraft:structure_starts",
        "biomes",
        "minecraft:noise",
        "carvers",
    ]
    .into_iter()
    .enumerate()
    {
        let src = tmp.path().join(format!("source-{i}"));
        let dst = tmp.path().join(format!("repaired-{i}"));
        let maps = if i == 0 {
            nbt!({})
        } else {
            nbt!({"WORLD_SURFACE_WG":[L;1,2],"OCEAN_FLOOR_WG":[L;3,4]})
        };
        let terrain = nbt!({"DataVersion":3465,"Status":status,"yPos":-4,
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}],
            "Heightmaps":maps});
        store(&src, "region", terrain)?;
        edit(&src, &dst, "FixHeightmaps=1")?;
        let file = "region/r.-1.0.mca";
        assert!(
            fs::read(src.join(file))? == fs::read(dst.join(file))?,
            "{status}"
        );
    }
    Ok(())
}

#[test]
fn replacement_preserves_worldgen_snapshots_and_rebuilds_live_heights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (i, (status, live)) in [
        ("minecraft:terrain", true),
        ("liquid_carvers", true),
        ("biomes", false),
        ("minecraft:full", false),
    ]
    .into_iter()
    .enumerate()
    {
        let src = tmp.path().join(format!("source-{i}"));
        let dst = tmp.path().join(format!("edited-{i}"));
        let mut maps = nbt!({"WORLD_SURFACE_WG":[L;1,2],"OCEAN_FLOOR_WG":[L;3,4]});
        if live && let Value::Compound(ref mut tags) = maps {
            tags.insert("WORLD_SURFACE".into(), nbt!([L; 123]));
        }
        let terrain = nbt!({"DataVersion":3465,"Status":status,"yPos":-4,
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}],
            "Heightmaps":maps});
        store(&src, "region", terrain)?;
        edit(&src, &dst, "ReplaceBlocks=stone=water")?;
        let result = read(&dst, "region")?;
        let heights = get(&result, "Heightmaps").unwrap();
        assert_eq!(get(heights, "WORLD_SURFACE_WG"), Some(&nbt!([L;1,2])));
        assert_eq!(get(heights, "OCEAN_FLOOR_WG"), Some(&nbt!([L;3,4])));
        if live || status == "minecraft:full" {
            assert_eq!(column(heights, "WORLD_SURFACE", 40, true), 80);
            assert_eq!(column(heights, "OCEAN_FLOOR", 40, true), 0);
        } else {
            assert!(get(heights, "WORLD_SURFACE").is_none());
        }
    }
    Ok(())
}

#[test]
fn dry_and_waterlogged_states_have_distinct_motion_heights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for version in [2730, 3465, 4997, 4998, 5023, 5141] {
        let src = tmp.path().join(format!("source-{version}"));
        let dst = tmp.path().join(format!("repaired-{version}"));
        let state = |id: &str, wet: &str| {
            if version >= 5009 {
                nbt!({"id":id,"properties":{"waterlogged":wet}})
            } else {
                nbt!({"Name":id,"Properties":{"waterlogged":wet}})
            }
        };
        let palette = [
            state("minecraft:ladder", "false"),
            state("minecraft:ladder", "true"),
            state("minecraft:glow_lichen", "false"),
            state("minecraft:glow_lichen", "true"),
            state("minecraft:oak_leaves", "false"),
            state("minecraft:oak_leaves", "true"),
        ];
        let data = LongArray::new(vec![0x0123450123450123; 256]);
        let terrain = if version < 2834 {
            nbt!({"DataVersion":version,"Level":{"Status":"full","Sections":[
                {"Y":4i8,"Palette":Value::List(palette.into()),"BlockStates":data}]}})
        } else {
            nbt!({"DataVersion":version,"yPos":-4,"Status":"minecraft:full","sections":[
                {"Y":0i8,"block_states":{"palette":Value::List(palette.into()),"data":data}}]})
        };
        store(&src, "region", terrain)?;
        edit(&src, &dst, "FixHeightmaps=1")?;
        let result = read(&dst, "region")?;
        let maps = get(get(&result, "Level").unwrap_or(&result), "Heightmaps").unwrap();
        for i in 0..256 {
            let id = ((0x0123450123450123u64 >> (i % 16 * 4)) & 15) as usize;
            assert_eq!(column(maps, "WORLD_SURFACE", i, true), 80);
            assert_eq!(
                column(maps, "OCEAN_FLOOR", i, true),
                [0, 0, 0, 0, 80, 80][id]
            );
            assert_eq!(
                column(maps, "MOTION_BLOCKING", i, true),
                [0, 80, 0, 80, 80, 80][id]
            );
            assert_eq!(
                column(maps, "MOTION_BLOCKING_NO_LEAVES", i, true),
                [0, 80, 0, 80, 0, if version >= 4998 { 80 } else { 0 }][id]
            );
        }
    }
    Ok(())
}

#[test]
fn upgraded_palettes_keep_the_single_light_height_array() -> Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let repaired = root.path().join("repaired");
    let repeated = root.path().join("again");
    let replaced = root.path().join("replaced");
    let section = |y: i8, id: &str| nbt!({"Y":y,"Palette":[{"Name":id}]});
    let terrain = nbt!({"DataVersion":2567,"Level":{"Status":"spawn","Sections":[
        section(2,"minecraft:stone"), section(3,"minecraft:water"), section(4,"minecraft:glass")
    ],"HeightMap":fastnbt::IntArray::new(vec![0;256])}});
    store(&src, "region", terrain)?;
    edit(&src, &repaired, "FixHeightmaps=1")?;
    let verify = |world: &Path, height: i32| -> Result<()> {
        let result = read(world, "region")?;
        let level = get(&result, "Level").unwrap();
        assert_eq!(
            get(level, "HeightMap"),
            Some(&Value::IntArray(fastnbt::IntArray::new(vec![height; 256])))
        );
        assert!(get(level, "Heightmaps").is_none());
        Ok(())
    };
    verify(&repaired, 64)?;
    edit(&repaired, &repeated, "FixHeightmaps=1")?;
    let file = "region/r.-1.0.mca";
    assert!(fs::read(repaired.join(file))? == fs::read(repeated.join(file))?);
    edit(&repaired, &replaced, "ReplaceBlocks=water=air")?;
    verify(&replaced, 48)?;
    verify(&src, 0)
}

#[test]
fn prior_grass_name_in_1194_contributes_to_surface_only() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    let section = |y: i8, name: &str| nbt!({"Y":y,"block_states":{"palette":[{"Name":name}]}});
    store(
        &src,
        "region",
        nbt!({"DataVersion":3337,"yPos":-4,"sections":[section(-1,"minecraft:stone"),section(0,"minecraft:grass")]}),
    )?;
    edit(&src, &dst, "FixHeightmaps=true")?;
    let copy = read(&dst, "region")?;
    let maps = get(&copy, "Heightmaps").unwrap();
    assert_eq!(column(maps, "WORLD_SURFACE", 193, true), 80);
    assert_eq!(column(maps, "MOTION_BLOCKING", 193, true), 64);
    Ok(())
}

#[test]
fn unknown_minecraft_names_do_not_act_like_air_during_height_repair() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (case, (version, id)) in [
        (3465, "minecraft:future_ore"),
        (3465, "minecraft:packed_ice_bricks"),
        (5141, "minecraft:future_ore"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tmp.path().join(case.to_string());
        let src = dir.join("source");
        let state = |name: &str| {
            if version < 5009 {
                nbt!({"Name":name})
            } else {
                nbt!({"":name})
            }
        };
        let old = nbt!({"DataVersion":version,"yPos":-4,"sections":[
            {"Y":0i8,"block_states":{"palette":[state("minecraft:stone")]}},
            {"Y":1i8,"block_states":{"palette":[state(id)]}}],
            "Heightmaps":{"WORLD_SURFACE":[L;7],"WORLD_SURFACE_WG":[L;246]}});
        store(&src, "region", old.clone())?;
        for field in [
            "FixHeightmaps=1",
            "ReplaceBlocks=stone=dirt,FixHeightmaps=1",
        ] {
            let dst = dir.join("repair");
            let error = edit(&src, &dst, field).unwrap_err();
            assert_eq!(
                error.downcast_ref::<UnknownHeightBlock>(),
                Some(&UnknownHeightBlock::Named(id.to_owned()))
            );
            let message = format!("{error:#}");
            assert!(
                message.contains("chunk (-1, 0)") && message.contains(id),
                "{message}"
            );
            assert!(!dst.exists());
        }
        let dst = dir.join("replace");
        edit(&src, &dst, "ReplaceBlocks=stone=dirt")?;
        let saved = read(&dst, "region")?;
        assert_eq!(
            get(&saved, "Heightmaps"),
            Some(&nbt!({"WORLD_SURFACE_WG":[L;246]}))
        );
        assert_eq!(list(&saved, "sections")[1], list(&old, "sections")[1]);
        assert_eq!(read(&src, "region")?, old);
    }
    Ok(())
}

#[test]
fn unresolved_mod_blocks_abort_only_if_they_can_change_a_height() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let section = |y: i8, id: &str| nbt!({"Y":y,"block_states":{"palette":[{"Name":id}] }});
    for (cover, safe) in [("stone", true), ("water", false), ("oak_leaves", false)] {
        let src = tmp.path().join(cover);
        let dst = tmp.path().join(format!("{cover}-fixed"));
        let replaced = tmp.path().join(format!("{cover}-replaced"));
        let terrain = nbt!({"DataVersion":3465,"yPos":-4,"sections":[
            section(0,"mod:ore"),section(1,&format!("minecraft:{cover}"))],
            "Heightmaps":{"WORLD_SURFACE":[L;7]}});
        store(&src, "region", terrain.clone())?;
        let result = edit(&src, &dst, "FixHeightmaps=true");
        if safe {
            result?;
            let fixed = read(&dst, "region")?;
            let heights = get(&fixed, "Heightmaps").unwrap();
            assert_eq!(column(heights, "WORLD_SURFACE", 255, true), 96);
        } else {
            assert!(format!("{:#}", result.unwrap_err()).contains("mod:ore"));
            assert!(!dst.exists());
        }
        edit(&src, &replaced, &format!("ReplaceBlocks={cover}=air"))?;
        assert!(get(&read(&replaced, "region")?, "Heightmaps").is_none());
        assert_eq!(read(&src, "region")?, terrain);
    }
    Ok(())
}

#[test]
fn numeric_tiles_keep_high_ids_distinct_and_accept_java_text() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles};
    let tmp = tempfile::tempdir()?;
    let render = |name: &str, value: Value| -> Result<Vec<u8>> {
        let src = tmp.path().join(name);
        store(&src, "region", value)?;
        let display = Display {
            shading: false,
            altitude: false,
            ..Display::default()
        };
        let cache = Tiles::open(&src, &tmp.path().join("cache.sqlite"), display)?;
        let pixels = cache.tile(Region(-1, 0))?;
        assert_eq!(pixels, cache.tile(Region(-1, 0))?);
        Ok(pixels)
    };
    let vanilla = render("vanilla", numeric_chunk(false, false))?;
    let modded = render("extended", numeric_chunk(true, false))?;
    // Section coordinates (2, 15, 0) at the top of chunk (-1, 0).
    let at = (31 * 16 + 2) * 4;
    assert_eq!(vanilla[at + 3], 255);
    assert_ne!(vanilla[at..at + 4], modded[at..at + 4]);
    assert_eq!(vanilla[..at], modded[..at]);
    assert_eq!(vanilla[at + 4..], modded[at + 4..]);

    let mut text = numeric_chunk(true, false);
    let Value::Compound(root) = &mut text else {
        unreachable!()
    };
    root.insert("note\u{1f600}".into(), Value::String("a\0\u{1f600}".into()));
    assert_eq!(modded, render("text", text)?);
    Ok(())
}

#[test]
fn numeric_sandstone_replacements_distinguish_cut_chiseled_and_smooth() -> Result<()> {
    use fastnbt::ByteArray;
    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let dst = root.path().join("result");
    let mut ids = vec![0i8; 4096];
    let mut meta = vec![0i8; 2048];
    // Plain, chiseled, cut and smooth in each color. Only the last
    // variant of each group uses the old seamless double slab ID.
    ids[..8].copy_from_slice(&[24, 24, 24, 43, -77, -77, -77, -75]);
    meta[..4].copy_from_slice(&[0x10, 0x92u8 as i8, 0x10, 0x82u8 as i8]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(meta)}]}});
    store(&src, "region", old.clone())?;
    let rules = ["sandstone", "red_sandstone"]
        .into_iter()
        .flat_map(|color| {
            [
                format!("{color}=chiseled_{color}"),
                format!("chiseled_{color}=cut_{color}"),
                format!("cut_{color}=smooth_{color}"),
                format!("smooth_{color}={color}"),
            ]
        })
        .collect::<Vec<_>>()
        .join(",");
    edit(&src, &dst, &format!(r#"ReplaceBlocks="{rules}""#))?;
    let result = read(&dst, "region")?;
    let section = &list(get(&result, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(meta)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&ids[..8], &[24, 24, 43, 24, -77, -77, -75, -77]);
    assert_eq!(&meta[..4], &[0x21, 0x09, 0x21, 0x08]);
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn tall_plants_use_original_bases_across_section_edges() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let mut lower = vec![0i8; 4096];
    let mut upper = lower.clone();
    let mut metadata = vec![0i8; 2048];
    lower[3840..3846].fill(175u8 as i8);
    upper[..6].fill(175u8 as i8);
    metadata[1920..1923].copy_from_slice(&[0x10, 0x32, 0x54]);
    let mut tops = vec![0i8; 2048];
    tops[..3].fill(0xaau8 as i8);
    let bottom = nbt!({"Y":3i8,"Blocks":ByteArray::new(lower),"Data":ByteArray::new(metadata)});
    let top = nbt!({"Y":4i8,"Blocks":ByteArray::new(upper),"Data":ByteArray::new(tops)});
    for reversed in [false, true] {
        let src = src.join(reversed.to_string());
        let dst = root.path().join(format!("result-{reversed}"));
        let mut sections = vec![bottom.clone(), top.clone()];
        if reversed {
            sections.reverse();
        }
        let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"Sections":sections,
            "TileTicks":[{"x":-11,"y":63,"z":0},{"x":-11,"y":64,"z":0},{"x":-10,"y":64,"z":0}] }});
        store(&src, "region", old.clone())?;
        let world = World::open(&src)?;
        let names = [
            "sunflower",
            "lilac",
            "tall_grass",
            "large_fern",
            "rose_bush",
            "peony",
        ];
        let query = Query::parse(&format!("Palette = \"air,{}\"", names.join(",")))?;
        assert_eq!(world.count_selected(&query.run(&world, None)?), 1);
        for name in names {
            let counts = Overlay::preset(Metric::Blocks)
                .with_data(name)?
                .read(&src, Region(-1, 0))?;
            assert_eq!(counts[31], 2, "{name}");
        }
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="peony=air,lilac=peony,rose_bush=gold_block""#,
        )?;
        let result = read(&dst, "region")?;
        let level = get(&result, "Level").unwrap();
        assert_eq!(list(level, "TileTicks").len(), 1);
        for section in list(level, "Sections") {
            let high = get(section, "Y").unwrap().as_i64() == Some(4);
            let i = if high { 0 } else { 3840 };
            let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
                panic!()
            };
            let Some(Value::ByteArray(meta)) = get(section, "Data") else {
                panic!()
            };
            assert_eq!(&ids[i..i + 6], &[-81, -81, -81, -81, 41, 0]);
            assert_eq!(
                &meta[i / 2..i / 2 + 3],
                if high {
                    &[-86, -86, 0]
                } else {
                    &[0x50, 0x32, 0]
                }
            );
        }
        assert_eq!(read(&src, "region")?, old);
    }
    Ok(())
}

#[test]
fn orphan_and_modded_plant_tops_do_not_inherit_a_vanilla_species() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::overlay::{Metric, Overlay};
    let root = tempfile::tempdir()?;
    let src = root.path().join("source");
    let dst = root.path().join("out");
    let mut ids = vec![0i8; 4096];
    let mut meta = vec![0i8; 2048];
    let mut add = vec![0i8; 2048];
    // The first top has no lower block. The second base and third top have
    // extended IDs. The last pair is a normal plant within this section.
    ids[1..4].fill(-81);
    ids[256..260].fill(-81);
    meta[128..130].fill(-120);
    add[0] = 16;
    add[129] = 1;
    // A known opaque roof prevents unknown modded opacity affecting height repair.
    ids[512..516].fill(1);
    let section = nbt!({"Y":2i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(meta),"Add":ByteArray::new(add.clone())});
    store(
        &src,
        "region",
        nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"Sections":[section]}}),
    )?;
    let counts = Overlay::preset(Metric::Blocks)
        .with_data("sunflower")?
        .read(&src, Region(-1, 0))?;
    assert_eq!(counts[31], 3);
    edit(&src, &dst, "ReplaceBlocks=sunflower=air")?;
    let result = read(&dst, "region")?;
    let section = &list(get(&result, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    assert_eq!(&ids[..4], &[0, -81, 0, 0]);
    assert_eq!(&ids[256..260], &[-81, -81, -81, 0]);
    assert_eq!(
        get(section, "Add"),
        Some(&Value::ByteArray(ByteArray::new(add)))
    );
    Ok(())
}

#[test]
fn legacy_height_repair_uses_the_highest_surface_in_any_section_order() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::overlay::Metric;

    for reversed in [false, true] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("result");
        let mut old = numeric_chunk(true, false);
        let Value::Compound(root) = &mut old else {
            unreachable!()
        };
        let Some(Value::Compound(level)) = root.get_mut("Level") else {
            unreachable!()
        };
        let Some(Value::List(sections)) = level.get_mut("Sections") else {
            unreachable!()
        };
        sections.push(nbt!({"Y":4i8,"Blocks":ByteArray::new(vec![1;4096]),
            "Data":ByteArray::new(vec![0;2048])}));
        if reversed {
            sections.reverse();
        }
        store(&src, "region", old.clone())?;
        assert_eq!(Metric::AverageHeight.read(&src, Region(-1, 0))?[31], 79);
        edit(&src, &dst, "FixHeightmaps=1")?;
        let result = read(&dst, "region")?;
        let level = get(&result, "Level").unwrap();
        assert_eq!(
            get(level, "HeightMap"),
            Some(&Value::IntArray(fastnbt::IntArray::new(vec![80; 256])))
        );
        assert_eq!(
            get(level, "Sections"),
            get(get(&old, "Level").unwrap(), "Sections")
        );
        assert_eq!(read(&src, "region")?, old);
    }
    Ok(())
}

#[test]
fn numeric_palette_projection_matches_full_queries_and_counts_metadata_pairs() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut data = vec![0xbeu8 as i8; 2048];
    data[0] = 0x0e;
    // Each byte stores the metadata of two wool blocks, even index first.
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8, "Blocks":ByteArray::new(vec![35;4096]),
            "Data":ByteArray::new(data)}]}});
    store(&src, "region", old.clone())?;
    let world = World::open(&src)?;
    for (name, n) in [
        ("red_wool", 2048),
        ("blue_wool", 2047),
        ("white_wool", 1),
        ("air", 0),
    ] {
        let overlay = Overlay::preset(Metric::Blocks).with_data(name)?;
        assert_eq!(overlay.read(&src, Region(-1, 0))?[31], n, "{name}");
        let expr = format!("Palette contains {name}");
        let projected = Query::parse(&expr)?.run(&world, None)?;
        let mixed = Query::parse(&format!("{expr} AND #TileEntities >= 0"))?.run(&world, None)?;
        let full =
            Query::parse(&format!(r#"{expr} AND Custom = "return true""#))?.run(&world, None)?;
        assert_eq!(projected, full);
        assert_eq!(mixed, full);
        assert_eq!(projected.contains(-1, 0), n != 0);
    }

    // Do not silently drop one storage layout when sections disagree.
    let invalid = tmp.path().join("mixed");
    let mut mixed = old;
    let Value::Compound(root) = &mut mixed else {
        unreachable!()
    };
    let Some(Value::Compound(level)) = root.get_mut("Level") else {
        unreachable!()
    };
    let Some(Value::List(sections)) = level.get_mut("Sections") else {
        unreachable!()
    };
    sections.push(nbt!({"Y":1i8,"block_states":{"palette":["minecraft:air"]}}));
    store(&invalid, "region", mixed)?;
    let world = World::open(&invalid)?;
    for expr in [
        "Palette contains red_wool",
        "Palette contains red_wool AND #TileEntities >= 0",
    ] {
        assert!(Query::parse(expr)?.run(&world, None).is_err());
    }
    Ok(())
}

#[test]
fn legacy_pots_resolve_tile_contents_before_stale_metadata_at_negative_coordinates() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("original");
    let dst = tmp.path().join("edited");
    let mut ids = vec![0; 4096];
    ids[..4].fill(140u8 as i8);
    let mut data = vec![0; 2048];
    data[0] = 0x21;
    data[1] = 0x11;
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":4i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}],
        "TileEntities":[
            {"id":"minecraft:flower_pot","x":-14,"y":64,"z":0,"Item":"minecraft:red_flower","Data":8},
            {"id":"minecraft:flower_pot","x":-13,"y":64,"z":0,"Item":"","Data":0}
        ],
        "TileTicks":[{"x":-16,"y":64,"z":0},{"x":-15,"y":64,"z":0}]
    }});
    store(&src, "region", old.clone())?;
    let world = World::open(&src)?;
    let names = [
        "air",
        "potted_poppy",
        "potted_dandelion",
        "potted_oxeye_daisy",
        "flower_pot",
    ];
    for query in [
        format!("Palette = \"{}\"", names.join(",")),
        "Palette contains minecraft:potted_oxeye_daisy AND #TileEntities = 2".to_owned(),
    ] {
        assert_eq!(
            world.count_selected(&Query::parse(&query)?.run(&world, None)?),
            1,
            "{query}"
        );
    }
    for name in &names[1..] {
        let totals = Overlay::preset(Metric::Blocks)
            .with_data(name)?
            .read(&src, Region(-1, 0))?;
        assert_eq!(totals[31], 1, "{name}");
    }
    let same = tmp.path().join("same");
    edit(
        &src,
        &same,
        r#"ReplaceBlocks="potted_poppy=potted_poppy,potted_oxeye_daisy=potted_oxeye_daisy""#,
    )?;
    assert_eq!(read(&same, "region")?, old);

    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="potted_poppy=gold_block,potted_oxeye_daisy=potted_red_tulip,flower_pot=air""#,
    )?;
    let output = read(&dst, "region")?;
    let level = get(&output, "Level").unwrap();
    assert_eq!(list(level, "TileTicks"), [nbt!({"x":-15,"y":64,"z":0})]);
    assert_eq!(
        list(level, "TileEntities"),
        [
            nbt!({"id":"minecraft:flower_pot","x":-14,"y":64,"z":0,"Item":"minecraft:red_flower","Data":4})
        ]
    );
    let section = &list(level, "Sections")[0];
    let Some(Value::ByteArray(changed)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(bits)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&changed[..4], &[41, -116, -116, 0]);
    assert_eq!(&bits[..2], &[0x20, 0]);
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn numeric_colors_and_floor_rotation_only_change_their_saved_tags() -> Result<()> {
    use fastnbt::{ByteArray, IntArray};

    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("edited");
    let chunk = |base: i16, color: i32, rotation: i64| {
        let mut blocks = vec![1; 4096];
        blocks[..4].copy_from_slice(&[-80, 26, 26, -112]);
        let mut bits = vec![0; 2048];
        bits[..2].copy_from_slice(&[0x33, 0x1b]);
        nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"LightPopulated":1i8,
            "Sections":[{"Y":3i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(bits),
                "BlockLight":ByteArray::new(vec![0x33;2048])}],
            "HeightMap":IntArray::new(vec![64;256]),
            "TileEntities":[
                {"id":"minecraft:banner","x":-16,"y":48,"z":0,"Base":base},
                {"id":"minecraft:bed","x":-15,"y":48,"z":0,"color":color},
                {"id":"minecraft:bed","x":-14,"y":48,"z":0,"color":color},
                {"id":"minecraft:skull","x":-13,"y":48,"z":0,"SkullType":3i8,"Rot":rotation}
            ],
            "TileTicks":[
                {"i":"minecraft:standing_banner","x":-16,"y":48,"z":0,"p":1,"t":8},
                {"i":"minecraft:bed","x":-14,"y":48,"z":0,"p":1,"t":8},
                {"i":"minecraft:skull","x":-13,"y":48,"z":0,"p":1,"t":8}
            ]
        }})
    };
    let original = chunk(1, 14, 3);
    store(&src, "region", original.clone())?;
    let fields = concat!(
        r#"ReplaceBlocks="red_banner=blue_banner,red_bed=white_bed,"#,
        r#"player_head={Name:player_head,Properties:{rotation:'7'}}""#
    );
    edit(&src, &dst, fields)?;
    assert_eq!(read(&dst, "region")?, chunk(4, 0, 7));
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn legacy_skulls_filter_by_type_and_keep_owner_on_remount() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };

    let temp = tempfile::tempdir()?;
    let src = temp.path().join("heads");
    let dst = temp.path().join("result");
    let mut ids = vec![0i8; 4096];
    let mut bits = vec![0i8; 2048];
    ids[..4].fill(144u8 as i8);
    bits[..2].copy_from_slice(&[0x51, 0x31]);
    let player = nbt!({"id":"minecraft:skull","x":-16,"y":16,"z":0,"SkullType":3i8,
        "Rot":7i8, "Owner":{"Name":"Test","Properties":{"textures":[{"Value":"original"}]}}});
    let wall = nbt!({"id":"minecraft:skull","x":-15,"y":16,"z":0,"SkullType":3i8,"Rot":1i8});
    let mob = nbt!({"id":"minecraft:skull","x":-14,"y":16,"z":0,"SkullType":4i8,"Rot":5i8});
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(bits)}],
        "TileEntities":[player.clone(),wall.clone(),mob.clone()],
        "TileTicks":[{"x":-16,"y":16,"z":0},{"x":-14,"y":16,"z":0}]
    }});
    store(&src, "region", old.clone())?;
    let world = World::open(&src)?;
    for (name, count) in [
        ("skull", 4),
        ("player_head", 1),
        ("player_wall_head", 1),
        ("creeper_head", 1),
        ("skeleton_skull", 0),
        ("player_head,skull", 4),
    ] {
        let counts = Overlay::preset(Metric::Blocks)
            .with_data(name)?
            .read(&src, Region(-1, 0))?;
        assert_eq!(counts[31], count, "{name}");
    }
    for suffix in ["", " AND #TileEntities = 3"] {
        let q = Query::parse(&format!("Palette = \"air,skull\"{suffix}"))?;
        assert_eq!(world.count_selected(&q.run(&world, None)?), 1);
        let q = Query::parse(&format!("Palette contains dragon_wall_head{suffix}"))?;
        assert_eq!(world.count_selected(&q.run(&world, None)?), 0);
    }
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="player_head=player_wall_head,player_wall_head=dragon_wall_head""#,
    )?;
    let after = read(&dst, "region")?;
    let level = get(&after, "Level").unwrap();
    let Some(Value::ByteArray(bits)) = get(&list(level, "Sections")[0], "Data") else {
        panic!()
    };
    assert_eq!(&bits[..2], &[0x52, 0x31]);
    assert_eq!(list(level, "TileTicks"), [nbt!({"x":-14,"y":16,"z":0})]);
    assert_eq!(
        list(level, "TileEntities"),
        [
            player,
            mob,
            nbt!({"id":"minecraft:skull",
        "x":-15,"y":16,"z":0,"SkullType":5i8,"Rot":1i8})
        ]
    );
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn numeric_beds_track_each_half_and_respect_the_color_version_boundary() -> Result<()> {
    use fastnbt::ByteArray;
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    for version in [0, 1124, 1125, 1343] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("beds");
        let dst = temp.path().join("result");
        let mut ids = vec![0; 4096];
        ids[..5].copy_from_slice(&[26, 26, 26, 26, 1]);
        let mut bits = vec![0; 2048];
        bits[..2].copy_from_slice(&[0xf7u8 as i8, 0xb3u8 as i8]);
        let section = nbt!({"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(bits)});
        let tile = |x, c| nbt!({"id":"minecraft:bed","x":x,"y":16,"z":0,"color":c,"Extra":"keep"});
        let colored = version >= 1125;
        let mut original = nbt!({"Level":{"xPos":-1,"zPos":0,"Sections":[section.clone()]}});
        if let Value::Compound(root) = &mut original {
            if version != 0 {
                root.insert("DataVersion".into(), Value::Int(version));
            }
            if colored && let Some(Value::Compound(level)) = root.get_mut("Level") {
                level.insert(
                    "TileEntities".into(),
                    nbt!([tile(-16, 14i8), tile(-15, 0i8), tile(-14, 15i8)]),
                );
            }
        }
        store(&src, "region", original.clone())?;
        let world = World::open(&src)?;
        for (name, want) in [
            ("bed", 4),
            ("red_bed", if colored { 1 } else { 4 }),
            ("white_bed", i64::from(colored)),
            ("bed,black_bed", 4),
        ] {
            let values = Overlay::preset(Metric::Blocks)
                .with_data(name)?
                .read(&src, Region(-1, 0))?;
            assert_eq!(values[31], want, "{version} {name}");
        }
        let count = if colored { 3 } else { 0 };
        for suffix in ["".to_string(), format!(" AND #TileEntities = {count}")] {
            for (name, found) in [
                ("red_bed", true),
                ("black_bed", colored),
                ("blue_bed", false),
            ] {
                let q = Query::parse(&format!("Palette contains {name}{suffix}"))?;
                assert_eq!(
                    world.count_selected(&q.run(&world, None)?),
                    u64::from(found),
                    "{version} {name} {suffix}"
                );
            }
        }
        for rules in ["bed=air,red_bed=stone", "stone=blue_bed"] {
            assert!(edit(&src, &dst, &format!(r#"ReplaceBlocks="{rules}""#)).is_err());
            assert!(!dst.exists());
        }
        let change = edit(
            &src,
            &dst,
            r#"ReplaceBlocks="red_bed=light_blue_bed,black_bed=bed""#,
        );
        if colored {
            change?;
            let after = read(&dst, "region")?;
            let level = get(&after, "Level").unwrap();
            assert_eq!(list(level, "Sections"), [section]);
            assert_eq!(
                list(level, "TileEntities"),
                [tile(-16, 3i8), tile(-15, 0i8), tile(-14, 15i8)]
            );
        } else {
            assert!(change.is_err());
            assert!(!dst.exists());
            edit(&src, &dst, "ReplaceBlocks=red_bed=air")?;
            let after = read(&dst, "region")?;
            let level = get(&after, "Level").unwrap();
            let Some(Value::ByteArray(ids)) = get(&list(level, "Sections")[0], "Blocks") else {
                panic!()
            };
            assert_eq!(&ids[..5], &[0, 0, 0, 0, 1]);
            assert!(get(level, "TileEntities").is_none());
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn identical_replacements_preserve_numeric_metadata_and_inventories() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut ids = vec![0i8; 4096];
    ids[..4].copy_from_slice(&[54, 63, 35, 1]);
    let mut data = vec![0i8; 2048];
    data[..2].copy_from_slice(&[0x75, 14]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}],
        "TileEntities":[{"x":-16,"y":0,"z":0,"id":"minecraft:chest","Items":[{"Slot":0i8,"Count":37i8,"id":"minecraft:diamond"}]},
            {"x":-15,"y":0,"z":0,"id":"minecraft:sign","Text1":"Welcome"}],
        "TileTicks":[{"x":-16,"y":0,"z":0},{"x":-13,"y":0,"z":0}] }});
    store(&src, "region", old.clone())?;
    let input = fs::read(src.join("region/r.-1.0.mca"))?;
    let same = tmp.path().join("unchanged");
    let rules = "chest=minecraft:chest,minecraft:sign=sign,red_wool=red_wool";
    edit(&src, &same, &format!(r#"ReplaceBlocks="{rules}""#))?;
    assert_eq!(fs::read(same.join("region/r.-1.0.mca"))?, input);

    let mixed = tmp.path().join("other");
    edit(
        &src,
        &mixed,
        &format!(r#"ReplaceBlocks="{rules},stone=dirt""#),
    )?;
    let result = read(&mixed, "region")?;
    let body = get(&result, "Level").unwrap();
    let section = &list(body, "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(data)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&ids[..4], &[54, 63, 35, 3]);
    assert_eq!(&data[..2], &[0x75, 14]);
    assert_eq!(
        list(body, "TileEntities"),
        list(get(&old, "Level").unwrap(), "TileEntities")
    );
    assert_eq!(list(body, "TileTicks"), &[nbt!({"x":-16,"y":0,"z":0})]);
    assert!(
        edit(
            &src,
            &tmp.path().join("overlap"),
            r#"ReplaceBlocks="log=log,oak_log=air""#
        )
        .is_err()
    );
    assert_eq!(fs::read(src.join("region/r.-1.0.mca"))?, input);
    Ok(())
}

#[test]
fn numeric_aliases_keep_orientations_power_piston_data_and_ticks() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut ids = vec![0i8; 4096];
    ids[..10].copy_from_slice(&[36, 64, 55, 90, 67, 27, 143u8 as i8, 78, 1, 5]);
    let mut data = vec![0i8; 2048];
    data[..5].copy_from_slice(&[0x95u8 as i8, 0x2f, 0xb7u8 as i8, 0x7d, 0x20]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}],
        "TileEntities":[{"x":-16,"y":0,"z":0,"id":"minecraft:piston","blockId":1,
            "blockData":5,"facing":5,"progress":0.5f32,"extending":1i8}],
        "TileTicks":[{"x":-14,"y":0,"z":0,"i":"minecraft:redstone_wire","t":8},
            {"x":-8,"y":0,"z":0,"i":"minecraft:stone","t":5}] }});
    store(&src, "region", old.clone())?;
    let input = fs::read(src.join("region/r.-1.0.mca"))?;
    let pairs = [
        ("moving_piston", "piston_extension"),
        ("wooden_door", "oak_door"),
        ("redstone_dust", "redstone_wire"),
        ("portal", "nether_portal"),
        ("stone_stairs", "cobblestone_stairs"),
        ("powered_rail", "golden_rail"),
        ("oak_button", "wooden_button"),
        ("snow", "snow_layer"),
    ];
    for reverse in [false, true] {
        let rules = pairs
            .iter()
            .map(|(a, b)| {
                if reverse {
                    format!("{b}={a}")
                } else {
                    format!("{a}={b}")
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        let same = tmp.path().join(format!("same-{reverse}"));
        edit(&src, &same, &format!(r#"ReplaceBlocks="{rules}""#))?;
        assert_eq!(fs::read(same.join("region/r.-1.0.mca"))?, input);
        let mixed = tmp.path().join(format!("mixed-{reverse}"));
        edit(
            &src,
            &mixed,
            &format!(r#"ReplaceBlocks="{rules},stone=dirt,birch_planks=planks""#),
        )?;
        let result = read(&mixed, "region")?;
        let body = get(&result, "Level").unwrap();
        let section = &list(body, "Sections")[0];
        let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
            panic!()
        };
        let Some(Value::ByteArray(meta)) = get(section, "Data") else {
            panic!()
        };
        assert_eq!(&ids[..10], &[36, 64, 55, 90, 67, 27, 143u8 as i8, 78, 3, 5]);
        assert_eq!(&meta[..5], &[0x95u8 as i8, 0x2f, 0xb7u8 as i8, 0x7d, 0]);
        let prev = get(&old, "Level").unwrap();
        assert_eq!(list(body, "TileEntities"), list(prev, "TileEntities"));
        assert_eq!(list(body, "TileTicks"), &list(prev, "TileTicks")[..1]);
    }
    // An explicit tile replacement must still run, without resetting
    // the piston or changing the door in the other half of the byte.
    let template = tmp.path().join("template");
    edit(
        &src,
        &template,
        r#"ReplaceBlocks="moving_piston=piston_extension;{id:'minecraft:piston',progress:0.75f}""#,
    )?;
    let result = read(&template, "region")?;
    let body = get(&result, "Level").unwrap();
    assert_eq!(
        list(body, "TileEntities"),
        &[nbt!({"id":"minecraft:piston","progress":0.75f32,"x":-16,"y":0,"z":0})]
    );
    assert_eq!(
        get(&list(body, "Sections")[0], "Data"),
        get(&list(get(&old, "Level").unwrap(), "Sections")[0], "Data")
    );
    assert_eq!(fs::read(src.join("region/r.-1.0.mca"))?, input);
    Ok(())
}

#[test]
fn property_edits_keep_only_the_matching_block_entities() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut data = vec![0_i64; 256];
    data[0] = 0x121;
    let entity = |x, id| nbt!({"x":x,"y":-16,"z":0,"id":id,"Items":[{"Slot":0i8,"Count":37i8,"id":"minecraft:diamond"}]});
    let a = entity(-16, "minecraft:chest");
    let b = entity(-15, "minecraft:barrel");
    let c = entity(-14, "minecraft:chest");
    let state = |dir| nbt!({"Name":"minecraft:chest","Properties":{"facing":dir}});
    let old = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,"Status":"minecraft:full",
      "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:air"},state("east"),{"Name":"minecraft:barrel"}],
      "data":LongArray::new(data)}}],
      "block_entities":[a.clone(),b.clone(),c.clone()],"block_ticks":[a.clone(),b.clone(),c.clone()]});
    store(&src, "region", old.clone())?;
    let dst = tmp.path().join("properties");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="chest={Name:'minecraft:chest',Properties:{facing:'west'}},barrel=stone""#,
    )?;
    let result = read(&dst, "region")?;
    assert_eq!(list(&result, "block_entities"), &[a, c]);
    assert!(list(&result, "block_ticks").is_empty());
    let states = get(&list(&result, "sections")[0], "block_states").unwrap();
    assert_eq!(list(states, "palette")[0], state("west"));
    let dst = tmp.path().join("template");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="chest=chest;{id:'minecraft:chest',CustomName:'Empty'}""#,
    )?;
    let result = read(&dst, "region")?;
    let entities = list(&result, "block_entities");
    assert_eq!(entities.len(), 3);
    assert_eq!(entities[0], b);
    for entity in &entities[1..] {
        assert_eq!(get(entity, "CustomName"), Some(&nbt!("Empty")));
        assert!(get(entity, "Items").is_none());
    }
    let states = get(&list(&result, "sections")[0], "block_states").unwrap();
    assert_eq!(list(states, "palette")[0], state("east"));
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn lighting_legacy_furnaces_keeps_facing_and_items_but_clears_stale_ticks() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut ids = vec![0i8; 4096];
    ids[..9].copy_from_slice(&[61, 61, 61, 61, 62, 62, 62, 62, 54]);
    let mut data = vec![0i8; 2048];
    data[..5].copy_from_slice(&[0x32, 0x54, 0x32, 0x54, 5]);
    let entities: Vec<_> = (0..9)
        .map(|i| {
            let name = if i == 8 {
                "minecraft:chest"
            } else {
                "minecraft:furnace"
            };
            nbt!({"x":-16+i,"y":0,"z":0,"id":name,"BurnTime":120i16,
            "Items":[{"Slot":0i8,"Count":i as i8+1,"id":"minecraft:iron_ore"}]})
        })
        .collect();
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data.clone())}],
        "TileEntities":entities.clone(),
        "TileTicks":[{"x":-16,"y":0,"z":0},{"x":-12,"y":0,"z":0},{"x":-8,"y":0,"z":0}] }});
    store(&src, "region", old.clone())?;
    let dst = tmp.path().join("lit");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="furnace=furnace_on,chest=air""#,
    )?;
    let result = read(&dst, "region")?;
    let body = get(&result, "Level").unwrap();
    let section = &list(body, "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    assert_eq!(&ids[..9], &[62, 62, 62, 62, 62, 62, 62, 62, 0]);
    data[4] = 0;
    assert_eq!(
        get(section, "Data"),
        Some(&Value::ByteArray(ByteArray::new(data)))
    );
    assert_eq!(list(body, "TileEntities"), &entities[..8]);
    assert_eq!(list(body, "TileTicks"), &[nbt!({"x":-12,"y":0,"z":0})]);
    let generic = tmp.path().join("generic");
    edit(&src, &generic, "ReplaceBlocks=furnace_on=furnace")?;
    assert_eq!(
        fs::read(src.join("region/r.-1.0.mca"))?,
        fs::read(generic.join("region/r.-1.0.mca"))?
    );
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn remount_signs_keeps_the_text_and_rotates_only_valid_vanilla_states() -> Result<()> {
    use fastnbt::ByteArray;
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut ids = vec![0i8; 4096];
    ids[..8].copy_from_slice(&[63, 63, 68, 68, 68, 63, 68, 1]);
    ids[261..263].fill(3); // Dirt above the two modded blocks bounds height repair.
    let mut data = vec![0i8; 2048];
    data[..4].copy_from_slice(&[0x2c, 0x52, 0x71, 0x04]);
    let mut add = vec![0i8; 2048];
    add[2..4].copy_from_slice(&[0x10, 0x01]);
    let entities: Vec<_> = (0..7)
        .map(|i| {
            nbt!({
                "x":-16+i,"y":0,"z":0,"id":"minecraft:sign","Text1":format!("Line {i}"),
                "custom":{"Name":"世界","Slot":i as i8}
            })
        })
        .collect();
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data),
            "Add":ByteArray::new(add.clone())}],
        "TileEntities":entities.clone(),"TileTicks":[{"x":-16,"y":0,"z":0},{"x":-12,"y":0,"z":0}] }});
    store(&src, "region", old.clone())?;
    let dst = tmp.path().join("aliases");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="standing_sign=oak_sign,wall_sign=oak_wall_sign""#,
    )?;
    assert_eq!(
        fs::read(src.join("region/r.-1.0.mca"))?,
        fs::read(dst.join("region/r.-1.0.mca"))?
    );
    let dst = tmp.path().join("swap");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="oak_sign=wall_sign,oak_wall_sign=sign,stone=wall_sign""#,
    )?;
    let output = read(&dst, "region")?;
    let body = get(&output, "Level").unwrap();
    let section = &list(body, "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(data)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&ids[..8], &[68, 68, 63, 63, 68, 63, 68, 68]);
    assert_eq!(&data[..4], &[0x45, 0xc8u8 as i8, 0x71, 0x24]);
    assert_eq!(
        get(section, "Add"),
        Some(&Value::ByteArray(ByteArray::new(add)))
    );
    assert_eq!(list(body, "TileEntities"), &entities);
    assert_eq!(list(body, "TileTicks"), &[nbt!({"x":-12,"y":0,"z":0})]);
    assert!(
        edit(
            &src,
            &tmp.path().join("bad"),
            r#"ReplaceBlocks="sign=stone,oak_sign=dirt""#
        )
        .is_err()
    );
    assert!(!tmp.path().join("bad").exists());
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn door_material_keeps_both_halves_without_inheriting_unrelated_records() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("result");
    let door = |name: &str, half: &str| nbt!({"Name":name,"Properties":{"half":half,"hinge":"right","facing":"east","open":"true","powered":"false"}});
    let air = nbt!({"Name":"minecraft:air"});
    let mut lower = vec![0_i64; 256];
    lower[240] = 0x321;
    let mut upper = vec![0_i64; 256];
    upper[0] = 1;
    let old = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,
        "sections":[
            {"Y":-1i8,"block_states":{"palette":[air.clone(),door("minecraft:oak_door","lower"),
                {"Name":"minecraft:oak_log","Properties":{"axis":"x"}},
                door("mod:oak_door","upper")],"data":LongArray::new(lower)}},
            {"Y":0i8,"block_states":{"palette":[air,door("minecraft:oak_door","upper")],
                "data":LongArray::new(upper)}}],
        "block_entities":[{"x":-16,"y":-1,"z":0,"id":"minecraft:chest"}],
        "block_ticks":[{"x":-16,"y":0,"z":0,"i":"minecraft:oak_door"}]});
    store(&src, "region", old.clone())?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="oak_door=waxed_copper_door,oak_log={Name:birch_log,Properties:{axis:z}},mod:oak_door=birch_door""#,
    )?;
    let new = read(&dst, "region")?;
    let sections = list(&new, "sections");
    let bottom = list(get(&sections[0], "block_states").unwrap(), "palette");
    let top = list(get(&sections[1], "block_states").unwrap(), "palette");
    assert_eq!(bottom[1], door("minecraft:waxed_copper_door", "lower"));
    assert_eq!(top[0], door("minecraft:waxed_copper_door", "upper"));
    assert_eq!(
        bottom[2],
        nbt!({"Name":"minecraft:birch_log","Properties":{"axis":"z"}})
    );
    assert_eq!(bottom[3], nbt!({"Name":"minecraft:birch_door"}));
    assert!(list(&new, "block_entities").is_empty());
    assert!(list(&new, "block_ticks").is_empty());
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn incompatible_leaf_properties_leave_the_source_intact_and_no_output() -> Result<()> {
    for (version, fields, message) in [
        (
            1343,
            "distance:'3'",
            "numeric blocks cannot store these properties",
        ),
        (
            1343,
            "decayable:'false',persistent:'false'",
            "unknown minecraft:birch_leaves property persistent",
        ),
        (
            1496,
            "persistent:'true'",
            "DataVersion 1496 require decayable or check_decay",
        ),
        (
            1497,
            "check_decay:'true'",
            "DataVersion 1497 require persistent or distance",
        ),
        (
            3081,
            "waterlogged:'true'",
            "waterlogging requires DataVersion 3082 or later, got 3081",
        ),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("result");
        let root = match version {
            1343 => nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"Sections":[{
                "Y":0i8,"Blocks":fastnbt::ByteArray::new(vec![18;4096]),
                "Data":fastnbt::ByteArray::new(vec![0;2048])}]}}),
            1496 | 1497 => nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,"Sections":[{
                "Y":0i8,"Palette":[{"Name":"minecraft:oak_leaves"}],
                "BlockStates":LongArray::new(vec![0;256])}]}}),
            _ => nbt!({"DataVersion":version,"xPos":-1,"zPos":0,"yPos":-4,"sections":[{
                "Y":0i8,"block_states":{"palette":[{"Name":"minecraft:oak_leaves"}]}}]}),
        };
        store(&src, "region", root)?;
        let path = src.join("region/r.-1.0.mca");
        let before = fs::read(&path)?;
        let rule =
            format!(r#"ReplaceBlocks="oak_leaves={{Name:birch_leaves,Properties:{{{fields}}}}}""#);
        let error = edit(&src, &dst, &rule).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        assert!(!dst.exists());
        assert_eq!(fs::read(path)?, before);
    }
    Ok(())
}

#[test]
fn named_materials_keep_distinct_placements_and_respect_explicit_states() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for modern in [false, true] {
        let root = temp.path().join(if modern { "compact" } else { "classic" });
        let src = root.join("source");
        let dst = root.join("edited");
        let state = |name: &str, props: Value| {
            if modern {
                nbt!({"id":name,"properties":props})
            } else {
                nbt!({"Name":name,"Properties":props})
            }
        };
        let slab =
            |name: &str, half: &str, wet: &str| state(name, nbt!({"type":half,"waterlogged":wet}));
        let sides = nbt!({"north":"true","west":"false","south":"false","east":"true","waterlogged":"true"});
        let wall = nbt!({"up":"false","north":"low","west":"none","south":"tall","east":"none","waterlogged":"false"});
        let air = if modern {
            nbt!({"":"minecraft:air"})
        } else {
            nbt!({"Name":"minecraft:air"})
        };
        let mut data = vec![0_i64; 256];
        let leaves = nbt!({"distance":"5","persistent":"true","waterlogged":"true"});
        let facing = nbt!({"facing":"west"});
        data[0] = 0x0ba9_8765_4321;
        let original = nbt!({"DataVersion":if modern {5141} else {3465},"xPos":-1,"zPos":0,"yPos":-4,
            "sections":[{"Y":-4i8,"block_states":{"palette":[air.clone(),
                slab("minecraft:oak_slab","double","false"),
                slab("minecraft:oak_slab","top","true"),
                slab("minecraft:birch_slab","top","false"),
                state("minecraft:oak_fence",sides.clone()),
                state("minecraft:glass_pane",sides.clone()),
                state("minecraft:brick_wall",wall.clone()),
                state("mod:oak_fence",sides.clone()),
                state("minecraft:oak_leaves",leaves.clone()),
                state("minecraft:birch_leaves",leaves.clone()),
                state("minecraft:chipped_anvil",facing.clone()),
                state("minecraft:red_glazed_terracotta",facing.clone())],
                "data":LongArray::new(data)}}],
            "block_entities":[{"x":-16,"y":-64,"z":0,"id":"minecraft:chest"}],
            "block_ticks":[{"x":-15,"y":-64,"z":0,"i":"minecraft:oak_slab"}]});
        store(&src, "region", original.clone())?;
        edit(
            &src,
            &dst,
            concat!(
                r#"ReplaceBlocks="oak_slab=quartz_slab,birch_slab={Name:spruce_slab,Properties:{type:bottom,waterlogged:'false'}},"#,
                r#"oak_fence=birch_fence,glass_pane=blue_stained_glass_pane,brick_wall=cobblestone_wall,mod:oak_fence=oak_fence,"#,
                r#"oak_leaves=acacia_leaves,birch_leaves={Name:dark_oak_leaves,Properties:{persistent:'false'}},"#,
                r#"chipped_anvil=anvil,red_glazed_terracotta=black_glazed_terracotta""#
            ),
        )?;
        let result = read(&dst, "region")?;
        let states = get(&list(&result, "sections")[0], "block_states").unwrap();
        let palette = list(states, "palette");
        let Some(Value::LongArray(packed)) = get(states, "data") else {
            panic!("missing block indices")
        };
        let expected = [
            slab("minecraft:quartz_slab", "double", "false"),
            slab("minecraft:quartz_slab", "top", "true"),
            slab("minecraft:spruce_slab", "bottom", "false"),
            state("minecraft:birch_fence", sides.clone()),
            state("minecraft:blue_stained_glass_pane", sides),
            state("minecraft:cobblestone_wall", wall),
            if modern {
                nbt!({"":"minecraft:oak_fence"})
            } else {
                nbt!({"Name":"minecraft:oak_fence"})
            },
            state("minecraft:acacia_leaves", leaves),
            state(
                "minecraft:dark_oak_leaves",
                nbt!({"persistent":"false","distance":"5","waterlogged":"true"}),
            ),
            state("minecraft:anvil", facing.clone()),
            state("minecraft:black_glazed_terracotta", facing),
        ];
        assert_eq!(palette.len(), expected.len() + 1);
        assert_eq!(packed.len(), 256);
        // A writer can renumber palette entries in first-use order.
        for i in 0..4096 {
            let index = (packed[i / 16] >> (4 * (i % 16))) & 15;
            assert_eq!(
                &palette[index as usize],
                expected.get(i).unwrap_or(&air),
                "block {i}"
            );
        }
        assert!(list(&result, "block_entities").is_empty());
        assert!(list(&result, "block_ticks").is_empty());
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn rail_changes_preserve_shared_shapes_without_transferring_detector_power() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for modern in [false, true] {
        let root = temp.path().join(if modern { "compact" } else { "classic" });
        let src = root.join("source");
        let dst = root.join("edited");
        let state = |name: &str, props: Value| {
            if modern {
                nbt!({"id":name,"properties":props})
            } else {
                nbt!({"Name":name,"Properties":props})
            }
        };
        let incline = nbt!({"shape":"ascending_west","powered":"true","waterlogged":"true"});
        let flat = nbt!({"shape":"east_west","powered":"true","waterlogged":"false"});
        let bend = nbt!({"shape":"north_east","waterlogged":"true"});
        let cases = [
            (
                state("minecraft:powered_rail", incline.clone()),
                state("minecraft:activator_rail", incline.clone()),
            ),
            (
                state("minecraft:detector_rail", flat.clone()),
                state(
                    "minecraft:rail",
                    nbt!({"shape":"east_west","waterlogged":"false"}),
                ),
            ),
            (
                state("minecraft:activator_rail", incline.clone()),
                state(
                    "minecraft:detector_rail",
                    nbt!({"shape":"ascending_west","waterlogged":"true","powered":"false"}),
                ),
            ),
            (
                state("minecraft:rail", bend),
                state(
                    "minecraft:powered_rail",
                    nbt!({"shape":"north_south","waterlogged":"true","powered":"false"}),
                ),
            ),
            (
                state("minecraft:rail", nbt!({"shape":"ascending_north"})),
                state(
                    "minecraft:powered_rail",
                    nbt!({"shape":"ascending_north","powered":"false"}),
                ),
            ),
            (
                state("mod:powered_rail", flat),
                if modern {
                    nbt!({"":"minecraft:rail"})
                } else {
                    nbt!({"Name":"minecraft:rail"})
                },
            ),
        ];
        let sections = cases
            .iter()
            .enumerate()
            .map(|(y, (old, _))| nbt!({"Y":y as i8,"block_states":{"palette":[old.clone()]}}))
            .collect::<Vec<_>>();
        let original = nbt!({"DataVersion":if modern {5141} else {3465},"xPos":-1,"zPos":0,
            "sections":sections,
            "block_entities":[{"x":-16,"y":16,"z":0,"id":"minecraft:chest"}],
            "fluid_ticks":[{"x":-16,"y":0,"z":0,"i":"minecraft:water","t":4,"p":-1}],
            "block_ticks":[{"x":-16,"y":16,"z":0,"i":"minecraft:detector_rail"}]});
        store(&src, "region", original.clone())?;
        edit(
            &src,
            &dst,
            concat!(
                r#"ReplaceBlocks="powered_rail=activator_rail,detector_rail=rail,"#,
                r#"activator_rail=detector_rail,rail=powered_rail,mod:powered_rail=rail""#,
            ),
        )?;
        let result = read(&dst, "region")?;
        let sections = list(&result, "sections");
        assert_eq!(sections.len(), cases.len());
        for (section, (_, expected)) in sections.iter().zip(&cases) {
            let blocks = get(section, "block_states").unwrap();
            assert_eq!(list(blocks, "palette"), std::slice::from_ref(expected));
        }
        assert!(list(&result, "block_entities").is_empty());
        assert!(list(&result, "block_ticks").is_empty());
        assert_eq!(list(&result, "fluid_ticks"), list(&original, "fluid_ticks"));
        for (label, fields, wet) in [
            ("reshape", "shape:east_west", "true"),
            ("drain", "shape:east_west,waterlogged:'false'", "false"),
        ] {
            let explicit = root.join(label);
            let rule =
                format!(r#"ReplaceBlocks="powered_rail={{Name:rail,Properties:{{{fields}}}}}""#);
            edit(&src, &explicit, &rule)?;
            let result = read(&explicit, "region")?;
            let blocks = get(&list(&result, "sections")[0], "block_states").unwrap();
            assert_eq!(
                list(blocks, "palette"),
                [state(
                    "minecraft:rail",
                    nbt!({"shape":"east_west","waterlogged":wet})
                )]
            );
            let ticks = list(&result, "fluid_ticks");
            if wet == "true" {
                assert_eq!(ticks, list(&original, "fluid_ticks"));
            } else {
                assert!(ticks.is_empty());
            }
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn numeric_materials_keep_orientation_without_touching_extended_ids() -> Result<()> {
    use fastnbt::ByteArray;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("result");
    let mut ids = vec![0_i8; 4096];
    ids[..8].copy_from_slice(&[64, 64, 107, 96, 67, 17, 17, 64]);
    ids[8..14].copy_from_slice(&[18, -95, -21, -111, 18, -111]);
    // Height repair can skip the extended IDs under opaque stone.
    ids[256 + 7] = 1;
    ids[256 + 12..256 + 14].fill(1);
    let mut data = vec![0_i8; 2048];
    data[..4].copy_from_slice(&[0xb7u8 as i8, 0xdeu8 as i8, 0x87u8 as i8, 0xa4u8 as i8]);
    let mut add = vec![0_i8; 2048];
    add[3] = 0x10;
    add[6] = 0x11;
    data[4..7].copy_from_slice(&[0x5c, 0xb2u8 as i8, 0xbcu8 as i8]);
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data),
            "Add":ByteArray::new(add.clone())}]}});
    store(&src, "region", old.clone())?;
    edit(
        &src,
        &dst,
        concat!(
            r#"ReplaceBlocks="wooden_door=iron_door,oak_fence_gate=spruce_fence_gate,"#,
            "oak_trapdoor=iron_trapdoor,stone_stairs=oak_stairs,oak_log=dark_oak_log,",
            "oak_leaves=dark_oak_leaves,dark_oak_leaves=birch_leaves,",
            r#"white_glazed_terracotta=black_glazed_terracotta,damaged_anvil=anvil""#
        ),
    )?;
    let new = read(&dst, "region")?;
    let section = &list(get(&new, "Level").unwrap(), "Sections")[0];
    let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(data)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&ids[..8], &[71, 71, -73, -89, 53, -94, -94, 64]);
    assert_eq!(&ids[8..14], &[-95, 18, -6, -111, 18, -111]);
    // Both decay flags on dark oak (12 | 1), persistent birch (4 | 2).
    assert_eq!(&data[4..7], &[0x6d, 0x32, 0xbcu8 as i8]);
    assert_eq!(
        &data[..4],
        &[0xb7u8 as i8, 0xdeu8 as i8, 0x97u8 as i8, 0xa5u8 as i8]
    );
    assert_eq!(
        get(section, "Add"),
        Some(&Value::ByteArray(ByteArray::new(add)))
    );
    assert_eq!(read(&src, "region")?, old);
    Ok(())
}

#[test]
fn shulker_recolors_keep_inventories_but_respect_explicit_templates() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let entity = |x| {
        nbt!({"x":x,"y":-15,"z":0,"id":"minecraft:shulker_box","Lock":"Key",
        "Items":[{"Slot":2i8,"Count":37i8,"id":"minecraft:diamond"}]})
    };
    for modern in [false, true] {
        let state = |id: &str, facing: &str| {
            if modern {
                nbt!({"id":id,"properties":{"facing":facing}})
            } else {
                nbt!({"Name":id,"Properties":{"facing":facing}})
            }
        };
        let root = temp.path().join(if modern { "compact" } else { "classic" });
        let src = root.join("source");
        let mut data = vec![0_i64; 256];
        data[16] = 0x4321;
        let a = entity(-16);
        let b = entity(-15);
        let air = if modern {
            nbt!({"":"minecraft:air"})
        } else {
            nbt!({"Name":"minecraft:air"})
        };
        let original = nbt!({"DataVersion":if modern {5000} else {3465},"xPos":-1,"zPos":0,"yPos":-4,
            "sections":[{"Y":-1i8,"block_states":{"palette":[air,
                state("minecraft:shulker_box","down"),state("minecraft:red_shulker_box","east"),
                state("minecraft:blue_shulker_box","south"),state("mod:red_shulker_box","north")],
                "data":LongArray::new(data)}}],
            "block_entities":[a.clone(),b.clone(),entity(-14),entity(-13)],"block_ticks":[a.clone(),b.clone()]});
        store(&src, "region", original.clone())?;
        let dst = root.join("result");
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="shulker_box=red_shulker_box,red_shulker_box={Name:'minecraft:shulker_box',Properties:{facing:'west'}},blue_shulker_box=white_shulker_box;{id:'minecraft:shulker_box',CustomName:'New'},mod:red_shulker_box=white_shulker_box""#,
        )?;
        let result = read(&dst, "region")?;
        let entities = list(&result, "block_entities");
        assert_eq!(entities.len(), 3);
        assert_eq!(&entities[..2], &[a, b]);
        assert_eq!(get(&entities[2], "CustomName"), Some(&nbt!("New")));
        assert_eq!(get(&entities[2], "x"), Some(&nbt!(-14)));
        assert!(get(&entities[2], "Items").is_none());
        assert!(list(&result, "block_ticks").is_empty());
        let states = get(&list(&result, "sections")[0], "block_states").unwrap();
        let palette = list(states, "palette");
        assert_eq!(palette[1], state("minecraft:red_shulker_box", "down"));
        assert_eq!(palette[2], state("minecraft:shulker_box", "west"));
        assert_eq!(palette[3], state("minecraft:white_shulker_box", "south"));
        assert_ne!(palette[4], state("minecraft:white_shulker_box", "north"));
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn numeric_shulker_recolors_leave_invalid_and_extended_ids_untouched() -> Result<()> {
    use fastnbt::ByteArray;
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let mut ids = vec![0_i8; 4096];
    ids[..8].fill(233_u8 as i8);
    ids[256..264].fill(1);
    let mut data = vec![0_i8; 2048];
    data[..4].copy_from_slice(&[0x10, 0x32, 0x54, 0x36]);
    let mut add = vec![0_i8; 2048];
    add[3] = 0x10;
    let boxes = (0..8)
        .map(|i| {
            nbt!({"x":i-16,"y":0,"z":0,"id":"minecraft:shulker_box",
        "Items":[{"Slot":1i8,"Count":i as i8,"id":"minecraft:coal"}]})
        })
        .collect::<Vec<_>>();
    let original = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(ids.clone()),"Data":ByteArray::new(data.clone()),"Add":ByteArray::new(add.clone())}],
        "TileEntities":boxes.clone()}});
    store(&src, "region", original.clone())?;
    let dst = temp.path().join("blue");
    edit(&src, &dst, "ReplaceBlocks=red_shulker_box=blue_shulker_box")?;
    let result = read(&dst, "region")?;
    let level = get(&result, "Level").unwrap();
    let section = &list(level, "Sections")[0];
    ids[..6].fill(230_u8 as i8);
    for (key, values) in [("Blocks", ids), ("Data", data), ("Add", add)] {
        assert_eq!(
            get(section, key),
            Some(&Value::ByteArray(ByteArray::new(values)))
        );
    }
    assert_eq!(list(level, "TileEntities"), boxes);
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn hanging_sign_mounts_translate_or_reject_the_direction_before_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = || {
        let mut data = vec![0_i64; 256];
        data[0] = 0x21;
        LongArray::new(data)
    };
    let chunk = |rotation: &str| {
        nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,
        "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:air"},
            {"Name":"minecraft:oak_hanging_sign","Properties":{"rotation":rotation,"attached":"true","waterlogged":"true"}},
            {"Name":"minecraft:birch_wall_hanging_sign","Properties":{"facing":"east","waterlogged":"false"}}
        ],"data":data()}}],
        "block_entities":[
            {"id":"minecraft:hanging_sign","x":-16,"y":0,"z":0,"is_waxed":1i8,"front_text":{"messages":["A","B","C","D"]}},
            {"id":"minecraft:hanging_sign","x":-15,"y":0,"z":0,"back_text":{"messages":["1","2","3","4"]}}
        ]})
    };
    let swap = r#"ReplaceBlocks="oak_hanging_sign=birch_wall_hanging_sign,birch_wall_hanging_sign=oak_hanging_sign""#;
    let src = temp.path().join("source");
    let dst = temp.path().join("turned");
    let original = chunk("14");
    store(&src, "region", original.clone())?;
    edit(&src, &dst, swap)?;
    let output = read(&dst, "region")?;
    assert_eq!(
        get(&output, "block_entities"),
        get(&original, "block_entities")
    );
    let states = get(&list(&output, "sections")[0], "block_states").unwrap();
    assert_eq!(
        list(states, "palette")[0],
        nbt!({"Name":"minecraft:birch_wall_hanging_sign",
        "Properties":{"facing":"south","waterlogged":"true"}})
    );
    assert_eq!(
        list(states, "palette")[1],
        nbt!({"Name":"minecraft:oak_hanging_sign",
        "Properties":{"rotation":"12","attached":"false","waterlogged":"false"}})
    );
    let bad = temp.path().join("malformed");
    let failed = temp.path().join("failed");
    let malformed = chunk("16");
    store(&bad, "region", malformed.clone())?;
    assert!(edit(&bad, &failed, swap).is_err());
    assert!(!failed.exists());
    let corrected = temp.path().join("corrected");
    edit(
        &bad,
        &corrected,
        r#"ReplaceBlocks="oak_hanging_sign={Name:'minecraft:birch_wall_hanging_sign',Properties:{facing:'west',waterlogged:'false'}}""#,
    )?;
    let result = read(&corrected, "region")?;
    assert_eq!(
        get(&result, "block_entities"),
        get(&malformed, "block_entities")
    );
    let states = get(&list(&result, "sections")[0], "block_states").unwrap();
    assert_eq!(
        list(states, "palette")[0],
        nbt!({"Name":"minecraft:birch_wall_hanging_sign",
        "Properties":{"facing":"west","waterlogged":"false"}})
    );
    assert_eq!(read(&bad, "region")?, malformed);
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}
