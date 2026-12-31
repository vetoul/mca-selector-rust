use super::*;
use fastnbt::ByteArray;
use mca_selector::{
    overlay::{Metric, Overlay},
    query::Query,
};

// Contiguous nibbles put the double slab next to seamless smooth stone
// and the empty cauldron next to the first water level.
const ORIGINAL: [(u8, u8); 10] = [
    (44, 0),
    (44, 8),
    (43, 0),
    (43, 8),
    (118, 0),
    (118, 1),
    (118, 2),
    (118, 3),
    (44, 8),
    (118, 1),
];

fn fixture(src: &Path, cover_mods: bool) -> Result<Value> {
    let mut ids = vec![0i8; 4096];
    let mut data = vec![0i8; 2048];
    for (i, (block, meta)) in ORIGINAL.into_iter().enumerate() {
        ids[i] = block as i8;
        data[i / 2] |= (meta << (4 * (i % 2))) as i8;
    }
    // Bound height repair with stone above the two modded controls.
    if cover_mods {
        ids[264..266].fill(1);
    }
    let mut add = vec![0i8; 2048];
    add[4] = 0x11; // Same low bytes, different extended IDs.
    let chunk = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),
        "Data":ByteArray::new(data),"Add":ByteArray::new(add)}]}});
    store(src, "region", chunk.clone())?;
    Ok(chunk)
}

#[test]
fn modern_and_historical_names_share_counts_without_double_counting() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("world");
    fixture(&src, false)?;
    let world = World::open(&src)?;
    for (names, count) in [
        ("smooth_stone_slab", 3),
        ("stone_slab", 2),
        ("stone_slab_top", 1),
        ("smooth_stone", 1),
        ("water_cauldron", 3),
        ("cauldron", 4),
        ("stone_slab_top,smooth_stone_slab,stone_slab", 3),
        ("water_cauldron,cauldron", 4),
        ("mod:water_cauldron,mod:smooth_stone_slab", 0),
    ] {
        let actual = Overlay::preset(Metric::Blocks)
            .with_data(names)?
            .read(&src, Region(-1, 0))?[31];
        assert_eq!(actual, count, "{names}");
        for other in ["", " AND #TileEntities = 0"] {
            let expr = format!(r#"Palette contains "{names}"{other}"#);
            let matches = Query::parse(&expr)?.run(&world, None)?;
            assert_eq!(
                world.count_selected(&matches),
                u64::from(count != 0),
                "{expr}"
            );
        }
    }
    Ok(())
}

