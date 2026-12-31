use anyhow::Result;
use fastnbt::{ByteArray, IntArray, Value, nbt};
use mca_selector::{
    changes::FieldError,
    operations::{Changes, Edit, apply},
    query::Query,
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::path::Path;

fn write(path: &Path, values: &[Value]) -> Result<World> {
    let dir = path.join("region");
    std::fs::create_dir_all(&dir)?;
    let mut file = Writer::create(&dir.join("r.0.0.mca"))?;
    for (i, v) in values.iter().enumerate() {
        file.push(i, 9842, &encode(&fastnbt::to_bytes(v)?)?)?;
    }
    file.finish()?;
    World::open(path)
}

fn read(world: &World, i: usize) -> Result<Value> {
    let mut file = Reader::open(&world.layers.region, Region(0, 0))?;
    assert_eq!(file.slots[i].timestamp, 9842);
    let mut bytes = vec![];
    file.decode(i, &mut vec![], &mut bytes)?;
    Ok(fastnbt::from_bytes(&bytes)?)
}

fn palette(version: i32, name: &str) -> Value {
    let section = nbt!({"Y":0i8,"other":864i64,"biomes":{"palette":[name]}});
    if version < 2842 {
        nbt!({"DataVersion":version,"Level":{"Sections":[section]}})
    } else {
        nbt!({"DataVersion":version,"sections":[section]})
    }
}
fn numeric(id: i32) -> [Value; 2] {
    [
        nbt!({"DataVersion":1343,"Level":{"Biomes":ByteArray::new(vec![id as i8;256])}}),
        nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![id;1024])}}),
    ]
}

fn mixed_storage(pending: bool) -> [Value; 4] {
    let mut row = nbt!({"Y":0i8, "block_states":{"palette":[{"Name":"minecraft:stone"}]}});
    let Value::Compound(tags) = &mut row else {
        unreachable!()
    };
    let (version, status, key) = if pending {
        (5141, "minecraft:noise_biomes", "noise_biomes")
    } else {
        (3465, "minecraft:full", "biomes")
    };
    tags.insert(key.into(), nbt!({"palette":["minecraft:desert"]}));
    let ids = IntArray::new(vec![1; 1024]);
    let stone = nbt!({"Y":0i8,"Palette":[{"Name":"minecraft:stone"}]});
    [
        nbt!({"DataVersion":version,"status":status,"Biomes":ids.clone(),"sections":[row.clone()]}),
        nbt!({"DataVersion":version,"status":status,"sections":[row.clone()],
              "Level":{"Biomes":ids.clone(),"Sections":[stone.clone()]}}),
        nbt!({"DataVersion":version,"Biomes":ids,
              "Level":{"status":status,"Sections":[row.clone()]}}),
        // Even a wrapper without a grid would hide the root palette.
        nbt!({"DataVersion":version,"status":status,"sections":[row],
              "Level":{"Sections":[stone]}}),
    ]
}

fn conflicting_chunks() -> impl Iterator<Item = Value> {
    [true, false].into_iter().flat_map(mixed_storage)
}

#[test]
fn mixed_storage_never_selects_by_the_stale_numeric_array() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (case, chunk) in conflicting_chunks().enumerate() {
        let root = tmp.path().join(case.to_string());
        let world = write(&root, &[numeric(1)[0].clone(), chunk])?;
        let path = root.join("region/r.0.0.mca");
        let original = std::fs::read(&path)?;
        for filter in [
            "Biome contains plains",
            "Biome !contains desert",
            "DataVersion > 3000 AND Biome contains desert",
            "Palette contains stone AND Biome contains 1",
            r#"Biome contains plains AND Custom = "return true""#,
            "Biome intersects \"desert,plains\" AND Biome != forest",
        ] {
            let result = Query::parse(filter)?.run(&world, None);
            let error = result
                .err()
                .unwrap_or_else(|| panic!("accepted {filter}, case {case}"));
            let message = format!("{error:#}");
            assert!(
                message.contains("1,0") && message.contains("Ambiguous biome layout"),
                "{message}"
            );
        }
        // A valid neighbouring chunk remains usable, and unrelated filters
        // have no reason to interpret biome storage.
        let mut only = Selection::default();
        only.set(0, 0, true);
        assert_eq!(
            Query::parse("Biome contains plains")?.run(&world, Some(&only))?,
            only
        );
        assert!(
            Query::parse("Palette contains stone")?
                .run(&world, None)?
                .contains(1, 0)
        );
        assert_eq!(std::fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn invalid_level_cannot_hide_a_forced_biome_grid() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let original = nbt!({"DataVersion":1343,"Level":1});
    let world = write(&tmp.path().join("src"), std::slice::from_ref(&original))?;
    let query = Query::parse("Biome !contains forest")?.run(&world, None);
    assert!(format!("{:#}", query.unwrap_err()).contains("Expected a Level compound"));
    let mut only = Selection::default();
    only.set(0, 0, true);
    let change = Changes::parse("Biome=forest", true)?;
    let output = tmp.path().join("out");
    let err = apply(&world, &only, Edit::Change(&change), &output).unwrap_err();
    assert!(format!("{err:#}").contains("Expected a Level compound"));
    assert!(!output.exists());
    assert_eq!(read(&world, 0)?, original);
    Ok(())
}

#[test]
fn numeric_biomes_ignore_inactive_noise_extensions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let make = |id| {
        nbt!({"DataVersion":2730, "sections":[{"noise_biomes":{"palette":["pack:inactive"]}}], "Level":{
            "Biomes":IntArray::new(vec![id;1024]),
            "Sections":[{"Y":1i8,"noise_biomes":{"palette":["pack:custom"],"extra":42}}]
        }})
    };
    let world = write(&tmp.path().join("src"), &[make(1)])?;
    let selected = Query::parse("Biome contains plains")?.run(&world, None)?;
    assert!(selected.contains(0, 0));
    let out = tmp.path().join("dest");
    let change = Changes::parse("Biome=forest", false)?;
    apply(&world, &selected, Edit::Change(&change), &out)?;
    assert_eq!(read(&World::open(&out)?, 0)?, make(4));
    assert_eq!(read(&world, 0)?, make(1));
    Ok(())
}

