//! Generation state and biome storage on either side of MoveNoiseBiomesFix.
use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    changes::fields::Current,
    operations::{Changes, Edit, apply},
    query::{Query, get},
    region::{Writer, encode},
    selection::Selection,
    tags::Document,
    world::World,
};
use std::{fs, path::Path};

fn fixture(root: &Path, version: i32, state: &str) -> Result<World> {
    fs::create_dir_all(root.join("region"))?;
    let mut writer = Writer::create(&root.join("region/r.0.0.mca"))?;
    let (key, pending) = if version >= 5116 {
        ("status", "retrogen")
    } else {
        ("Status", "below_zero_retrogen")
    };
    let value = nbt!({
        "DataVersion":version,"xPos":0,"zPos":0,"yPos":-4,
        key:state,pending:{"target_status":"minecraft:full","statuses_to_rerun":["minecraft:biomes","minecraft:terrain"],
        "missing_bedrock":[L;42],"has_below_zero_retrogen":1i8},
        "sections":[{"Y":0i8,
            "biomes":{"palette":["minecraft:plains"]},
            "noise_biomes":{"palette":["minecraft:desert"], "extra":2},
            "block_states":{"palette":[{"Name":"minecraft:stone"}]}
        }]
    });
    writer.push(0, 134, &encode(&fastnbt::to_bytes(&value)?)?)?;
    writer.finish()?;
    World::open(root)
}

fn one() -> Selection {
    let mut one = Selection::default();
    one.set(0, 0, true);
    one
}

fn change(source: &World, root: &Path, fields: &str) -> Result<Value> {
    let target = root.join(fields);
    apply(
        source,
        &one(),
        Edit::Change(&Changes::parse(fields, false)?),
        &target,
    )?;
    let doc = Document::open(&World::open(&target)?, &one())?;
    Ok(doc.get("region", &[])?.into_owned())
}

fn hit(source: &World, query: &str) -> Result<bool> {
    Ok(Query::parse(query)?.run(source, None)?.contains(0, 0))
}

#[test]
fn status_filters_border_and_edits_follow_the_chunk_version() -> Result<()> {
    for version in [5115, 5116, 5136, 5141] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let world = fixture(&root.join("input"), version, "minecraft:full")?;
        assert!(hit(&world, "Status=full AND Border=8")?);
        assert_eq!(
            Current::read(&world, &one())?.value("Status"),
            Some("minecraft:full")
        );
        let (key, other, pending) = if version >= 5116 {
            ("status", "Status", "retrogen")
        } else {
            ("Status", "status", "below_zero_retrogen")
        };
        let edit = change(&world, root, "Status=empty")?;
        assert_eq!(get(&edit, key), Some(&nbt!("minecraft:empty")));
        assert!(get(&edit, other).is_none());
        let empty = World::open(&root.join("Status=empty"))?;
        assert!(hit(&empty, "Status=empty AND Border=9")?);
        let fixed = change(&empty, root, "FixStatus=true")?;
        assert_eq!(get(&fixed, key), Some(&nbt!("minecraft:full")));
        let prevented = change(&world, root, "PreventRetrogen=true")?;
        assert!(get(&prevented, pending).is_none());
        assert!(get(&prevented, other).is_none());
        assert!(hit(&world, "Biome contains plains")?);
        assert!(!hit(&world, "Biome contains desert")?);
    }
    Ok(())
}