#[test]
fn exact_numeric_palettes_require_every_original_block_id() -> Result<()> {
    // Each name occupies two rows in the Java 2.9 numeric block table.
    // The first two columns contain one ID each. The third mixes both,
    // the fourth adds stone, and the fifth contains only stone.
    let cases: [(&str, u8, u8, u8); 9] = [
        ("redstone_lamp", 123, 124, 0),
        ("redstone_ore", 73, 74, 0),
        ("redstone_torch", 75, 76, 5),
        ("redstone_wall_torch", 75, 76, 1),
        ("repeater", 93, 94, 0),
        ("comparator", 149, 150, 0),
        ("daylight_detector", 151, 178, 0),
        ("dead_bush", 31, 32, 0),
        ("furnace", 61, 62, 2),
    ];
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("region");
    fs::create_dir(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    for (z, &(_, a, b, meta)) in cases.iter().enumerate() {
        for x in 0..5 {
            let mut ids = vec![(if x == 1 { b } else { a }) as i8; 4096];
            let mut data = vec![(meta * 17) as i8; 2048];
            if x >= 2 {
                ids[1] = b as i8;
            }
            if x == 3 {
                ids[2] = 1;
                data[1] &= !15;
            } else if x == 4 {
                ids.fill(1);
                data.fill(0);
            }
            let chunk = nbt!({"DataVersion":1343,"Level":{"xPos":x as i32,"zPos":z as i32,
                "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}]}});
            writer.push(z * 32 + x, 1, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
        }
    }
    writer.finish()?;
    let world = World::open(temp.path())?;
    for (z, (name, ..)) in cases.into_iter().enumerate() {
        for (op, expected) in [
            ("=", [false, false, true, false, false]),
            ("!=", [true, true, false, true, true]),
            ("contains", [true, true, true, true, false]),
            ("!contains", [false, false, false, false, true]),
            ("intersects", [true, true, true, true, false]),
        ] {
            for extra in ["", " AND #TileEntities = 0"] {
                let expr = format!("Palette {op} {name}{extra}");
                let selected = Query::parse(&expr)?.run(&world, None)?;
                let actual: [bool; 5] =
                    std::array::from_fn(|x| selected.contains(x as i32, z as i32));
                assert_eq!(actual, expected, "{expr}");
            }
        }
    }
    // Distinct aliases still refer to just one state.
    let only_off = Query::parse("Palette = redstone_lamp_off")?.run(&world, None)?;
    assert!(only_off.contains(0, 0) && !only_off.contains(2, 0));
    Ok(())
}

#[test]
fn custom_namespace_in_an_old_mapping_never_aliases_vanilla_blocks() -> Result<()> {
    use mca_selector::changes::NumericBlockError;

    const CUSTOM: &str = "infested_chiseled:stone_bricks";
    const VANILLA: &str = "minecraft:infested_chiseled_stone_bricks";
    let count = |dir: &Path, name: &str| -> Result<i64> {
        Ok(Overlay::preset(Metric::Blocks)
            .with_data(name)?
            .read(dir, Region(-1, 0))?[31])
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("numeric");
    let mut ids = vec![1i8; 4096];
    ids[..2].fill(97);
    let mut data = vec![0i8; 2048];
    data[0] = 0x45; // Chiseled and cracked infested bricks share a byte.
    let old = nbt!({"DataVersion":1343,"Level":{"Sections":[
        {"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}]}});
    store(&src, "region", old.clone())?;
    let world = World::open(&src)?;
    for (name, expected) in [(CUSTOM, 0), (VANILLA, 1)] {
        let query = Query::parse(&format!("Palette contains {name}"))?;
        assert_eq!(
            world.count_selected(&query.run(&world, None)?),
            u64::from(expected != 0)
        );
        assert_eq!(count(&src, name)?, expected);
    }

    let rule = format!("ReplaceBlocks={CUSTOM}=stone");
    let skipped = tmp.path().join("skipped");
    edit(&src, &skipped, &rule)?;
    assert_eq!(read(&skipped, "region")?, old);
    let rejected = tmp.path().join("rejected");
    let err = edit(&src, &rejected, &format!("ReplaceBlocks=stone={CUSTOM}")).unwrap_err();
    assert!(matches!(err.downcast_ref(), Some(NumericBlockError::UnknownId(id)) if id == CUSTOM));
    assert!(!rejected.exists());
    let replaced = tmp.path().join("replaced");
    edit(&src, &replaced, &format!("ReplaceBlocks={VANILLA}=stone"))?;
    assert_eq!(count(&replaced, "stone")?, 4095);
    assert_eq!(count(&replaced, "infested_cracked_stone_bricks")?, 1);
    assert_eq!(read(&src, "region")?, old);

    let named = tmp.path().join("named");
    let dst = tmp.path().join("edited");
    let section = |y: i8, id: &str| nbt!({"Y":y,"block_states":{"palette":[{"Name":id}]}});
    store(
        &named,
        "region",
        nbt!({"DataVersion":3465,"yPos":-4,"sections":[section(0,CUSTOM),section(1,VANILLA)]}),
    )?;
    assert_eq!(count(&named, CUSTOM)?, 4096);
    edit(&named, &dst, &rule)?;
    assert_eq!(count(&dst, "stone")?, 4096);
    assert_eq!(count(&dst, VANILLA)?, 4096);
    Ok(())
}

#[test]
fn unknown_opacity_aborts_an_alias_edit_before_publishing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("world");
    let original = fixture(&src, false)?;
    let dst = tmp.path().join("rejected");
    let error = edit(&src, &dst, "ReplaceBlocks=smooth_stone_slab=quartz_slab").unwrap_err();
    assert!(matches!(
        error.downcast_ref::<UnknownHeightBlock>(),
        Some(UnknownHeightBlock::Numeric(300 | 374))
    ));
    assert!(!dst.exists());
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn numeric_aliases_preserve_slab_placement_and_filled_levels() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("world");
    let original = fixture(&src, true)?;
    let cases = [
        (
            "smooth_stone_slab=quartz_slab,water_cauldron=cauldron",
            [(44, 7), (44, 15), (43, 7)],
            [0, 0, 0, 0],
        ),
        (
            "smooth_stone_slab={Name:smooth_stone_slab,Properties:{type:double}},cauldron=water_cauldron",
            [(43, 0); 3],
            [1, 1, 2, 3],
        ),
        (
            "smooth_stone_slab={Name:smooth_stone_slab,Properties:{type:top}},water_cauldron={Name:water_cauldron,Properties:{level:'3'}}",
            [(44, 8); 3],
            [0, 3, 3, 3],
        ),
        (
            "smooth_stone_slab={Name:smooth_stone_slab,Properties:{type:bottom}},cauldron={Name:cauldron,Properties:{level:'2'}}",
            [(44, 0); 3],
            [2; 4],
        ),
    ];
    for (index, (rule, slabs, levels)) in cases.into_iter().enumerate() {
        let dst = tmp.path().join(index.to_string());
        edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#))?;
        let copy = read(&dst, "region")?;
        let section = &list(get(&copy, "Level").unwrap(), "Sections")[0];
        let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
            panic!()
        };
        let Some(Value::ByteArray(meta)) = get(section, "Data") else {
            panic!()
        };
        let Some(Value::ByteArray(add)) = get(section, "Add") else {
            panic!()
        };
        assert_eq!(add[4], 0x11);
        let mut expected = ORIGINAL;
        expected[..3].copy_from_slice(&slabs);
        for (i, level) in levels.into_iter().enumerate() {
            expected[i + 4] = (118, level);
        }
        for (i, state) in expected.into_iter().enumerate() {
            let nibble = (meta[i / 2] as u8 >> (4 * (i % 2))) & 15;
            assert_eq!((ids[i] as u8, nibble), state, "{rule} at {i}");
        }
    }
    for rule in [
        "stone_slab=air,smooth_stone_slab=dirt",
        "water_cauldron=air,cauldron=dirt",
        "cauldron={Name:water_cauldron,Properties:{level:'0'}}",
    ] {
        let dst = tmp.path().join("rejected");
        assert!(
            edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#)).is_err(),
            "{rule}"
        );
        assert!(!dst.exists());
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}