#[test]
fn mixed_storage_never_publishes_a_partial_biome_change() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let all = Selection {
        inverted: true,
        ..Selection::default()
    };
    for (case, chunk) in conflicting_chunks().enumerate() {
        let root = tmp.path().join(case.to_string());
        let world = write(&root, &[numeric(1)[0].clone(), chunk])?;
        let path = root.join("region/r.0.0.mca");
        let original = std::fs::read(&path)?;
        for force in [false, true] {
            let output = tmp.path().join(format!("rejected-{case}-{force}"));
            let change = Changes::parse("Biome=forest", force)?;
            let result = apply(&world, &all, Edit::Change(&change), &output);
            assert!(
                !output.exists(),
                "published a conflicting biome edit, case {case}, force={force}"
            );
            let message = format!("{:#}", result.unwrap_err());
            assert!(
                message.contains("Editing chunk 1, 0")
                    && message.contains("Ambiguous biome layout"),
                "{message}"
            );
        }
        assert_eq!(std::fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn write_and_select_numeric_ids_across_the_palette_transition() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut original = numeric(1).to_vec();
    let versions = [2837, 2838, 2975, 4671];
    original.extend(versions.map(|v| palette(v, "minecraft:plains")));
    let world = write(&dir.path().join("src"), &original)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (input, id, old, current) in [
        ("3", 3, "mountains", "windswept_hills"),
        ("20", 20, "mountain_edge", "windswept_hills"),
        ("155", 155, "tall_birch_forest", "old_growth_birch_forest"),
        ("164", 164, "shattered_savanna_plateau", "windswept_savanna"),
        ("12", 12, "snowy_tundra", "snowy_plains"),
        ("18", 18, "wooded_hills", "forest"),
        ("182", 182, "stony_peaks", "stony_peaks"),
        ("stony_peaks", 182, "stony_peaks", "stony_peaks"),
        ("32", 32, "giant_tree_taiga", "old_growth_pine_taiga"),
    ] {
        let out = dir.path().join(input);
        let mut changes = Changes::parse(&format!("Biome={input}"), false)?;
        if input == "stony_peaks" {
            // A plain name works in the palettes but cannot silently write
            // ID 182 into the 1.12.2 and 1.17.1 records in this same region.
            let error = apply(&world, &all, Edit::Change(&changes), &out).unwrap_err();
            assert!(format!("{error:#}").contains("stony_peaks"));
            assert!(!out.exists());
            let mut palettes = Selection::default();
            for slot in 2..6 {
                palettes.set(slot, 0, true);
            }
            let scoped = dir.path().join("palettes");
            apply(&world, &palettes, Edit::Change(&changes), &scoped)?;
            let saved = World::open(&scoped)?;
            for (i, source) in original[..2].iter().enumerate() {
                assert_eq!(read(&saved, i)?, *source);
            }
            assert_eq!(
                Query::parse("Biome = stony_peaks")?.run(&saved, None)?,
                palettes
            );
            changes = Changes::parse("Biome='stony_peaks'", false)?;
        }
        apply(&world, &all, Edit::Change(&changes), &out)?;
        let edited = World::open(&out)?;
        let mut expected = numeric(id).to_vec();
        expected.extend(versions.map(|v| {
            palette(
                v,
                &format!("minecraft:{}", if v < 2838 { old } else { current }),
            )
        }));
        for (i, v) in expected.iter().enumerate() {
            assert_eq!(read(&edited, i)?, *v);
        }
        let q = Query::parse(&format!("Biome = {input}"))?.run(&edited, None)?;
        assert_eq!(edited.count_selected(&q), 6);
        if id == 3 {
            let alias = Query::parse(r#"Biome = "3,20""#)?.run(&edited, None)?;
            assert_eq!(edited.count_selected(&alias), 3);
        }
    }
    for (i, v) in original.iter().enumerate() {
        assert_eq!(read(&world, i)?, *v);
    }
    Ok(())
}

fn numeric_chunk(version: i32, id: i32) -> Value {
    let data = match version {
        ..1466 => Value::ByteArray(ByteArray::new(vec![id as i8; 256])),
        1466..2203 => Value::IntArray(IntArray::new(vec![id; 256])),
        _ => Value::IntArray(IntArray::new(vec![id; 1024])),
    };
    nbt!({"DataVersion":version, "Level":{"Biomes":data, "other":77i64}})
}

#[test]
fn named_numeric_edits_check_each_selected_chunks_registry() -> Result<()> {
    for (name, id, first) in [
        ("the_void", 127, 127),
        ("end_barrens", 43, 1466),
        ("sky_island_low", 40, 1466),
        ("deep_frozen_ocean", 50, 1470),
        ("warm_deep_ocean", 47, 1470),
        ("bamboo_jungle", 168, 1902),
        ("warped_forest", 172, 2504),
        ("basalt_deltas", 173, 2525),
        ("dripstone_caves", 174, 2685),
        ("lush_caves", 175, 2699),
    ] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("source");
        let before = [numeric_chunk(first, 1), numeric_chunk(first - 1, 1)];
        let world = write(&root, &before)?;
        let file = root.join("region/r.0.0.mca");
        let bytes = std::fs::read(&file)?;
        let out = tmp.path().join("copy");
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let field = format!("Biome=minecraft:{name}");
        for force in [false, true] {
            let change = Changes::parse(&field, force)?;
            let err = apply(&world, &all, Edit::Change(&change), &out).unwrap_err();
            let details = format!("{err:#}");
            assert!(
                details.contains(name) && details.contains(&(first - 1).to_string()),
                "{details}"
            );
            assert!(!out.exists());
        }
        let mut only = Selection::default();
        only.set(0, 0, true);
        apply(
            &world,
            &only,
            Edit::Change(&Changes::parse(&field, false)?),
            &out,
        )?;
        let saved = World::open(&out)?;
        assert_eq!(read(&saved, 0)?, numeric_chunk(first, id));
        assert_eq!(read(&saved, 1)?, before[1]);
        assert_eq!(
            Query::parse(&format!("Biome = {name}"))?.run(&saved, None)?,
            only
        );
        assert!(std::fs::read(file)? == bytes);
    }
    Ok(())
}

#[test]
fn numeric_overrides_are_explicit_and_missing_biomes_stay_untouched() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = write(&tmp.path().join("source"), &[numeric_chunk(1343, 1)])?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let blocked = tmp.path().join("blocked");
    for name in [
        "lush_caves",
        "meadow",
        "frozen_peaks",
        "stony_peaks",
        "mod:forest",
        "256",
        "-2",
    ] {
        let change = Changes::parse(&format!("Biome={name}"), true)?;
        let err = apply(&world, &all, Edit::Change(&change), &blocked).unwrap_err();
        let details = format!("{err:#}");
        assert!(
            details.contains(name) && details.contains("1343"),
            "{details}"
        );
        assert!(matches!(
            err.downcast_ref::<FieldError>(),
            Some(FieldError::BiomeVersion(_))
        ));
        assert!(!blocked.exists());
    }
    for (i, field) in ["Biome=175", "Biome='minecraft:lush_caves'"]
        .iter()
        .enumerate()
    {
        let out = tmp.path().join(i.to_string());
        apply(
            &world,
            &all,
            Edit::Change(&Changes::parse(field, false)?),
            &out,
        )?;
        assert_eq!(read(&World::open(&out)?, 0)?, numeric_chunk(1343, 175));
    }
    let absent = nbt!({"DataVersion":1343, "Level":{"other":77i64}});
    let empty = write(&tmp.path().join("empty"), std::slice::from_ref(&absent))?;
    let out = tmp.path().join("skipped");
    apply(
        &empty,
        &all,
        Edit::Change(&Changes::parse("Biome=lush_caves", false)?),
        &out,
    )?;
    assert_eq!(read(&World::open(&out)?, 0)?, absent);
    assert!(
        apply(
            &empty,
            &all,
            Edit::Change(&Changes::parse("Biome=lush_caves", true)?),
            &blocked
        )
        .is_err()
    );
    assert!(!blocked.exists());
    Ok(())
}

#[test]
fn reject_unknown_and_out_of_version_biomes_before_publishing() -> Result<()> {
    for bad in ["swmap", "minecraft:swmap", "minecraft:34", "not_a_biome"] {
        for force in [false, true] {
            let err = Changes::parse(&format!("Biome={bad}"), force)
                .err()
                .unwrap();
            assert!(err.to_string().contains("Unknown biome"), "{err:#}");
        }
    }

    for (name, last_missing, first_present) in [
        ("deep_dark", 3079, 3080),
        ("mangrove_swamp", 3087, 3088),
        ("cherry_grove", 3441, 3442),
        ("pale_garden", 4173, 4174),
        ("sulfur_caves", 4882, 4883),
        ("dappled_forest", 4997, 4998),
        ("ice_caves", 5121, 5122),
        ("old_growth_pine_taiga", 2837, 2838),
        ("mountains", 2838, 2837),
        ("swamp_hills", 5141, 2837),
        ("deep_warm_ocean", 2843, 2842),
    ] {
        let tmp = tempfile::tempdir()?;
        let before = [first_present, last_missing].map(|v| palette(v, "minecraft:desert"));
        let world = write(&tmp.path().join("input"), &before)?;
        let path = world.layers.region.join("r.0.0.mca");
        let original = std::fs::read(&path)?;
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let out = tmp.path().join("edit");
        for force in [false, true] {
            let changes = Changes::parse(&format!("Biome={name}"), force)?;
            let err = apply(&world, &all, Edit::Change(&changes), &out).unwrap_err();
            let text = format!("{err:#}");
            assert!(
                text.contains(name) && text.contains(&last_missing.to_string()),
                "{text}"
            );
            assert!(!out.exists());
        }
        let mut one = Selection::default();
        one.set(0, 0, true);
        let field = format!("Biome=minecraft:{name}");
        apply(
            &world,
            &one,
            Edit::Change(&Changes::parse(&field, false)?),
            &out,
        )?;
        let saved = World::open(&out)?;
        assert_eq!(
            read(&saved, 0)?,
            palette(first_present, &format!("minecraft:{name}"))
        );
        assert_eq!(read(&saved, 1)?, before[1]);
        assert_eq!(std::fs::read(&path)?, original);
    }
    Ok(())
}