#[test]
fn border_counts_finished_chunks_in_each_generation_format() -> Result<()> {
    use mca_selector::query::{FilterIndex, Progress};
    use std::sync::Arc;
    let root = tempfile::tempdir()?;
    let region = root.path().join("region");
    fs::create_dir(&region)?;
    let mut writer = Writer::create(&region.join("r.0.0.mca"))?;
    let mut finished = Selection::default();
    let mut occupied = Selection::default();
    // Separate test chunks by one vacant slot so each finished chunk sees eight holes.
    for (i, (version, name, complete)) in [
        (1465, "fullchunk", false),
        (1466, "fullchunk", true),
        (1631, "postprocessed", true),
        (1631, "finalized", false),
        (1901, "postprocessed", false),
        (1910, "fullchunk", true),
        (1911, "fullchunk", false),
        (1911, "full", true),
        (3465, "minecraft:full", true),
        (3465, "mod:full", false),
        (5141, "minecraft:postprocessed", false),
        (5141, "minecraft:full", true),
        (5141, "minecraft:noise_biomes", false),
    ]
    .into_iter()
    .enumerate()
    {
        let x = (2 * i) as i32;
        let tag = match version {
            ..2844 => nbt!({"DataVersion":version,"Level":{"xPos":x,"zPos":0,"Status":name}}),
            2844..5116 => nbt!({"DataVersion":version,"xPos":x,"zPos":0,"Status":name}),
            _ => nbt!({"DataVersion":version,"xPos":x,"zPos":0,"status":name}),
        };
        writer.push(2 * i, 42, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        occupied.set(x, 0, true);
        if complete {
            finished.set(x, 0, true);
        }
    }
    writer.finish()?;
    let world = Arc::new(World::open(root.path())?);
    let cache = FilterIndex::default();
    for (i, filter) in ["Border=8", "Border < 9"].into_iter().enumerate() {
        let query = Query::parse(filter)?;
        assert_eq!(query.run(&world, None)?, finished);
        let progress = Progress::default();
        assert_eq!(cache.select(&query, &world, None, &progress)?, finished);
        assert_eq!(progress.used_index(), i != 0);
    }
    let incomplete = Query::parse("Border=9")?.run(&world, Some(&occupied))?;
    for x in (0..26).step_by(2) {
        assert_ne!(finished.contains(x, 0), incomplete.contains(x, 0));
    }
    // Raw names remain independently searchable, even in a mismatched chunk.
    let old = Query::parse("Status=postprocessed")?.run(&world, None)?;
    assert!(old.contains(4, 0) && old.contains(8, 0));
    assert!(
        !Query::parse("Status=full")?
            .run(&world, None)?
            .contains(4, 0)
    );
    Ok(())
}

#[test]
fn pending_biomes_override_placeholder_only_until_upscaled() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let world = fixture(&root.join("input"), 5141, "minecraft:noise_biomes")?;
    for clause in [
        "",
        " AND Palette contains stone",
        " AND #Entities = 0",
        " AND Custom = \"return true\"",
    ] {
        assert!(hit(&world, &format!("Biome contains desert{clause}"))?);
        assert!(!hit(&world, &format!("Biome contains plains{clause}"))?);
    }
    assert!(hit(&world, "Status=noise_biomes")?);
    let edited = change(&world, root, "Biome=swamp")?;
    let Some(Value::List(sections)) = get(&edited, "sections") else {
        panic!()
    };
    assert_eq!(
        get(&sections[0], "noise_biomes"),
        Some(&nbt!({"palette":["minecraft:swamp"], "extra":2}))
    );
    assert_eq!(
        get(&sections[0], "biomes"),
        Some(&nbt!({"palette":["minecraft:plains"]}))
    );
    assert!(hit(
        &World::open(&root.join("Biome=swamp"))?,
        "Biome contains swamp"
    )?);
    let repaired = change(&world, root, "FixHeightmaps=true")?;
    assert!(get(&repaired, "Heightmaps").is_none());
    let stopped = change(&world, root, "PreventRetrogen=true")?;
    assert_eq!(
        get(&stopped, "status"),
        Some(&nbt!("minecraft:noise_biomes"))
    );
    assert_eq!(
        get(&stopped, "retrogen"),
        Some(&nbt!({
            "target_status":"minecraft:full","statuses_to_rerun":["minecraft:biomes"]
        }))
    );
    Ok(())
}

