use anyhow::Result;
use mca_selector::{
    query::{FilterIndex, Progress, Query},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, sync::Arc};

#[test]
fn spawn_entity_placeholders_are_neither_empty_lists_nor_matches_under_negation() -> Result<()> {
    use fastnbt::{LongArray, Value, nbt};
    use mca_selector::{
        overlay::Metric,
        region::{Writer, encode},
    };

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let pos = Region(0, 0);
    let mut file = Writer::create(&dir.join(pos.name()))?;
    // The array shape occurs in 1.16 spawn chunks. Keep the other three
    // cases distinct, especially an ordinary missing tag and an empty list.
    let mut cases = [
        nbt!({"Entities":LongArray::new(vec![]),"TileEntities":[{"id":"minecraft:chest"}]}),
        nbt!({"Entities":[]}),
        nbt!({"Entities":[{"id":"minecraft:zombie"}]}),
        nbt!({}),
    ];
    for (slot, body) in cases.iter_mut().enumerate() {
        let Value::Compound(map) = body else {
            unreachable!()
        };
        map.insert("xPos".into(), nbt!(slot as i32));
        map.insert("zPos".into(), nbt!(0));
        map.insert("Status".into(), nbt!("spawn"));
        map.insert(
            "Sections".into(),
            nbt!([{"Y":0i8,"Palette":[{"Name":"minecraft:stone"}]}]),
        );
        let tag = nbt!({"DataVersion":2567,"Level":body.clone()});
        file.push(slot, 7, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    file.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let index = FilterIndex::default();
    let check = |text, wanted: &[i32]| -> Result<()> {
        let mut expected = Selection::default();
        for &x in wanted {
            expected.set(x, 0, true);
        }
        let q = Query::parse(text)?;
        assert_eq!(q.run(&world, None)?, expected, "{text}");
        assert_eq!(
            index.select(&q, &world, None, &Progress::default())?,
            expected,
            "{text}"
        );
        Ok(())
    };
    check("#Entities = 0", &[1, 3])?;
    check("#Entities != 0", &[2])?;
    check("#Entities >= 0", &[1, 2, 3])?;
    check("!(#Entities > 0)", &[1, 3])?;
    check("!(#Entities = 0)", &[2])?;
    assert!(index.bytes() > 0);
    check("#Entities = 0 OR #TileEntities > 0", &[1, 3])?;
    check("#TileEntities > 0 OR #Entities = 0", &[0, 1, 3])?;
    check("Entities contains zombie", &[2])?;
    check("Entities !contains zombie", &[1, 3])?;
    check("Palette contains stone AND #Entities = 0", &[1, 3])?;
    check(
        "Palette contains stone AND Entities !contains zombie",
        &[1, 3],
    )?;
    check("xPos <= 2 AND #Entities < 1", &[1])?;
    check("#Entities > 0 OR Status = spawn", &[1, 2, 3])?;
    check("Status = spawn OR #Entities > 0", &[0, 1, 2, 3])?;
    check("Entities contains zombie OR Timestamp = 7", &[1, 2, 3])?;
    check("!(#Entities = 0 AND xPos < 0)", &[1, 2, 3])?;
    check("#TileEntities > 0", &[0])?;
    check("Status = spawn", &[0, 1, 2, 3])?;
    assert_eq!(&Metric::Entities.read(tmp.path(), pos)?[..4], &[0, 0, 1, 0]);
    assert_eq!(
        &Metric::BlockEntities.read(tmp.path(), pos)?[..4],
        &[1, 0, 0, 0]
    );

    // This chunk predates separate storage. A stray sidecar must not
    // turn its placeholder into a valid live entity list.
    let side = tmp.path().join("entities");
    fs::create_dir(&side)?;
    let mut file = Writer::create(&side.join(pos.name()))?;
    let tag = nbt!({"Entities":[{"id":"minecraft:pig"}]});
    file.push(0, 7, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    // Unreadable gzip in the unused layer must not affect a projected
    // palette query any more than a standalone name or count query.
    file.push(2, 7, &[0, 0, 0, 2, 1, 0])?;
    file.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    for text in [
        "Palette contains stone AND Entities contains zombie",
        "Palette contains stone AND #Entities = 1",
    ] {
        let hits = Query::parse(text)?.run(&world, None)?;
        assert!(hits.contains(2, 0) && !hits.contains(0, 0));
    }
    assert_eq!(&Metric::Entities.read(tmp.path(), pos)?[..4], &[0, 0, 1, 0]);
    let q = Query::parse("Entities contains pig AND #TileEntities = 1")?;
    assert!(!q.run(&world, None)?.contains(0, 0));
    let q = Query::parse("#Entities > 0")?;
    let selected = index.select(&q, &world, None, &Progress::default())?;
    assert!(!selected.contains(0, 0) && selected.contains(2, 0));
    let progress = Progress::default();
    assert_eq!(index.select(&q, &world, None, &progress)?, selected);
    assert!(progress.used_index());

    // The selected zombie is live in terrain. Even an undecodable stale
    // entity record must survive DeleteEntities byte for byte.
    use mca_selector::operations::{Changes, Edit, apply};
    let stage = tempfile::tempdir()?;
    let out = stage.path().join("out");
    let changes = Changes::parse("DeleteEntities=1", false)?;
    let prior = fs::read(side.join(pos.name()))?;
    apply(&world, &selected, Edit::Change(&changes), &out)?;
    assert_eq!(q.run(&World::open(&out)?, None)?, Selection::default());
    assert_eq!(fs::read(out.join("entities").join(pos.name()))?, prior);
    assert_eq!(fs::read(side.join(pos.name()))?, prior);
    assert_eq!(q.run(&world, None)?, selected);
    Ok(())
}

#[test]
fn malformed_entity_arrays_cannot_be_used_as_lists() -> Result<()> {
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};
    use mca_selector::region::{Writer, encode};
    for tag in [
        nbt!({"Entities":LongArray::new(vec![1])}),
        nbt!({"Entities":IntArray::new(vec![])}),
        nbt!({"Entities":ByteArray::new(vec![])}),
        nbt!({"Entities":{"id":"minecraft:pig"}}),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        fs::create_dir(&dir)?;
        let mut file = Writer::create(&dir.join(Region(0, 0).name()))?;
        file.push(0, 7, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        file.finish()?;
        let world = World::open(tmp.path())?;
        assert!(Query::parse("#Entities = 0")?.run(&world, None).is_err());
    }
    Ok(())
}

#[test]
fn filtered_live_lists_preserve_terrain_slots_after_reading_an_orphan() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let tmp = tempfile::tempdir()?;
    let pos = Region(0, 0);
    for dir in ["region", "entities"] {
        fs::create_dir(tmp.path().join(dir))?;
    }
    let mut terrain = Writer::create(&tmp.path().join("region").join(pos.name()))?;
    for slot in [63, 1, 0, 3, 64] {
        let (x, z) = pos.chunk(slot);
        let tag = nbt!({"DataVersion":3465, "xPos":x, "zPos":z});
        let stamp = if slot == 1 { 9 } else { 3 };
        terrain.push(slot, stamp, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    terrain.finish()?;
    let mut side = Writer::create(&tmp.path().join("entities").join(pos.name()))?;
    for slot in [3, 0, 4, 1, 63] {
        let id = if slot == 0 {
            "minecraft:pig"
        } else {
            "minecraft:cow"
        };
        let tag = nbt!({"DataVersion":3465, "Entities":[{"id":id}]});
        side.push(slot, 7, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    side.finish()?;

    let world = World::open(tmp.path())?;
    // Slot 4 exists only in the entity file. Its position can trigger a
    // sidecar read before the terrain visit order is known.
    for (expr, slots) in [
        ("Timestamp = 3 AND Entities contains cow", &[3, 63][..]),
        (
            "(Timestamp = 3 OR Circle contains 4;0;0) AND Entities contains cow",
            &[3, 4, 63],
        ),
        (
            "(Timestamp = 3 OR Circle contains 4;0;0) AND #Entities > 0",
            &[0, 3, 4, 63],
        ),
        ("Timestamp = 3 AND #Entities = 0", &[64]),
    ] {
        let mut expected = Selection::default();
        for &slot in slots {
            let (x, z) = pos.chunk(slot);
            expected.set(x, z, true);
        }
        assert_eq!(
            Query::parse(expr)?.select(&world, None)?,
            expected,
            "{expr}"
        );
    }
    // Build each desktop column independently. A timestamp-filtered read
    // alone can legitimately skip records and cannot populate a full column.
    let world = Arc::new(world);
    let index = FilterIndex::default();
    for predicate in ["#Entities > 0", "Timestamp = 3"] {
        let query = Query::parse(predicate)?;
        let hits = index.select(&query, &world, None, &Progress::default())?;
        assert_eq!(hits, query.run(&world, None)?);
    }
    for (value, slots) in [(3, &[0, 3, 63][..]), (9, &[1][..])] {
        let query = Query::parse(&format!("Timestamp = {value} AND #Entities > 0"))?;
        let progress = Progress::default();
        let hits = index.select(&query, &world, None, &progress)?;
        assert!(progress.used_index());
        assert_eq!(world.count_selected(&hits), slots.len() as u64);
        for &slot in slots {
            let (x, z) = pos.chunk(slot);
            assert!(hits.contains(x, z));
        }
    }
    Ok(())
}

#[test]
fn live_entity_storage_and_proto_lists_match_java_across_20w45a() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::{
        overlay::Metric,
        region::{Writer, encode},
    };
    let tmp = tempfile::tempdir()?;
    let pos = Region(0, 0);
    for dir in ["region", "entities"] {
        fs::create_dir(tmp.path().join(dir))?;
    }
    let mut terrain = Writer::create(&tmp.path().join("region").join(pos.name()))?;
    let mut side = Writer::create(&tmp.path().join("entities").join(pos.name()))?;
    let versions = [1343, 2567, 2680, 2681, 2682, 2730, 2844, 3465];
    for (i, version) in versions.into_iter().enumerate() {
        // The stale pig and the two separate cows deliberately disagree.
        // The root list also disagrees with Level.entities on older versions.
        let tag = if version < 2844 {
            nbt!({"DataVersion":version,"entities":[], "Level":{
                "Entities":[{"id":"minecraft:pig"}], "entities":[{}]
            }})
        } else {
            nbt!({"DataVersion":version, "Entities":[{"id":"minecraft:pig"}], "entities":[{}]})
        };
        let payload = encode(&fastnbt::to_bytes(&tag)?)?;
        terrain.push(i, 10, &payload)?;
        terrain.push(i + 32, 10, &payload)?;
        let record = nbt!({"DataVersion":version, "Entities":[{"id":"minecraft:cow"},{"id":"minecraft:cow"}]});
        side.push(i + 32, 10, &encode(&fastnbt::to_bytes(&record)?)?)?;
    }
    terrain.finish()?;
    side.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let index = FilterIndex::default();
    let overlay = Metric::Entities.read(tmp.path(), pos)?;
    for (expr, expected) in [
        ("#Entities = 0", [0b1111_1000u8, 0]),
        ("#Entities = 1", [7, 7]),
        ("#Entities = 2", [0, 0b1111_1000]),
        ("Entities contains pig", [7, 7]),
        ("Entities contains cow", [0, 0b1111_1000]),
        ("#ProtoEntities = 0", [63, 63]),
        ("#ProtoEntities > 0", [192, 192]),
        ("#ProtoEntities = 0 AND #Entities = 2", [0, 0b0011_1000]),
    ] {
        let mut wanted = Selection::default();
        for (z, bits) in expected.into_iter().enumerate() {
            for x in 0..8 {
                if bits & (1 << x) != 0 {
                    wanted.set(x as i32, z as i32, true);
                }
                let live = if x < 3 {
                    1
                } else if z == 1 {
                    2
                } else {
                    0
                };
                assert_eq!(overlay[z * 32 + x], live);
            }
        }
        let q = Query::parse(expr)?;
        assert_eq!(q.run(&world, None)?, wanted, "{expr}");
        assert_eq!(
            index.select(&q, &world, None, &Progress::default())?,
            wanted,
            "{expr}"
        );
        for suffix in ["Palette !contains stone", r#"Custom = "return true""#] {
            let q = Query::parse(&format!("({expr}) AND {suffix}"))?;
            assert_eq!(q.run(&world, None)?, wanted, "{expr} with {suffix}");
        }
    }
    Ok(())
}

#[test]
fn missing_proto_list_only_invalidates_a_reached_predicate() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let mut terrain = Writer::create(&dir.join("r.0.0.mca"))?;
    for (slot, tag) in [
        nbt!({"DataVersion":2567,"Level":{"entities":[{}],"TileEntities":[{}]}}),
        nbt!({"DataVersion":3465,"entities":[]}),
        nbt!({"DataVersion":3465,"entities":[{}]}),
        nbt!({"DataVersion":3465}),
    ]
    .into_iter()
    .enumerate()
    {
        terrain.push(slot, 10, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    terrain.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let index = FilterIndex::default();
    for (expr, slots) in [
        ("#ProtoEntities = 0", &[1][..]),
        ("!(#ProtoEntities > 0)", &[1]),
        ("#ProtoEntities >= 0", &[1, 2]),
        ("#ProtoEntities > 0 OR #TileEntities > 0", &[2]),
        ("#TileEntities > 0 OR #ProtoEntities > 0", &[0, 2]),
        ("!(#TileEntities > 0 AND #ProtoEntities > 0)", &[1, 2, 3]),
        ("#ProtoEntities > 0 OR Timestamp = 10", &[1, 2]),
        ("Timestamp = 10 OR #ProtoEntities > 0", &[0, 1, 2, 3]),
        ("#ProtoEntities > 0 OR Circle contains 0;0;5", &[1, 2]),
        ("Circle contains 0;0;5 OR #ProtoEntities > 0", &[0, 1, 2, 3]),
        ("!(#ProtoEntities = 0 AND Circle contains 0;0;1)", &[2]),
        (
            "Circle contains 0;0;0 OR (#ProtoEntities = 0 OR Timestamp = 10)",
            &[0, 1, 2],
        ),
    ] {
        let mut wanted = Selection::default();
        for &x in slots {
            wanted.set(x, 0, true);
        }
        let q = Query::parse(expr)?;
        assert_eq!(q.run(&world, None)?, wanted, "direct {expr}");
        for _ in 0..2 {
            assert_eq!(
                index.select(&q, &world, None, &Progress::default())?,
                wanted,
                "indexed {expr}"
            );
        }
        let q = Query::parse(&format!("({expr}) AND Palette !contains stone"))?;
        assert_eq!(q.run(&world, None)?, wanted, "palette {expr}");
    }
    Ok(())
}