#[test]
fn check_biome_names_only_for_grids_being_edited() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let before = nbt!({"DataVersion":3465,"sections":[{"Y":2i8,"other":42}]});
    let world = write(&tmp.path().join("input"), std::slice::from_ref(&before))?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = tmp.path().join("new");
    let force = Changes::parse("Biome=ice_caves", true)?;
    assert!(apply(&world, &all, Edit::Change(&force), &out).is_err());
    assert!(!out.exists());
    let normal = Changes::parse("Biome=ice_caves", false)?;
    apply(&world, &all, Edit::Change(&normal), &out)?;
    assert_eq!(read(&World::open(&out)?, 0)?, before);
    let custom = tmp.path().join("custom");
    let literal = Changes::parse("Biome='minecraft:swmap'", true)?;
    apply(&world, &all, Edit::Change(&literal), &custom)?;
    assert_eq!(
        read(&World::open(&custom)?, 0)?,
        nbt!({"DataVersion":3465,"sections":[
            {"Y":2i8,"other":42,"biomes":{"palette":["minecraft:swmap"]}}
        ]})
    );
    Ok(())
}

#[test]
fn normalize_biome_edits_in_all_storage_layouts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut original = numeric(1).to_vec();
    original.extend([2834, 3465].map(|v| palette(v, "minecraft:plains")));
    let world = write(&tmp.path().join("source"), &original)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (i, input) in ["SwAmP", "MINECRAFT:Swamp", "'minecraft:SWAMP'", "'6'"]
        .iter()
        .enumerate()
    {
        let edit = Changes::parse(&format!(r#"Biome="{input}""#), false)?;
        let out = tmp.path().join(i.to_string());
        apply(&world, &all, Edit::Change(&edit), &out)?;
        let saved = World::open(&out)?;
        for (slot, expected) in numeric(6).iter().enumerate() {
            assert_eq!(read(&saved, slot)?, *expected);
        }
        for (slot, version) in [(2, 2834), (3, 3465)] {
            assert_eq!(read(&saved, slot)?, palette(version, "minecraft:swamp"));
        }
    }
    let mut custom = Selection::default();
    custom.set(3, 0, true);
    let edit = Changes::parse(r#"Biome="'Blue_Pack:Red.Point/Stone-2'""#, true)?;
    let out = tmp.path().join("custom");
    apply(&world, &custom, Edit::Change(&edit), &out)?;
    let saved = World::open(&out)?;
    assert_eq!(
        read(&saved, 3)?,
        palette(3465, "blue_pack:red.point/stone-2")
    );
    for (i, before) in original.iter().enumerate() {
        assert_eq!(read(&world, i)?, *before);
        if i != 3 {
            assert_eq!(read(&saved, i)?, *before);
        }
    }
    Ok(())
}

#[test]
fn malformed_names_and_overflow_are_rejected_before_loading_a_world() {
    for bad in [
        "",
        "''",
        "'swamp",
        "swamp'",
        "foo:bar:baz",
        "missing:",
        ":path",
        "bad/pack:biome",
        "two words",
        "biôme",
        "mod:bad\\path",
        "2147483648",
        "-2147483649",
    ] {
        for force in [false, true] {
            let command = format!(r#"Biome="{bad}""#);
            assert!(Changes::parse(&command, force).is_err(), "{command}");
        }
    }
}

#[test]
fn deep_warm_ocean_merges_after_the_main_biome_renames() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source");
    let dest = dir.path().join("copy");
    let versions = [2834, 2838, 2842, 2843, 2860];
    let mut records = numeric(1).to_vec();
    records.extend(versions.map(|v| palette(v, "minecraft:plains")));
    let world = write(&source, &records)?;
    let changes = Changes::parse("Biome=47", false)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    apply(&world, &all, Edit::Change(&changes), &dest)?;
    let edited = World::open(&dest)?;
    let mut expected = numeric(47).to_vec();
    expected.extend(versions.map(|v| {
        let name = if v < 2843 {
            "minecraft:deep_warm_ocean"
        } else {
            "minecraft:warm_ocean"
        };
        palette(v, name)
    }));
    for (i, tag) in expected.iter().enumerate() {
        assert_eq!(read(&edited, i)?, *tag);
        assert_eq!(read(&world, i)?, records[i]);
    }
    for (id, count) in [
        ("47", 7),
        ("44", 2),
        ("deep_warm_ocean", 5),
        ("warm_ocean", 2),
    ] {
        let hits = Query::parse(&format!("Biome = {id}"))?.run(&edited, None)?;
        assert_eq!(edited.count_selected(&hits), count, "{id}");
    }
    Ok(())
}

#[test]
fn unknown_numeric_biomes_cannot_publish_but_custom_palettes_stay_literal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let world = write(
        &dir.path().join("src"),
        &[
            palette(2834, "minecraft:plains"),
            palette(3465, "minecraft:plains"),
        ],
    )?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = dir.path().join("out");
    for bad in ["Biome=176", "Biome=-1", "Biome=245"] {
        let changes = Changes::parse(bad, false)?;
        assert!(apply(&world, &all, Edit::Change(&changes), &out).is_err());
        assert!(!out.exists());
    }
    let good = Changes::parse("Biome='example:mountains'", false)?;
    apply(&world, &all, Edit::Change(&good), &out)?;
    let edited = World::open(&out)?;
    assert_eq!(read(&edited, 0)?, palette(2834, "example:mountains"));
    assert_eq!(read(&edited, 1)?, palette(3465, "example:mountains"));
    assert!(
        Query::parse("Biome contains 3")?
            .run(&edited, None)?
            .regions
            .is_empty()
    );
    Ok(())
}

#[test]
fn force_creates_only_missing_versioned_arrays_and_keeps_existing_grid_sizes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut records = Vec::new();
    let mut expected = Vec::new();
    for (version, len) in [
        (1343, 256),
        (1465, 256),
        (1466, 256),
        (2202, 256),
        (2203, 1024),
        (2693, 1024),
        (2694, 1536),
        (2708, 1536),
        (2709, 1024),
        (2833, 1024),
    ] {
        let mut level = nbt!({"yPos":-4,"Sections":[
            {"Y":-5i8,"BlockLight":[B;1]},
            {"Y":-3i8,"other":1},{"Y":19i8,"other":2},
            {"Y":20i8,"SkyLight":[B;2]},
            {"Y":21i8}
        ]});
        records.push(nbt!({"DataVersion":version,"Level":level.clone()}));
        let array = if version < 1466 {
            Value::ByteArray(ByteArray::new(vec![165u8 as i8; len]))
        } else {
            Value::IntArray(IntArray::new(vec![165; len]))
        };
        let Value::Compound(tags) = &mut level else {
            unreachable!()
        };
        tags.insert("Biomes".into(), array);
        expected.push(nbt!({"DataVersion":version,"Level":level}));
    }
    let missing = records.len();
    records.push(nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![1;2560])}}));
    expected.push(nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![165;2560])}}));
    let original = write(&dir.path().join("src"), &records)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for force in [false, true] {
        let target = dir.path().join(force.to_string());
        let edit = Changes::parse("Biome=eroded_badlands", force)?;
        apply(&original, &all, Edit::Change(&edit), &target)?;
        let saved = World::open(&target)?;
        for (i, want) in expected.iter().enumerate() {
            assert_eq!(
                &read(&saved, i)?,
                if force || i >= missing {
                    want
                } else {
                    &records[i]
                }
            );
        }
        assert_eq!(
            saved.count_selected(&Query::parse("Biome contains 165")?.run(&saved, None)?),
            if force { 11 } else { 1 }
        );
    }
    Ok(())
}