#[test]
fn finishing_an_upgrade_keeps_saved_biomes_and_requires_explicit_retrogen_removal() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let source = root.join("input");
    let path = source.join("region/r.0.0.mca");
    let world = fixture(&source, 5141, "minecraft:noise_biomes")?;
    let original = fs::read(&path)?;

    let duplicate = Changes::parse("Status=full,Status=minecraft:noise_biomes", false)?;
    let output = root.join("duplicate");
    apply(&world, &one(), Edit::Change(&duplicate), &output)?;
    assert_eq!(fs::read(output.join("region/r.0.0.mca"))?, original);
    let blocked = change(&world, root, "Status=full").unwrap_err();
    assert!(format!("{blocked:#}").contains("pending generation"));
    assert!(!root.join("Status=full").exists());

    let fields = "Status=full,PreventRetrogen=true";
    let updated = change(&world, root, fields)?;
    assert!(get(&updated, "retrogen").is_none());
    let Some(Value::List(rows)) = get(&updated, "sections") else {
        panic!()
    };
    assert_eq!(
        get(&rows[0], "biomes"),
        Some(&nbt!({"palette":["minecraft:desert"]}))
    );
    assert_eq!(
        get(&rows[0], "noise_biomes").and_then(|g| get(g, "extra")),
        Some(&nbt!(2))
    );
    let finished = World::open(&root.join(fields))?;
    assert!(hit(&finished, "Status=full AND Biome contains desert")?);
    assert!(!hit(&finished, "Biome contains plains")?);

    change(&world, root, "PreventRetrogen=true")?;
    let waiting = World::open(&root.join("PreventRetrogen=true"))?;
    let replay = root.join("replay");
    fs::create_dir(&replay)?;
    change(&waiting, &replay, "PreventRetrogen=true")?;
    let record = Path::new("PreventRetrogen=true/region/r.0.0.mca");
    assert_eq!(fs::read(root.join(record))?, fs::read(replay.join(record))?);
    assert_eq!(change(&waiting, &replay, "Status=full")?, updated);
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
fn unknown_generation_work_cancels_the_entire_edit() -> Result<()> {
    for status in ["minecraft:noise_biomes", "minecraft:structure_starts"] {
        let root = tempfile::tempdir()?;
        let input = root.path().join("input");
        let region = input.join("region/r.0.0.mca");
        fs::create_dir_all(region.parent().unwrap())?;
        let mut writer = Writer::create(&region)?;
        for (x, stage) in [(0, "minecraft:terrain"), (1, "mod:terrain")] {
            let tag = nbt!({
                "DataVersion":5141, "xPos":x, "zPos":0, "status":status,
                "retrogen":{"target_status":"minecraft:full","has_below_zero_retrogen":1i8,
                    "statuses_to_rerun":["minecraft:biomes",stage],"missing_bedrock":[L;42]},
                "sections":[{"Y":0i8,"noise_biomes":{"palette":["minecraft:desert"]}}]
            });
            writer.push(x as usize, 123, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        }
        writer.finish()?;
        let original = fs::read(&region)?;
        let world = World::open(&input)?;
        let mut both = one();
        both.set(1, 0, true);
        let output = root.path().join("output");
        for fields in ["PreventRetrogen=true", "Status=full,PreventRetrogen=true"] {
            for force in [false, true] {
                let changes = Changes::parse(fields, force)?;
                let err = apply(&world, &both, Edit::Change(&changes), &output).unwrap_err();
                let text = format!("{err:#}");
                assert!(
                    text.contains("pending generation") && text.contains("mod:terrain"),
                    "{text}"
                );
                assert!(!output.exists());
                assert_eq!(fs::read(&region)?, original);
            }
        }
        // A custom job in a chunk outside the selection must not block the edit.
        change(&world, root.path(), "PreventRetrogen=true")?;
        assert_eq!(fs::read(&region)?, original);
    }
    Ok(())
}

#[test]
fn incompatible_stage_cancels_a_mixed_version_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input");
    let region = input.join("region/r.0.0.mca");
    fs::create_dir_all(region.parent().unwrap())?;
    let mut writer = Writer::create(&region)?;
    for (slot, version, key) in [(0, 4189, "Status"), (1, 5141, "status")] {
        let tag = nbt!({"DataVersion":version, "xPos":slot, "zPos":0,
            key:"minecraft:full", "InhabitedTime":1i64});
        writer.push(slot as usize, 42, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    writer.finish()?;
    let original = fs::read(&region)?;
    let world = World::open(&input)?;
    let mut both = one();
    both.set(1, 0, true);
    let out = temp.path().join("output");
    for (stage, version) in [
        ("noise", 5141),
        ("minecraft:surface", 5141),
        ("terrain", 4189),
    ] {
        for force in [false, true] {
            let changes = Changes::parse(&format!("InhabitedTime=7,Status={stage}"), force)?;
            let err = apply(&world, &both, Edit::Change(&changes), &out).unwrap_err();
            assert!(
                format!("{err:#}").contains(&format!("DataVersion {version}")),
                "{err:#}"
            );
            assert!(!out.exists());
            assert_eq!(fs::read(&region)?, original);
        }
    }
    // Narrowing the selection to the older chunk makes this edit valid.
    let changes = Changes::parse("Status=noise", false)?;
    apply(&world, &one(), Edit::Change(&changes), &out)?;
    let edited = World::open(&out)?;
    assert!(hit(&edited, "Status=noise")?);
    assert!(
        Query::parse("Status=full")?
            .run(&edited, None)?
            .contains(1, 0)
    );
    assert_eq!(fs::read(&region)?, original);
    Ok(())
}

#[test]
fn status_edits_follow_generation_format_and_keep_literals() -> Result<()> {
    let root = tempfile::tempdir()?;
    for version in [
        1343, 1465, 1466, 1631, 1910, 1911, 2230, 2843, 2844, 3206, 3207, 5115, 5116, 5141,
    ] {
        let case = root.path().join(version.to_string());
        let source = case.join("input");
        let dir = source.join("region");
        fs::create_dir_all(&dir)?;
        let path = dir.join("r.0.0.mca");
        let mut file = Writer::create(&path)?;
        let (key, other) = if version >= 5116 {
            ("status", "Status")
        } else {
            ("Status", "status")
        };
        let input = if version < 2844 {
            nbt!({"DataVersion":version,"Level":{"Status":"empty","status":"mod:other","Sections":[{"Y":0i8}]}})
        } else {
            nbt!({"DataVersion":version,key:"empty",other:"mod:other","sections":[{"Y":0i8}]})
        };
        file.push(0, 42, &encode(&fastnbt::to_bytes(&input)?)?)?;
        file.finish()?;
        let original = fs::read(&path)?;
        let world = World::open(&source)?;
        assert_eq!(hit(&world, "Status=empty")?, version >= 1466);
        let full = match version {
            ..=1910 => "fullchunk",
            1911..=3206 => "full",
            _ => "minecraft:full",
        };
        for (fields, name) in [
            ("Status=full", full),
            ("FixStatus=true", full),
            ("Status='full'", "full"),
        ] {
            let result = change(&world, &case, fields)?;
            let body = get(&result, "Level").unwrap_or(&result);
            let expected = if version >= 1466 { name } else { "empty" };
            assert_eq!(
                get(body, key).and_then(Value::as_str),
                Some(expected),
                "{version} {fields}"
            );
            assert_eq!(get(body, other), Some(&nbt!("mod:other")));
        }
        assert_eq!(fs::read(path)?, original);
    }
    for invalid in [
        "Status=''",
        "Status='full",
        "Status=full'",
        "Status=minecraft:",
        "Status=ful",
        "Status=FULL",
        "Status=not a status",
        "Status=minecraft:Full",
        "Status=minecrft:full",
        "Status=mod:phase",
        "DataVersion=5141,Status=noise",
        "FixStatus=true,DataVersion=4189",
    ] {
        assert!(Changes::parse(invalid, false).is_err(), "{invalid}");
    }
    Ok(())
}