#[test]
fn force_biomes_excludes_light_borders_and_fills_missing_interior_grids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (version, pending, bottom, end) in [
        (2834, false, -4, 20),
        (2844, false, 0, 16),
        (3465, false, -8, 32),
        (5141, false, 4, 20),
        (5141, true, -4, 20),
    ] {
        let make = |edited: bool| {
            let mut middle = nbt!({"Y":bottom,"BlockLight":[B;5i8]});
            let mut upper = nbt!({"Y":end - 1,"block_states":{"palette":["minecraft:stone"]}});
            if edited {
                for row in [&mut middle, &mut upper] {
                    let Value::Compound(tags) = row else {
                        unreachable!()
                    };
                    let key = if pending { "noise_biomes" } else { "biomes" };
                    tags.insert(key.into(), nbt!({"palette":["minecraft:forest"]}));
                }
            }
            let rows = vec![
                nbt!({"Y":bottom-1,"BlockLight":[B;3i8],"custom":700i64}),
                middle,
                upper,
                nbt!({"Y":end,"SkyLight":[B;7i8]}),
                nbt!({"Y":end+1}),
            ];
            let processing = vec![nbt!([]); (end - bottom) as usize];
            if version == 2834 {
                return nbt!({"DataVersion":version,"Level":{
                    "yPos":bottom,"Sections":rows,"PostProcessing":processing}});
            }
            let status = if pending {
                "minecraft:noise_biomes"
            } else {
                "minecraft:full"
            };
            let mut root = nbt!({"DataVersion":version,"status":status,
                "yPos":bottom,"sections":rows,"PostProcessing":processing});
            if edited && let Value::Compound(tags) = &mut root {
                tags.insert(
                    "blending_data".into(),
                    nbt!({"min_section":bottom,"max_section":end}),
                );
            }
            root
        };
        let base = dir.path().join(format!("{version}-{pending}"));
        let world = write(&base.join("in"), &[make(false)])?;
        let out = base.join("out");
        let fields = if version == 2834 {
            "Biome=forest"
        } else {
            "Biome=forest,ForceBlend=1"
        };
        apply(
            &world,
            &all,
            Edit::Change(&Changes::parse(fields, true)?),
            &out,
        )?;
        assert_eq!(read(&World::open(&out)?, 0)?, make(true));
        assert_eq!(read(&world, 0)?, make(false));
    }
    Ok(())
}

#[test]
fn force_biomes_without_saved_height_keeps_lighting_and_rejects_conflicts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let change = Changes::parse("Biome=forest", true)?;
    let before = nbt!({"DataVersion":3465,"sections":[
        {"Y":-5i8,"SkyLight":[B;7i8]},
        {"Y":0i8,"block_states":{},"BlockLight":[B;1i8]},
        {"Y":20i8,"BlockLight":[B;9i8]}]});
    let world = write(&dir.path().join("before"), std::slice::from_ref(&before))?;
    let out = dir.path().join("after");
    apply(&world, &all, Edit::Change(&change), &out)?;
    assert_eq!(
        read(&World::open(&out)?, 0)?,
        nbt!({"DataVersion":3465,"sections":[
        {"Y":-5i8,"SkyLight":[B;7i8]},
        {"Y":0i8,"block_states":{},"BlockLight":[B;1i8],"biomes":{"palette":["minecraft:forest"]}},
        {"Y":20i8,"BlockLight":[B;9i8]}]})
    );

    let bad = nbt!({"DataVersion":3465,"yPos":0,"PostProcessing":[[]],
        "sections":[{"Y":1i8,"block_states":{}}]});
    let inputs = [before, bad];
    let world = write(&dir.path().join("conflict"), &inputs)?;
    let out = dir.path().join("rejected");
    let err = apply(&world, &all, Edit::Change(&change), &out).unwrap_err();
    assert!(format!("{err:#}").contains("terrain outside saved height range"));
    assert!(!out.exists());
    for (i, input) in inputs.iter().enumerate() {
        assert_eq!(read(&world, i)?, *input);
    }
    Ok(())
}

#[test]
fn section_biome_change_drops_old_indices_and_preserves_extension_tags() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let before = nbt!({"DataVersion":3465,"sections":[
        {"Y":1i8,"biomes":{"palette":["minecraft:plains","minecraft:taiga"],"data":[L;13i64],"extra":42}},
        {"Y":2i8}
    ]});
    let world = write(&dir.path().join("src"), &[before])?;
    for force in [false, true] {
        let target = dir.path().join(force.to_string());
        let edit = Changes::parse("Biome=plains", force)?;
        apply(
            &world,
            &Selection {
                inverted: true,
                ..Default::default()
            },
            Edit::Change(&edit),
            &target,
        )?;
        let second = if force {
            nbt!({"Y":2i8,"biomes":{"palette":["minecraft:plains"]}})
        } else {
            nbt!({"Y":2i8})
        };
        let expected = nbt!({"DataVersion":3465,"sections":[{"Y":1i8,"biomes":{"palette":["minecraft:plains"],"extra":42}},second]});
        assert_eq!(read(&World::open(&target)?, 0)?, expected);
    }
    Ok(())
}

#[test]
fn clearing_sections_retains_local_biomes_and_uses_the_stored_air_format() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cases = [2834, 2841, 2844, 5008, 5009, 5141];
    let chunk = |version, cleared| {
        let mut states = if cleared {
            if version >= 5009 {
                nbt!({"palette":[{"":"minecraft:air"}], "extra": 42})
            } else {
                nbt!({"palette":[{"Name":"minecraft:air"}], "extra": 42})
            }
        } else if version >= 5009 {
            nbt!({"palette":["minecraft:stone","minecraft:dirt"], "extra": 42})
        } else {
            nbt!({"palette":[{"Name":"minecraft:stone"},{"Name":"minecraft:dirt"}], "extra": 42})
        };
        if !cleared && let Value::Compound(s) = &mut states {
            s.insert(
                "data".into(),
                Value::LongArray(fastnbt::LongArray::new(vec![17; 256])),
            );
        }
        let mut row = nbt!({"Y":-4i8, "block_states":states, "custom":88i64,
            "biomes":{"palette":["minecraft:swamp"],"marker":123}});
        if version >= 5116
            && let Value::Compound(tags) = &mut row
        {
            tags.insert(
                "noise_biomes".into(),
                nbt!({"palette":["minecraft:desert"]}),
            );
        }
        if version < 2844 {
            nbt!({"DataVersion":version, "Level":{"Sections":[row]}})
        } else if version >= 5116 {
            nbt!({"DataVersion":version,"status":"minecraft:noise_biomes","sections":[row]})
        } else {
            nbt!({"DataVersion":version,"sections":[row]})
        }
    };
    let src = write(&dir.path().join("src"), &cases.map(|v| chunk(v, false)))?;
    let out = dir.path().join("cleared");
    let edit = Changes::parse("DeleteSections=-4", false)?;
    apply(
        &src,
        &Selection {
            inverted: true,
            ..Default::default()
        },
        Edit::Change(&edit),
        &out,
    )?;
    let copy = World::open(&out)?;
    for (slot, version) in cases.into_iter().enumerate() {
        assert_eq!(read(&copy, slot)?, chunk(version, true), "{version}");
        assert_eq!(read(&src, slot)?, chunk(version, false));
    }
    Ok(())
}

#[test]
fn mixed_storage_cannot_discard_biomes_when_clearing_a_section() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = nbt!({"DataVersion":2834,"Level":{"Sections":[{"Y":0i8,
        "Palette":[{"Name":"minecraft:stone"}], "biomes":{"palette":["minecraft:desert"]}}]}});
    let src = write(&dir.path().join("src"), std::slice::from_ref(&input))?;
    let out = dir.path().join("rejected");
    let edit = Changes::parse("DeleteSections=0", false)?;
    let result = apply(
        &src,
        &Selection {
            inverted: true,
            ..Default::default()
        },
        Edit::Change(&edit),
        &out,
    );
    assert!(format!("{:#}", result.unwrap_err()).contains("mixed block storage"));
    assert!(!out.exists());
    assert_eq!(read(&src, 0)?, input);
    Ok(())
}

#[test]
fn invalid_biome_sentinel_does_not_turn_unsigned_ids_negative() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut values = numeric(-1).to_vec();
    values.extend(numeric(165));
    values.push(numeric(255)[1].clone());
    let world = write(dir.path(), &values)?;
    for (name, slots) in [
        ("-1", vec![0, 1]),
        ("invalid", vec![0, 1]),
        ("165", vec![2, 3]),
        ("255", vec![0, 4]),
        ("-91", vec![]),
    ] {
        let result = Query::parse(&format!("Biome = {name}"))?.run(&world, None)?;
        assert_eq!(
            result.mask(Region(0, 0)).indices().collect::<Vec<_>>(),
            slots
        );
    }
    Ok(())
}

#[test]
fn numeric_tint_fallbacks_do_not_alias_stored_biome_ids() -> Result<()> {
    use fastnbt::LongArray;
    use mca_selector::tiles::{Display, Tiles};

    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("numeric");
    let ids = [0, 1, 255, -1, 256, 65537];
    let mut chunks = Vec::new();
    for (version, count) in [(1976, 256), (2730, 1024)] {
        for id in ids.map(Some).into_iter().chain([None]) {
            let x = chunks.len() as i32;
            let mut level = nbt!({"xPos":x,"zPos":0,
                "Sections":[{"Y":4i8, "Palette":[{"Name":"minecraft:grass_block"}],
                    "BlockStates":LongArray::new(vec![0;256])}]});
            if let Some(id) = id {
                let Value::Compound(tags) = &mut level else {
                    unreachable!()
                };
                tags.insert(
                    "Biomes".to_string(),
                    Value::IntArray(IntArray::new(vec![id; count])),
                );
            }
            chunks.push(nbt!({"DataVersion":version, "Level":level}));
        }
    }
    let world = write(&root, &chunks)?;
    let r = Region(0, 0);
    let display = Display {
        shading: false,
        water: false,
        altitude: false,
        ..Display::default()
    };
    let db = tmp.path().join("tiles.sqlite");
    // Unshaded grass from the Java 2.9 renderer. Slot 255 is unassigned,
    // while an integer outside the table uses the color of slot zero.
    let ocean = [0x51, 0x6a, 0x40, 255];
    let colors = [
        ocean,
        [0x53, 0x6c, 0x33, 255],
        [0, 0, 0, 255],
        ocean,
        ocean,
        ocean,
        ocean, // Absent array, no match for Biome = 0.
    ];
    for _ in 0..2 {
        let tiles = Tiles::open(&root, &db, display)?;
        for stride in [1, 2, 4, 8, 16] {
            let image = tiles.render_at(r, None, stride)?;
            for (slot, color) in colors.iter().cycle().take(chunks.len()).enumerate() {
                let start = slot * 16 / stride * 4;
                assert_eq!(
                    &image.pixels[start..start + 4],
                    color,
                    "slot {slot}, stride {stride}"
                );
            }
        }
    }
    for (i, id) in ids.into_iter().enumerate() {
        let selected = Query::parse(&format!("Biome = {id}"))?.run(&world, None)?;
        assert_eq!(
            selected.mask(r).indices().collect::<Vec<_>>(),
            [i, i + colors.len()]
        );
    }
    Ok(())
}

#[test]
fn early_section_palettes_render_at_full_height_and_all_zoom_levels() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles, VerticalView};

    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("snapshots");
    let section = |y: i8, biome: &str| {
        nbt!({"Y":y,
            "block_states":{"palette":[{"Name":"minecraft:grass_block"}]},
            "biomes":{"palette":[biome]}})
    };
    // The same terrain before and after the move from Level.Sections
    // to root sections. Separate colors identify the upper and lower rows.
    let rows = vec![
        section(19, "minecraft:swamp"),
        section(-4, "minecraft:plains"),
    ];
    let wrapped = nbt!({"DataVersion":2834,"Level":{"xPos":0,"zPos":0,"Sections":rows.clone()}});
    let modern = nbt!({"DataVersion":2844,"xPos":1,"zPos":0,"yPos":-4,"sections":rows});
    write(&root, &[wrapped, modern])?;
    let cache = tmp.path().join("tiles.sqlite");
    let mut colors = vec![];
    for view in [
        VerticalView::Surface,
        VerticalView::Below(-1),
        VerticalView::Layer(-64),
        VerticalView::Layer(319),
    ] {
        let tiles = Tiles::open(
            &root,
            &cache,
            Display {
                view,
                shading: false,
                water: false,
                altitude: false,
            },
        )?;
        for stride in [1, 2, 4, 8, 16] {
            let (image, errors) = tiles.preview_at(Region(0, 0), None, stride)?;
            assert!(errors.is_none());
            let side = 16 / stride;
            for row in image.pixels.chunks_exact(4 * 512 / stride).take(side) {
                let (snapshot, reference) = row.split_at(side * 4);
                assert_eq!(
                    snapshot,
                    &reference[..side * 4],
                    "{view:?}, stride {stride}"
                );
                assert!(
                    snapshot
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|pixel| pixel[3] == 255)
                );
            }
            if stride == 1 {
                colors.push(image.pixels[..4].to_vec());
            }
        }
    }
    assert_eq!(colors[0], colors[3]);
    assert_eq!(colors[1], colors[2]);
    assert_ne!(colors[0], colors[1]);
    Ok(())
}

#[test]
fn selective_palette_queries_match_full_nbt_across_formats() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let old = nbt!({"DataVersion":1343,"Level":{"Biomes":ByteArray::new(vec![-1;256]),
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(vec![1;4096]),"Data":ByteArray::new(vec![0;2048])}]}});
    let classic = nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![1;1024]),
        "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:stone"},{"Name":"custom:rock"}]}]}});
    let modern = nbt!({"DataVersion":3465,"sections":[
        {"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:stone","Properties":{"axis":"x"}},{"id":"custom:rock"}]},"biomes":{"palette":["minecraft:plains"]}},
        {"Y":1i8,"block_states":{"palette":[{"":"minecraft:stone"}]},"biomes":{"palette":["minecraft:windswept_hills"]}}
    ]});
    let strings = nbt!({"DataVersion":5000,"sections":[{"block_states":{"palette":["custom:rock","minecraft:stone"]},"biomes":{"palette":["minecraft:windswept_hills"]}}]});
    let world = write(tmp.path(), &[old, classic, modern, strings])?;
    for (filter, expected) in [
        ("Palette contains stone", 4),
        (r#"Palette contains "'stone'""#, 0),
        (r#"Palette contains "'minecraft:stone'""#, 4),
        (r#"Palette !contains "'stone'""#, 4),
        (r#"Palette intersects "'stone',custom:rock""#, 3),
        (r#"Palette !intersects "'stone',custom:rock""#, 1),
        (r#"Palette !intersects "stone,custom:rock""#, 0),
        (r#"Palette !intersects "sand,gravel""#, 4),
        ("Palette !intersects stone", 0),
        ("!(Palette !intersects stone)", 4),
        (r#"Palette contains "stone,custom:rock""#, 3),
        (r#"Palette !contains "stone,custom:rock""#, 1),
        (r#"Palette intersects "'ore',dirt,custom:rock,air""#, 3),
        (r#"Palette intersects "'ore',dirt,clay,custom:rock,air""#, 3),
        (
            r#"Palette !contains "stone,custom:rock" OR Biome contains 3"#,
            3,
        ),
        (r#"Biome !contains "plains,windswept_hills""#, 3),
        (r#"Biome contains "3,plains""#, 1),
        (
            r#"Biome intersects "plains,3,desert,ocean,custom:field""#,
            3,
        ),
        ("Biome contains -1", 1),
        ("Biome contains 3", 2),
        ("Biome contains plains", 2),
        ("Palette = \"stone,custom:rock\"", 3),
        // A repeated requirement cannot cover the unrelated rock in a
        // named palette. Legacy numeric sections compare states instead.
        (r#"Palette = "stone,minecraft:stone""#, 1),
        (r#"Palette != "stone,stone""#, 3),
        (r#"Palette contains "stone,minecraft:stone""#, 4),
        (r#"Palette = "stone,stone" AND Biome contains 3"#, 0),
        (
            r#"Palette != "stone,stone" AND Palette contains custom:rock"#,
            3,
        ),
        ("Palette contains custom:rock AND Biome = plains", 1),
        (
            "Palette contains stone AND Biome intersects \"plains,windswept_hills\"",
            3,
        ),
    ] {
        let filtered = Query::parse(filter)?.run(&world, None)?;
        // A script forces a full record even when the other clauses can
        // share the palette and list projection.
        let mixed =
            Query::parse(&format!("({filter}) AND #TileEntities >= 0"))?.run(&world, None)?;
        let full = Query::parse(&format!(r#"({filter}) AND Custom = "return true""#))?
            .run(&world, None)?;
        assert_eq!(filtered, full, "{filter}");
        assert_eq!(mixed, full, "{filter}");
        assert_eq!(world.count_selected(&filtered), expected, "{filter}");
    }
    Ok(())
}

#[test]
fn mixed_legacy_membership_matches_full_nbt_with_late_and_extended_ids() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let chunk = |forest: bool, stone: bool| {
        // The first section has granite or dirt. A high nibble in the
        // second section disqualifies an otherwise identical stone ID.
        let first = if forest { 1 } else { 3 };
        let meta = if forest { 0x11 } else { 0 };
        let high = if stone { 0 } else { 0x11 };
        let biome = if forest { 4 } else { 1 };
        let entity = if stone {
            "minecraft:pig"
        } else {
            "minecraft:cow"
        };
        nbt!({"DataVersion":1343,"Level":{
            "Biomes":ByteArray::new(vec![biome;256]),
            "Entities":[{"id":entity}],
            "Sections":[
                {"Y":0i8,"Blocks":ByteArray::new(vec![first;4096]),"Data":ByteArray::new(vec![meta;2048])},
                {"Y":1i8,"Blocks":ByteArray::new(vec![1;4096]),"Data":ByteArray::new(vec![0;2048]),
                 "Add":ByteArray::new(vec![high;2048])}
            ]
        }})
    };
    let chunks = [
        chunk(true, true),
        chunk(true, false),
        chunk(false, true),
        chunk(false, false),
    ];
    let world = write(tmp.path(), &chunks)?;
    for (query, slots) in [
        ("Palette contains stone AND Biome contains forest", &[0][..]),
        (
            "Biome contains plains OR Palette intersects stone",
            &[0, 2, 3],
        ),
        ("!(Biome contains forest OR Palette contains stone)", &[3]),
        ("Palette !contains stone AND #Entities = 1", &[1, 3]),
        ("Entities contains pig AND Palette contains dirt", &[2]),
        ("Palette contains stone AND Palette contains granite", &[0]),
        (
            "Palette contains dirt OR Palette contains stone",
            &[0, 2, 3],
        ),
        ("Palette = granite AND Biome contains forest", &[]),
    ] {
        let mut expected = Selection::default();
        for &x in slots {
            expected.set(x, 0, true);
        }
        for text in [
            query.to_owned(),
            format!(r#"({query}) AND Custom = "return true""#),
        ] {
            assert_eq!(Query::parse(&text)?.run(&world, None)?, expected, "{text}");
        }
    }
    Ok(())
}

#[test]
fn exact_block_palettes_require_all_distinct_names_across_sections() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let names: Vec<_> = (0..137).map(|i| format!("pack:block_{i}")).collect();
    let chunk = |end: usize| {
        let sections: Vec<_> = names[..end].chunks(16).map(|items| {
            nbt!({"block_states":{"palette":items.to_vec()},"biomes":{"palette":["minecraft:forest"]}})
        }).collect();
        nbt!({"DataVersion":5141,"sections":Value::List(sections)})
    };
    let sizes = [1, 4, 5, 63, 64, 65, 128, 137];
    let world = write(tmp.path(), &sizes.map(chunk))?;
    for (slot, &size) in sizes.iter().enumerate() {
        let wanted = names[..size].join(",");
        let mut repeated = names[..size].to_vec();
        repeated[size - 1].clone_from(&names[0]);
        if size == 1 {
            repeated.push(names[0].clone());
        }
        for (op, items, expected) in [
            ("=", wanted.clone(), vec![slot]),
            ("=", repeated.join(","), vec![]),
            ("contains", wanted, (slot..sizes.len()).collect()),
        ] {
            let mut selection = Selection::default();
            for x in expected {
                selection.set(x as i32, 0, true);
            }
            for suffix in [
                "",
                " AND Biome contains forest",
                r#" AND Custom = "return true""#,
            ] {
                let text = format!(r#"Palette {op} "{items}"{suffix}"#);
                assert_eq!(Query::parse(&text)?.run(&world, None)?, selection, "{text}");
            }
        }
    }
    Ok(())
}

#[test]
fn quoted_block_ids_remain_distinct_in_combined_filters() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let chunks = [
        nbt!({"DataVersion":2730,"Level":{"Sections":[{"Palette":[{"Name":"stone"}]}]}}),
        nbt!({"DataVersion":3465,"sections":[{"block_states":{"palette":[{"Name":"minecraft:stone"}]}}]}),
        nbt!({"DataVersion":5023,"sections":[{"block_states":{"palette":["stone","minecraft:stone"]}}]}),
        nbt!({"DataVersion":5023,"sections":[{"block_states":{"palette":["other:stone"]}}]}),
    ];
    let world = write(tmp.path(), &chunks)?;
    for (query, slots) in [
        ("Palette contains stone", &[1, 2][..]),
        (r#"Palette contains "'stone'""#, &[0, 2]),
        (r#"Palette contains "'minecraft:stone'""#, &[1, 2]),
        (r#"Palette !contains "'stone'""#, &[1, 3]),
        (r#"Palette = "'stone'""#, &[0]),
        (r#"Palette = "stone,'stone'""#, &[2]),
        (r#"Palette != "'minecraft:stone',stone""#, &[0, 1, 2, 3]),
        (
            r#"Palette intersects "'stone',other:stone,dirt,sand,clay""#,
            &[0, 2, 3],
        ),
        (
            r#"Palette contains "'stone'" AND Palette !contains stone"#,
            &[0],
        ),
    ] {
        let mut expected = Selection::default();
        for &x in slots {
            expected.set(x, 0, true);
        }
        for suffix in [
            "",
            " AND #TileEntities = 0",
            r#" AND Custom = "return true""#,
        ] {
            let text = format!("({query}){suffix}");
            assert_eq!(Query::parse(&text)?.run(&world, None)?, expected, "{text}");
        }
    }
    Ok(())
}

#[test]
fn mixed_named_biome_sets_use_each_chunks_version_and_pending_status() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut chunks = vec![
        palette(2843, "minecraft:warm_ocean"),
        palette(2842, "minecraft:deep_warm_ocean"),
        palette(2837, "minecraft:mountains"),
        palette(2838, "minecraft:windswept_hills"),
        palette(2842, "minecraft:warm_ocean"),
        palette(2843, "minecraft:deep_warm_ocean"),
    ];
    for status in ["minecraft:noise_biomes", "minecraft:full"] {
        chunks.push(nbt!({"DataVersion":5141,"status":status,"sections":[
            {"Y":0i8,"biomes":{"palette":["minecraft:mountains"]},
             "noise_biomes":{"palette":["minecraft:windswept_hills"]}},
            {"Y":1i8,"biomes":{"palette":["minecraft:warm_ocean"]}}
        ]}));
    }
    let world = write(tmp.path(), &chunks)?;
    for (filter, slots) in [
        ("Biome = 47", &[0, 1][..]),
        (r#"Biome = "47,44""#, &[0]),
        (r#"Biome = "3,20""#, &[3]),
        (r#"Biome = "3,20,44,47,warm_ocean""#, &[6]),
        (r#"Biome !contains "47,44,20""#, &[0, 1, 2, 3, 4, 5, 7]),
        (r#"Biome intersects "3,47""#, &[0, 1, 2, 3, 6, 7]),
        (r#"Biome !intersects "3,47""#, &[4, 5]),
        (r#"Biome != "mountains,warm_ocean""#, &[0, 1, 2, 3, 4, 5, 6]),
    ] {
        let mut wanted = Selection::default();
        for &slot in slots {
            wanted.set(slot, 0, true);
        }
        for suffix in [
            "",
            " AND #TileEntities >= 0",
            r#" AND Custom = "return true""#,
        ] {
            let query = format!("({filter}){suffix}");
            assert_eq!(Query::parse(&query)?.run(&world, None)?, wanted, "{query}");
        }
    }
    Ok(())
}

#[test]
fn literal_biomes_keep_the_saved_namespace_in_every_projection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut input = numeric(1).to_vec();
    input.extend([
        palette(2837, "plains"),
        palette(3465, "minecraft:plains"),
        palette(3465, "other:plains"),
        nbt!({"DataVersion":3465,"sections":[
            {"Y":0i8,"biomes":{"palette":["minecraft:plains","plains"]}}
        ]}),
        nbt!({"DataVersion":5141,"sections":[
            {"Y":0i8,"biomes":{"palette":["minecraft:plains"]},
             "noise_biomes":{"palette":["plains"]}}
        ],"status":"minecraft:noise_biomes"}),
    ]);
    let world = write(tmp.path(), &input)?;
    for (filter, slots) in [
        ("Biome contains plains", &[0, 1, 3, 5][..]),
        ("Biome contains 1", &[0, 1, 3, 5]),
        (r#"Biome contains "'1'""#, &[0, 1, 3, 5]),
        (r#"Biome contains "'minecraft:plains'""#, &[0, 1, 3, 5]),
        (r#"Biome contains "'plains'""#, &[2, 5, 6]),
        (r#"Biome !contains "'plains'""#, &[0, 1, 3, 4]),
        (r#"Biome = "'plains'""#, &[2, 6]),
        (r#"Biome = "plains,'plains'""#, &[5]),
        (r#"Biome contains "1,'plains'""#, &[5]),
        (r#"Biome intersects "'plains',other:plains""#, &[2, 4, 5, 6]),
        (r#"Biome intersects "'plains',1""#, &[0, 1, 2, 3, 5, 6]),
    ] {
        let mut wanted = Selection::default();
        for &slot in slots {
            wanted.set(slot, 0, true);
        }
        for suffix in [
            "",
            " AND #TileEntities = 0",
            " AND Palette !contains dirt",
            r#" AND Custom = "return true""#,
        ] {
            let text = format!("({filter}){suffix}");
            assert_eq!(Query::parse(&text)?.run(&world, None)?, wanted, "{text}");
        }
    }
    Ok(())
}

#[test]
fn quoted_numeric_biomes_keep_signed_ids_and_qualified_paths_distinct() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cells = |id| nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![id;1024])}});
    let input = [
        cells(i32::MIN),
        cells(i32::MAX),
        cells(65537),
        palette(3465, "minecraft:2147483648"),
    ];
    let world = write(&tmp.path().join("biomes"), &input)?;
    for (x, name) in [
        "-2147483648",
        "+2147483647",
        "65537",
        "minecraft:2147483648",
    ]
    .into_iter()
    .enumerate()
    {
        let filter = format!(r#"Biome contains "'{name}'""#);
        let mut wanted = Selection::default();
        wanted.set(x as i32, 0, true);
        assert_eq!(
            Query::parse(&filter)?.run(&world, None)?,
            wanted,
            "{filter}"
        );
    }
    Ok(())
}

#[test]
fn qualified_numeric_biome_paths_do_not_select_unrelated_terrain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut input = numeric(3).to_vec();
    input.extend([
        palette(2837, "minecraft:mountains"),
        palette(3465, "minecraft:windswept_hills"),
        palette(3465, "minecraft:3"),
        palette(3465, "mod:3"),
        palette(3465, "minecraft:plains"),
    ]);
    let world = write(&tmp.path().join("original"), &input)?;
    let mut occupied = Selection::default();
    for x in 0..input.len() as i32 {
        occupied.set(x, 0, true);
    }
    for (filter, slots) in [
        ("Biome contains 3", &[0, 1, 2, 3][..]),
        (r#"Biome contains "'3'""#, &[0, 1, 2, 3]),
        (r#"Biome contains "'minecraft:3'""#, &[4]),
        ("Biome = minecraft:3", &[4]),
        ("Biome != minecraft:3", &[0, 1, 2, 3, 5, 6]),
        ("Biome !contains minecraft:3", &[0, 1, 2, 3, 5, 6]),
        (r#"Biome intersects "minecraft:3,mod:3""#, &[4, 5]),
        (r#"Biome intersects "minecraft:3,3""#, &[0, 1, 2, 3, 4]),
        (r#"Biome contains "minecraft:3,3""#, &[]),
        ("Biome = minecraft:plains", &[6]),
    ] {
        let mut wanted = Selection::default();
        for &x in slots {
            wanted.set(x, 0, true);
        }
        for suffix in [
            "",
            " AND #TileEntities >= 0",
            r#" AND Custom = "return true""#,
        ] {
            let query = format!("({filter}){suffix}");
            assert_eq!(
                Query::parse(&query)?.run(&world, Some(&occupied))?,
                wanted,
                "{query}"
            );
        }
    }
    Ok(())
}

#[test]
fn pre_flattening_biome_names_are_local_to_numeric_storage() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut input = numeric(1).to_vec();
    input.extend([
        palette(2837, "minecraft:mountains"),
        palette(3465, "minecraft:windswept_hills"),
        palette(3465, "custom:extreme_hills"),
    ]);
    let world = write(&tmp.path().join("source"), &input)?;
    let mut legacy = Selection::default();
    legacy.set(0, 0, true);
    legacy.set(1, 0, true);
    for (name, id) in [
        ("extreme_hills", 3),
        ("hell", 8),
        ("sky", 9),
        ("ice_flats", 12),
        ("redwood_taiga", 32),
        ("void", 127),
        ("mutated_swampland", 134),
        ("mutated_mesa_clear_rock", 167),
    ] {
        let target = tmp.path().join(name);
        let fields = Changes::parse(&format!("Biome=minecraft:{name}"), false)?;
        apply(&world, &legacy, Edit::Change(&fields), &target)?;
        let edited = World::open(&target)?;
        for (index, expected) in numeric(id).into_iter().enumerate() {
            assert_eq!(read(&edited, index)?, expected);
        }
        for (index, original) in input.iter().enumerate().skip(2) {
            assert_eq!(&read(&edited, index)?, original);
        }
        for expression in [
            format!("Biome contains {name}"),
            format!("Biome = minecraft:{name}"),
            format!("Biome intersects {name} AND Palette !contains stone"),
            format!("Biome = \"{name},{id}\""),
        ] {
            assert_eq!(
                Query::parse(&expression)?.run(&edited, None)?,
                legacy,
                "{expression}"
            );
        }
    }
    // A data pack may use the old spelling as a literal modern name.
    let mut named = Selection::default();
    named.set(3, 0, true);
    let invalid = Changes::parse("Biome=extreme_hills", false)?;
    let blocked = tmp.path().join("blocked");
    let err = apply(&world, &named, Edit::Change(&invalid), &blocked).unwrap_err();
    assert!(format!("{err:#}").contains("windswept_hills"));
    assert!(!blocked.exists());
    let fields = Changes::parse("Biome='extreme_hills'", false)?;
    let target = tmp.path().join("named");
    apply(&world, &named, Edit::Change(&fields), &target)?;
    let edited = World::open(&target)?;
    assert_eq!(read(&edited, 3)?, palette(3465, "minecraft:extreme_hills"));
    assert_eq!(
        Query::parse("Biome = extreme_hills")?.run(&edited, None)?,
        named
    );
    for (i, v) in input.iter().enumerate() {
        assert_eq!(&read(&world, i)?, v);
    }
    Ok(())
}

#[test]
fn biome_lists_use_all_layers_and_preserve_custom_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut bytes = vec![1_i8; 256];
    bytes[255] = -1;
    let cells = |id| {
        let mut ids = vec![1; 64 * 256];
        // An otherwise identical row can differ by one value near the end.
        ids[64 * 255 + 31] = id;
        nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(ids)}})
    };
    let world = write(
        &dir.path().join("lists"),
        &[
            nbt!({"DataVersion":1343,"Level":{"Biomes":ByteArray::new(bytes)}}),
            cells(-1),
            cells(255),
            cells(256),
            cells(3),
            cells(1),
            palette(4189, "minecraft:windswept_hills"),
            palette(4189, "mod:marsh"),
        ],
    )?;
    for (query, expected) in [
        (r#"Biome = "plains,invalid""#, &[0, 1][..]),
        (r#"Biome contains "255,plains""#, &[0, 2]),
        (r#"Biome = "1,invalid,255""#, &[0]),
        (r#"Biome = "plains,3,extreme_hills""#, &[4]),
        (r#"Biome !contains "plains,256""#, &[0, 1, 2, 4, 5, 6, 7]),
        (r#"Biome intersects "3,mod:marsh""#, &[4, 6, 7]),
        (r#"Biome != "mod:marsh,plains""#, &[0, 1, 2, 3, 4, 5, 6, 7]),
        (r#"Biome contains "plains,3" OR Biome = "1,256""#, &[3, 4]),
        (r#"Biome = "plains,1" AND Biome !contains "1,256""#, &[5]),
    ] {
        let found = Query::parse(query)?.run(&world, None)?;
        assert_eq!(
            found.mask(Region(0, 0)).indices().collect::<Vec<_>>(),
            expected,
            "{query}"
        );
    }
    Ok(())
}

// The public PrismarineJS 1.13.2 region contains three such chunks, with
// structures already present but no populated biome grid or terrain.
fn placeholder(version: i32, status: &str, sections: Vec<Value>, ids: Vec<i32>) -> Value {
    nbt!({"DataVersion":version, "Level":{"Status":status,"Sections":Value::List(sections),
        "Biomes":IntArray::new(ids), "Heightmaps":{}, "Structures":{"References":{"Village":[L;3]}}}})
}

#[test]
fn unfinished_biome_columns_stay_empty_unless_forced() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let empty = placeholder(1631, "empty", vec![], vec![]);
    let populated = placeholder(1631, "fullchunk", vec![], vec![1; 256]);
    let world = write(&tmp.path().join("src"), &[empty.clone(), populated])?;
    for (predicate, first, second) in [
        ("contains plains", false, true),
        ("intersects plains", false, true),
        ("!contains plains", true, false),
        ("= plains", false, true),
        ("!= plains", true, false),
    ] {
        for tail in ["", " AND Custom = \"return true\""] {
            let expr = format!("Biome {predicate}{tail}");
            let selected = Query::parse(&expr)?.run(&world, None)?;
            assert_eq!(selected.contains(0, 0), first, "{expr}");
            assert_eq!(selected.contains(1, 0), second, "{expr}");
        }
    }
    let mut first = Selection::default();
    first.set(0, 0, true);
    let original = std::fs::read(world.layers.region.join("r.0.0.mca"))?;
    for (i, (fields, force)) in [
        ("Biome=desert", false),
        ("FixHeightmaps=1", false),
        ("ReplaceBlocks=stone=dirt", false),
        ("ReplaceBlocks=air=stone", false),
        ("Biome=desert", true),
    ]
    .into_iter()
    .enumerate()
    {
        let dst = tmp.path().join(format!("edit-{i}"));
        apply(
            &world,
            &first,
            Edit::Change(&Changes::parse(fields, force)?),
            &dst,
        )?;
        let edited = World::open(&dst)?;
        if force {
            assert_eq!(
                read(&edited, 0)?,
                placeholder(1631, "empty", vec![], vec![2; 256])
            );
        } else {
            assert_eq!(read(&edited, 0)?, empty, "{fields}");
            assert!(
                std::fs::read(edited.layers.region.join("r.0.0.mca"))? == original,
                "{fields}"
            );
        }
    }
    assert!(std::fs::read(world.layers.region.join("r.0.0.mca"))? == original);
    Ok(())
}

#[test]
fn leaving_empty_status_requires_explicit_biome_columns() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let empty = placeholder(1631, "empty", vec![], vec![]);
    let world = write(&tmp.path().join("src"), std::slice::from_ref(&empty))?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    let out = tmp.path().join("out");
    for (fields, force) in [
        ("Status=fullchunk", false),
        ("Status=fullchunk", true),
        ("Status=fullchunk,Biome=forest", false),
    ] {
        let edit = Changes::parse(fields, force)?;
        let err = apply(&world, &selection, Edit::Change(&edit), &out).unwrap_err();
        assert!(format!("{err:#}").contains("biome columns"), "{err:#}");
        assert!(!out.exists());
    }
    let edit = Changes::parse("Status=fullchunk,Biome=forest", true)?;
    apply(&world, &selection, Edit::Change(&edit), &out)?;
    let result = World::open(&out)?;
    assert_eq!(
        read(&result, 0)?,
        placeholder(1631, "fullchunk", vec![], vec![4; 256])
    );
    assert_eq!(read(&world, 0)?, empty);
    Ok(())
}

#[test]
fn partial_import_cannot_add_terrain_to_a_biome_placeholder() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let stone = nbt!({"Y":2i8, "Palette":[{"Name":"minecraft:stone"}],
        "BlockStates":fastnbt::LongArray::new(vec![0;256])});
    let chunk = |status: &str, sections: Vec<Value>, ids: Vec<i32>| {
        nbt!({"DataVersion":1631,"Level":{"xPos":0,"zPos":0,"Status":status,
            "Sections":Value::List(sections), "Biomes":IntArray::new(ids)}})
    };
    let source = write(
        &tmp.path().join("src"),
        &[chunk("fullchunk", vec![stone], vec![4; 256])],
    )?;
    let dest = write(&tmp.path().join("dst"), &[chunk("empty", vec![], vec![])])?;
    let file = "r.0.0.mca";
    let before = std::fs::read(dest.layers.region.join(file))?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let range = mca_selector::sections::Sections::parse("2", 0)?;
    let paste = |sections| Edit::Paste {
        structure_links: None,
        source: &source,
        offset: (0, 0),
        destination: None,
        overwrite: true,
        sections,
    };
    let out = tmp.path().join("result");
    let err = apply(&dest, &selected, paste(Some(&range)), &out).unwrap_err();
    assert!(format!("{err:#}").contains("biome columns"), "{err:#}");
    assert!(!out.exists());
    apply(&dest, &selected, paste(None), &out)?;
    let result = World::open(&out)?;
    assert_eq!(read(&result, 0)?, read(&source, 0)?);
    assert!(
        Query::parse("Biome contains forest")?
            .run(&result, None)?
            .contains(0, 0)
    );
    assert!(std::fs::read(dest.layers.region.join(file))? == before);
    Ok(())
}

#[test]
fn an_empty_integer_array_is_invalid_outside_an_unpopulated_column_chunk() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (i, invalid) in [
        placeholder(1465, "empty", vec![], vec![]),
        placeholder(2203, "empty", vec![], vec![]),
        placeholder(1631, "fullchunk", vec![], vec![]),
        placeholder(1631, "empty", vec![nbt!({"Y":0i8})], vec![]),
        placeholder(1631, "empty", vec![], vec![0]),
        nbt!({"DataVersion":1631,"Level":{"Status":"empty","Biomes":IntArray::new(vec![])}}),
    ]
    .into_iter()
    .enumerate()
    {
        let bad = write(&tmp.path().join(format!("src-{i}")), &[invalid])?;
        let mut all = Selection::default();
        all.set(0, 0, true);
        for query in [
            "Biome contains plains",
            "Biome contains plains AND Custom = \"return true\"",
        ] {
            let err = Query::parse(query)?.run(&bad, None).unwrap_err();
            assert!(
                format!("{err:#}").contains("invalid numeric biome array"),
                "{err:#}"
            );
        }
        for (fields, force) in [
            ("Biome=desert", false),
            ("Biome=desert", true),
            ("FixHeightmaps=1", false),
        ] {
            let out = tmp.path().join("invalid");
            let edit = Changes::parse(fields, force)?;
            assert!(
                apply(&bad, &all, Edit::Change(&edit), &out).is_err(),
                "{i} {fields}"
            );
            assert!(!out.exists());
        }
    }
    Ok(())
}

#[test]
fn direct_biome_search_agrees_with_set_evaluation_and_rejects_malformed_arrays() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut data = vec![];
    for id in [-1, 0, 1, 3, 127, 167, 255] {
        data.extend(numeric(id));
        let mut bytes = vec![1; 256];
        bytes[255] = id as i8;
        data.push(nbt!({"Level":{"Biomes":ByteArray::new(bytes)}}));
    }
    for id in [i32::MIN, -1, 0, 1, 3, 167, 255, 256, i32::MAX] {
        let mut ids = vec![1; 64 * 256];
        *ids.last_mut().unwrap() = id;
        data.push(nbt!({"Level":{"Biomes":IntArray::new(ids)}}));
    }
    let world = write(&tmp.path().join("mixed"), &data)?;
    for name in [
        "-2147483648",
        "-1",
        "invalid",
        "1",
        "extreme_hills",
        "167",
        "255",
        "256",
        "2147483647",
        "other:plains",
    ] {
        for op in [
            "contains",
            "!contains",
            "intersects",
            "!intersects",
            "=",
            "!=",
        ] {
            let expr = format!("Biome {op} {name}");
            let single = Query::parse(&expr)?.run(&world, None)?;
            // A second biome predicate forces construction of the distinct set.
            let both = Query::parse(&format!("({expr}) AND ({expr})"))?.run(&world, None)?;
            assert_eq!(single, both, "{expr}");
        }
    }
    for (i, value) in [
        Value::ByteArray(ByteArray::new(vec![1; 255])),
        Value::ByteArray(ByteArray::new(vec![1; 257])),
        Value::IntArray(IntArray::new(vec![])),
        Value::IntArray(IntArray::new(vec![1; 65])),
        Value::IntArray(IntArray::new(vec![1; 64 * 257])),
        Value::List(vec![Value::Int(1)]),
    ]
    .into_iter()
    .enumerate()
    {
        let source = nbt!({"Level":{"Biomes":value}});
        let bad = write(&tmp.path().join(format!("bad-{i}")), &[source])?;
        for expr in [
            "Biome contains plains",
            "Biome != other:missing",
            "Biome !intersects plains",
        ] {
            let err = Query::parse(expr)?.run(&bad, None).unwrap_err();
            assert!(
                format!("{err:#}").contains("invalid numeric biome array"),
                "{err:#}"
            );
        }
    }
    Ok(())
}
