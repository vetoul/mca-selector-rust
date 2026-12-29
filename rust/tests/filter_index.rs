use anyhow::Result;
use mca_selector::{
    fixture,
    query::{FilterIndex, Progress, Query},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, sync::Arc};

#[test]
fn hot_numeric_filters_match_fresh_scans_and_restricted_results() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sample");
    fixture::generate(&path, 2, false)?;
    let world = Arc::new(World::open(&path)?);
    let cache = FilterIndex::default();
    let mut clipped = Selection::default();
    clipped.set(-10, -8, true);
    clipped.set(0, 0, true);
    clipped.set(15, 15, true);
    clipped.inverted = true;
    for (field, a, b) in [
        ("InhabitedTime", "< 1200", ">= 6000"),
        ("DataVersion", ">= 100", "< 2222"),
        ("LastUpdate", "!= 1234568", "= 1234567"),
        ("xPos", "<= -16", "> 15"),
        ("yPos", "> 0", "!= -4"),
        ("zPos", ">= 1", "= 0"),
        ("Compression", "= ZLIB", "!= ZLIB"),
        ("LightPopulated", "= 1", "= 0"),
        ("Border", "= 0", "!= 0"),
        ("#Entities", "= 0", "> 0"),
        ("#ProtoEntities", "= 0", "!= 0"),
        ("#TileEntities", "< 1", ">= 1"),
    ] {
        let first = Query::parse(&format!("{field} {a}"))?;
        let next = Query::parse(&format!("{field} {b}"))?;
        cache.clear();
        // Restricted input must not create an incomplete index.
        assert_eq!(
            cache.select(&first, &world, Some(&clipped), &Progress::default())?,
            first.run(&world, Some(&clipped))?
        );
        assert_eq!(cache.bytes(), 0);
        assert_eq!(
            cache.select(&first, &world, None, &Progress::default())?,
            first.run(&world, None)?
        );
        assert!(cache.bytes() > 0);
        for limit in [None, Some(&clipped)] {
            let progress = Progress::default();
            assert_eq!(
                cache.select(&next, &world, limit, &progress)?,
                next.run(&world, limit)?,
                "{field}"
            );
            assert_eq!(progress.completed(), world.regions.len());
            assert!(progress.used_index());
        }
    }
    Ok(())
}

#[test]
fn mixed_fields_reuse_complete_columns_only_on_the_same_open_world() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("world");
    fixture::generate(&path, 3, false)?;
    let world = Arc::new(World::open(&path)?);
    let cache = FilterIndex::default();
    let mut scope = Selection::default();
    for x in [-31, 0, 14, 32, 48] {
        for z in [-32, 12, 38] {
            scope.set(x, z, true);
        }
    }
    let mut inverse = scope.clone();
    inverse.inverted = true;
    let check = |world: &Arc<World>, text: &str, limit: Option<&Selection>, reuse| -> Result<()> {
        let query = Query::parse(text)?;
        let progress = Progress::default();
        let actual = cache.select(&query, world, limit, &progress)?;
        assert_eq!(actual, query.run(world, limit)?, "{text}");
        assert_eq!(progress.completed(), world.regions.len());
        assert_eq!(progress.used_index(), reuse, "{text}");
        Ok(())
    };
    let csv = tmp.path().join("area.csv");
    scope.write(fs::File::create_new(&csv)?)?;
    let from_file = format!(
        r#"Selection = "{}" OR (xPos >= 0 AND Status = full)"#,
        csv.display()
    );
    let mixed = "Status = full AND InhabitedTime > 499";
    check(&world, mixed, None, false)?;
    check(&world, "Status != empty", None, true)?;
    check(&world, "InhabitedTime > 499", Some(&scope), true)?;
    check(&world, mixed, Some(&inverse), true)?;
    cache.clear();
    assert_eq!(cache.bytes(), 0);
    check(&world, "Status = empty", None, false)?;
    let bytes = cache.bytes();
    check(&world, "Status = full AND Timestamp < 1", None, false)?;
    check(&world, "InhabitedTime < 900", Some(&scope), false)?;
    check(&world, mixed, Some(&inverse), false)?;
    assert_eq!(cache.bytes(), bytes);
    check(&world, "InhabitedTime < 200", None, false)?;
    let bytes = cache.bytes();
    check(&world, "xPos >= 0", None, true)?;
    assert_eq!(cache.bytes(), bytes);
    for field in ["Timestamp > 10", "Compression = ZLIB", "#Entities = 0"] {
        check(&world, field, None, false)?;
    }
    let bytes = cache.bytes();
    for limit in [None, Some(&scope), Some(&inverse)] {
        for expr in [
            mixed,
            &from_file,
            "Rectangle contains -31;-31;34;39 AND InhabitedTime >= 6000",
            "!(Status != full OR Circle !contains -12;0;19)",
            "(Timestamp > 9 AND Circle contains 0;0;21) OR !(Rectangle contains 31;32;-32;-31 OR #Entities = 0)",
            "InhabitedTime >= 6000",
            "Status != 'full' AND (xPos >= -8 OR InhabitedTime < 2300)",
            "!(Timestamp < 1 OR xPos < 0) AND (InhabitedTime < 4000 OR #Entities > 0)",
            "(xPos < 0 AND Status = full) OR !(Compression != ZLIB OR InhabitedTime > 9000)",
            "!(InhabitedTime < 1000 AND #Entities < 1) OR (xPos <= 2 AND InhabitedTime = 1000)",
        ] {
            check(&world, expr, limit, true)?;
        }
        for expr in [
            "Circle contains 0;0;7 OR Rectangle !contains -3;-3;3;3",
            "Rectangle contains 0;0;16;16 AND LastUpdate > 100",
            "Status = mod:custom OR xPos = 2",
            "xPos < 0 OR Palette contains water",
            "xPos = 1 AND #ProtoEntities > 2",
        ] {
            check(&world, expr, limit, false)?;
        }
    }
    assert_eq!(cache.bytes(), bytes);
    let other = Arc::new(World::open(&path)?);
    check(&other, mixed, Some(&scope), false)?;
    assert_eq!(cache.bytes(), 0);
    Ok(())
}

#[test]
fn verified_axes_use_only_occupied_slots_and_survive_unrelated_index_hits() -> Result<()> {
    use mca_selector::region::Writer;

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    Writer::create(&dir.join("r.0.0.mca"))?.finish()?;
    let mut scope = Selection::default();
    for pos in [Region(-2, 1), Region(1, -1)] {
        let mut file = Writer::create(&dir.join(pos.name()))?;
        for slot in [1023, 66, 31, 0] {
            let (x, z) = pos.chunk(slot);
            file.push(slot, 1, &fixture::chunk(x, z, false)?)?;
            scope.set(x, z, slot < 66);
        }
        file.finish()?;
    }
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    let query = Query::parse("!(xPos < -63 AND zPos >= 40) OR xPos = 32")?;
    let first = Query::parse("InhabitedTime >= 0")?;
    // Neither a header scan nor a clipped metadata scan proves the layout.
    let header = Query::parse("Timestamp > 0")?;
    cache.select(&header, &world, None, &Progress::default())?;
    cache.select(&first, &world, Some(&scope), &Progress::default())?;
    let partial = Progress::default();
    assert_eq!(
        cache.select(&query, &world, Some(&scope), &partial)?,
        query.run(&world, Some(&scope))?
    );
    assert!(!partial.used_index());
    cache.select(&first, &world, None, &Progress::default())?;
    // Make a column unrelated to the layout the most recently used one.
    let newest = Progress::default();
    cache.select(&header, &world, None, &newest)?;
    assert!(newest.used_index());
    let bytes = cache.bytes();
    let mut inverse = scope.clone();
    inverse.inverted = true;
    for filter in [
        query,
        Query::parse("zPos < 0")?,
        Query::parse("Rectangle contains -64;32;-33;63 AND xPos > -64")?,
    ] {
        for limit in [None, Some(&scope), Some(&inverse)] {
            let p = Progress::default();
            assert_eq!(
                cache.select(&filter, &world, limit, &p)?,
                filter.run(&world, limit)?
            );
            assert!(p.used_index());
            assert_eq!(p.completed(), world.regions.len());
            assert_eq!(cache.bytes(), bytes);
        }
    }
    Ok(())
}

#[test]
fn ranges_nested_logic_and_timestamps_preserve_holes_and_scope() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let pos = Region(-1, -2);
    let mut file = Writer::create(&dir.join(pos.name()))?;
    let slots = [0, 5, 63, 64, 135, 255, 1023];
    let times = [i32::MIN, -2, -1, 0, 1, 2, i32::MAX];
    let ticks = [i64::MIN, -10, -1, 0, 1199, 1200, i64::MAX];
    let mut limit = Selection::default();
    for i in (0..slots.len()).rev() {
        let value = nbt!({"InhabitedTime":ticks[i]});
        file.push(
            slots[i],
            times[i] as u32,
            &encode(&fastnbt::to_bytes(&value)?)?,
        )?;
        if i % 2 == 0 {
            let (x, z) = pos.chunk(slots[i]);
            limit.set(x, z, true);
        }
    }
    file.finish()?;
    Writer::create(&dir.join("r.0.0.mca"))?.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    enum Index {
        Build,
        Reuse,
        Bypass,
    }
    for (text, expected, behavior) in [
        (
            r#"InhabitedTime >= 0 AND InhabitedTime < "1 minute""#,
            &[3, 4][..],
            Index::Build,
        ),
        (
            "!(InhabitedTime < -1 OR InhabitedTime >= 1200)",
            &[2, 3, 4],
            Index::Reuse,
        ),
        (
            "InhabitedTime = -9223372036854775808 OR InhabitedTime = 9223372036854775807",
            &[0, 6],
            Index::Reuse,
        ),
        (
            "InhabitedTime >= 0 AND (InhabitedTime < 0 OR !(InhabitedTime = 1199))",
            &[3, 5, 6],
            Index::Reuse,
        ),
        ("InhabitedTime > 0 AND Timestamp < 2", &[4], Index::Bypass),
        ("InhabitedTime != -1", &[0, 1, 3, 4, 5, 6], Index::Reuse),
        (
            "Timestamp >= -2 AND Timestamp <= 1",
            &[1, 2, 3, 4],
            Index::Build,
        ),
        (
            "!(Timestamp = -2147483648 OR Timestamp = 2147483647)",
            &[1, 2, 3, 4, 5],
            Index::Reuse,
        ),
        ("Timestamp < 0", &[0, 1, 2], Index::Reuse),
        ("InhabitedTime > 0 AND Timestamp < 2", &[4], Index::Reuse),
        (
            "!(Timestamp < 0 OR InhabitedTime = 1200)",
            &[3, 4, 6],
            Index::Reuse,
        ),
    ] {
        let query = Query::parse(text)?;
        let mut wanted = Selection::default();
        for &i in expected {
            let (x, z) = pos.chunk(slots[i]);
            wanted.set(x, z, true);
        }
        let mut inverse = limit.clone();
        inverse.inverted = true;
        for inside in [None, Some(&limit), Some(&inverse)] {
            let p = Progress::default();
            let actual = cache.select(&query, &world, inside, &p)?;
            let mut clipped = wanted.clone();
            if let Some(only) = inside {
                clipped.clip(only);
            }
            assert_eq!(actual, clipped, "{text}");
            assert_eq!(actual, query.run(&world, inside)?, "{text}");
            let reused = match behavior {
                Index::Reuse => true,
                Index::Build => inside.is_some(),
                Index::Bypass => false,
            };
            assert_eq!(p.used_index(), reused, "{text}");
            assert_eq!(p.completed(), world.regions.len());
        }
    }
    Ok(())
}

#[test]
fn sparse_index_keeps_original_slots_when_filtering_inside_a_selection() -> Result<()> {
    use mca_selector::region::Writer;
    let temp = tempfile::tempdir()?;
    let region = temp.path().join("region");
    fs::create_dir(&region)?;
    let mut subset = Selection::default();
    for (i, stride) in [2, 3, 16, 63, 128, 1023].into_iter().enumerate() {
        let pos = Region(-3, i as i32 - 2);
        let mut writer = Writer::create(&region.join(pos.name()))?;
        // Descending physical order, with holes crossing 64-slot boundaries.
        for slot in (0..1024).rev().step_by(stride) {
            let (x, z) = pos.chunk(slot);
            writer.push(slot, 42, &fixture::chunk(x, z, false)?)?;
            if slot % 5 == 3 || slot == 0 {
                subset.set(x, z, true);
            }
        }
        writer.finish()?;
    }
    let world = Arc::new(World::open(temp.path())?);
    let cache = FilterIndex::default();
    let first = Query::parse("InhabitedTime < 3000")?;
    cache.select(&first, &world, None, &Progress::default())?;
    assert!(cache.bytes() <= world.count as usize * 2 + world.regions.len() * 64);
    for term in ["= 0", "!= 128", "> 4901", "<= 6000", "< 11000", ">= 3000"] {
        let query = Query::parse(&format!("InhabitedTime {term}"))?;
        for inverted in [false, true] {
            subset.inverted = inverted;
            let p = Progress::default();
            let cached = cache.select(&query, &world, Some(&subset), &p)?;
            assert!(p.used_index());
            assert_eq!(cached, query.run(&world, Some(&subset))?);
        }
    }
    Ok(())
}

#[test]
fn mixed_generation_columns_match_direct_scans_with_missing_fields_and_clipping() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let mut limit = Selection::default();
    let mut sources = Vec::new();
    for region in [Region(-1, -1), Region(0, 0)] {
        let path = dir.join(region.name());
        let mut file = Writer::create(&path)?;
        for slot in 0..1024 {
            if region.0 == 0 && slot % 2 == 0 {
                continue;
            }
            let (x, z) = region.chunk(slot);
            let status = if slot & 2 == 0 {
                "minecraft:full"
            } else {
                "full"
            };
            let ticks = if slot & 4 == 0 { 0i64 } else { 180_000i64 };
            let version = if slot & 8 == 0 { 3465 } else { 4189 };
            let row = if region.0 == 0 && slot & 16 != 0 {
                nbt!({"xPos":x,"zPos":z,"Status":status,"InhabitedTime":ticks})
            } else {
                nbt!({"xPos":x,"zPos":z,"Status":status,"InhabitedTime":ticks,"DataVersion":version})
            };
            file.push(slot, 0, &encode(&fastnbt::to_bytes(&row)?)?)?;
            if slot % 5 == 0 {
                limit.set(x, z, true);
            }
        }
        file.finish()?;
        sources.push((path.clone(), fs::read(path)?));
    }
    let world = Arc::new(World::open(tmp.path())?);
    assert_eq!(world.count, 1536);
    let index = FilterIndex::default();
    let first = Query::parse("DataVersion > 4000 OR (Status = full AND InhabitedTime > 0)")?;
    let initial = index.select(&first, &world, None, &Progress::default())?;
    assert_eq!(initial, first.run(&world, None)?);
    // Six masks, one presence mask and row overhead fit in one byte per chunk.
    assert!(index.bytes() > 0 && index.bytes() < world.count as usize);
    for (text, count) in [
        ("DataVersion > 4000", 640),
        ("DataVersion != 4189", 640),
        ("Status = 'full'", 768),
        ("Status = 'minecraft:full'", 768),
        ("InhabitedTime < 1", 768),
        ("Status = full", 1536),
        ("!(Status = 'full' OR InhabitedTime = 0)", 384),
    ] {
        let query = Query::parse(text)?;
        let direct = query.run(&world, None)?;
        assert_eq!(world.count_selected(&direct), count, "{text}");
        for inverted in [false, true] {
            limit.inverted = inverted;
            let progress = Progress::default();
            let selected = index.select(&query, &world, Some(&limit), &progress)?;
            assert!(progress.used_index(), "{text}");
            assert_eq!(selected, query.run(&world, Some(&limit))?, "{text}");
        }
    }
    for (path, original) in sources {
        assert_eq!(fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn mostly_zero_counts_and_ticks_match_direct_scans_inside_inverted_limits() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let region = Region(-1, -1);
    let mut file = Writer::create(&dir.join(region.name()))?;
    let mut limit = Selection::default();
    for slot in (3..1024).step_by(4) {
        let value = match slot {
            63 => nbt!({"Status":"full", "InhabitedTime":64i64, "block_entities":[{}]}),
            67 => nbt!({"Status":"minecraft:full", "InhabitedTime":65_535i64}),
            1023 => nbt!({"InhabitedTime":9_000_000_000i64, "block_entities":[{},{}]}),
            _ => nbt!({"Status":"mod:custom", "InhabitedTime":0i64}),
        };
        file.push(slot, 0, &encode(&fastnbt::to_bytes(&value)?)?)?;
        if slot % 3 == 0 {
            let (x, z) = region.chunk(slot);
            limit.set(x, z, true);
        }
    }
    file.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    for (text, count, indexed) in [
        ("InhabitedTime > 0 OR Status = full", 3, false),
        ("#TileEntities = 0", 254, false),
        ("!(Status = full OR #TileEntities > 0)", 253, true),
        ("InhabitedTime > 65535 AND #TileEntities = 2", 1, true),
        ("Status != full AND InhabitedTime = 0", 253, true),
    ] {
        let query = Query::parse(text)?;
        let p = Progress::default();
        let all = cache.select(&query, &world, None, &p)?;
        assert_eq!(p.used_index(), indexed);
        assert_eq!(world.count_selected(&all), count, "{text}");
        assert_eq!(all, query.run(&world, None)?);
        for inverted in [false, true] {
            limit.inverted = inverted;
            let p = Progress::default();
            let hits = cache.select(&query, &world, Some(&limit), &p)?;
            assert!(p.used_index());
            assert_eq!(hits, query.run(&world, Some(&limit))?, "{text}");
        }
    }
    // All three columns together occupy less than one dense byte column.
    assert!(cache.bytes() < world.count as usize);
    Ok(())
}

#[test]
fn border_scans_skip_only_conclusive_centers_and_never_cache_partial_values() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    // Occupy a 3×3 square across four files. The center has an unreadable
    // generation stage. One edge is unfinished but still counts as a neighbor.
    let mut occupied = Selection::default();
    let mut edges = Selection::default();
    let mut perimeter = Selection::default();
    for z in -2..=0 {
        for x in -2..=0 {
            occupied.set(x, z, true);
            if (x, z) != (-1, -1) && (x, z) != (-2, -1) {
                perimeter.set(x, z, true);
                if x == -1 || z == -1 {
                    edges.set(x, z, true);
                }
            }
        }
    }
    for (&region, mask) in &occupied.regions {
        let mut file = Writer::create(&dir.join(region.name()))?;
        for i in 0..1024 {
            if !mask.contains(i) {
                continue;
            }
            let bytes = match region.chunk(i) {
                (-1, -1) => b"unreadable center".to_vec(),
                (-2, -1) => fastnbt::to_bytes(&nbt!({"Status":"empty"}))?,
                _ => fastnbt::to_bytes(&nbt!({"Status":"full"}))?,
            };
            file.push(i, 42, &encode(&bytes)?)?;
        }
        file.finish()?;
    }
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    let mut inverse = occupied.clone();
    for (&region, mask) in &edges.regions {
        inverse.set_mask(region, occupied.mask(region).intersect(mask.inverted()));
    }
    for (text, expected) in [
        ("Border = 3", &edges),
        ("Border != 3", &inverse),
        ("Border > 0 AND Border < 9", &perimeter),
        ("Status = full AND Border = 3", &edges),
        ("Border = 3 AND Circle contains \"-1;-1;1\"", &edges),
    ] {
        let query = Query::parse(text)?;
        assert_eq!(query.run(&world, None)?, *expected, "{text}");
        assert_eq!(query.select(&world, Some(&occupied))?, *expected, "{text}");
        let progress = Progress::default();
        assert_eq!(
            cache.select(&query, &world, None, &progress)?,
            *expected,
            "{text}"
        );
        assert_eq!(progress.completed(), 4);
        assert_eq!(cache.bytes(), 0);
    }
    let mut only_center = Selection::default();
    only_center.set(-1, -1, true);
    assert!(
        Query::parse("Border = 8")?
            .run(&world, Some(&only_center))?
            .regions
            .is_empty()
    );
    for expr in ["Border = 0", "Border = 9", "Border > 0", "Status = full"] {
        let query = Query::parse(expr)?;
        assert!(query.run(&world, None).is_err(), "{expr}");
        assert!(
            cache
                .select(&query, &world, None, &Progress::default())
                .is_err(),
            "{expr}"
        );
        assert_eq!(cache.bytes(), 0);
    }
    Ok(())
}

#[test]
fn cold_mixed_filters_skip_unneeded_corrupt_records() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    let region = tmp.path().join("region");
    let entities = tmp.path().join("entities");
    fs::create_dir(&region)?;
    fs::create_dir(&entities)?;
    let r = Region(-1, 0);
    let mut terrain = Writer::create(&region.join(r.name()))?;
    let mut separate = Writer::create(&entities.join(r.name()))?;
    let invalid = encode(b"invalid NBT")?;
    terrain.push(0, 10, &invalid)?;
    terrain.push(
        64,
        11,
        &encode(&fastnbt::to_bytes(&nbt!({"InhabitedTime":9i64}))?)?,
    )?;
    separate.push(64, 11, &invalid)?;
    terrain.finish()?;
    separate.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    for (text, matched) in [
        ("Rectangle contains -32;2;-31;3 AND InhabitedTime = 9", 1),
        ("Circle contains -32;0;1 OR InhabitedTime = 9", 2),
        ("Timestamp > 10 AND InhabitedTime = 9", 1),
        ("Timestamp = 10 OR InhabitedTime = 9 OR #Entities > 0", 2),
        ("Timestamp = 11 AND InhabitedTime < 9 AND #Entities > 0", 0),
    ] {
        let query = Query::parse(text)?;
        let progress = Progress::default();
        let selected = cache.select(&query, &world, None, &progress)?;
        assert_eq!(world.count_selected(&selected), matched, "{text}");
        assert_eq!(query.run(&world, None)?, selected);
        assert!(!progress.used_index());
        assert_eq!(cache.bytes(), 0);
    }
    // Neither failed full scan may leave any reusable rows.
    for text in [
        "InhabitedTime = 9 AND Status = full",
        "Timestamp = 11 AND #Entities > 0",
    ] {
        let query = Query::parse(text)?;
        assert!(
            cache
                .select(&query, &world, None, &Progress::default())
                .is_err()
        );
        assert_eq!(cache.bytes(), 0);
    }
    Ok(())
}

#[test]
fn entity_thresholds_use_the_correct_layer_and_invalidate_on_file_changes() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    let region = tmp.path().join("region");
    let entities = tmp.path().join("entities");
    fs::create_dir(&region)?;
    fs::create_dir(&entities)?;
    let r = Region(-1, 0);
    let mut terrain = Writer::create(&region.join(r.name()))?;
    let mut separate = Writer::create(&entities.join(r.name()))?;
    let payload = |v| -> Result<_> { encode(&fastnbt::to_bytes(&v)?) };
    terrain.push(
        0,
        10,
        &payload(nbt!({"Level":{"Entities":[{"id":"cow"},{"id":"pig"}],"TileEntities":[{}]}}))?,
    )?;
    terrain.push(
        64,
        11,
        &payload(nbt!({"Entities":[{"id":"cow"}],"entities":[{},{}],"block_entities":[{},{},{}]}))?,
    )?;
    terrain.push(1023, 12, &payload(nbt!({"entities":[{}]}))?)?;
    separate.push(64, 13, &payload(nbt!({"Entities":[]}))?)?;
    separate.push(1023, 14, &payload(nbt!({"Entities":[{"id":"minecraft:cat","Passengers":[{"id":"minecraft:llama"}],"Items":[{"id":"minecraft:stone"}]}]}))?)?;
    terrain.finish()?;
    separate.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    for (field, expected) in [
        ("#TileEntities", [1, 3, 0]),
        // -1 means the root list is unavailable, including for = 0.
        ("#ProtoEntities", [-1, 2, 1]),
        ("#Entities", [2, 0, 1]),
    ] {
        for value in 0..=3 {
            let q = Query::parse(&format!("{field} = {value}"))?;
            let p = Progress::default();
            let hits = cache.select(&q, &world, None, &p)?;
            assert_eq!(p.used_index(), value > 0);
            assert_eq!(hits, q.run(&world, None)?);
            for (slot, n) in [0, 64, 1023].into_iter().zip(expected) {
                let (x, z) = r.chunk(slot);
                assert_eq!(hits.contains(x, z), value == n, "{field} slot {slot}");
            }
        }
    }
    let q = |s: &str| -> Result<_> { Query::parse(s)?.run(&world, None) };
    // Only top-level entities match. A passenger never adds a second
    // match and an explicit empty sidecar suppresses the embedded cow.
    for (filter, total) in [
        ("Entities contains cow", 0),
        (r#"Entities contains "'cow'""#, 1),
        ("Entities contains llama", 0),
        (r#"Entities = "pig,cow""#, 0),
        (r#"Entities = "'pig','cow'""#, 1),
        (r#"Entities = "'cow','cow'""#, 0),
        (r#"Entities intersects "pig,'cow',cow,cat,chicken""#, 2),
        (r#"Entities !intersects "pig,'cow',cow,cat,chicken""#, 1),
        (r#"Entities !contains "cat,chicken""#, 3),
        (r#"Entities !intersects "cat,chicken""#, 2),
        (r#"Entities contains "'cat'""#, 0),
        ("Entities contains cat AND #Entities = 1", 1),
        ("#TileEntities = 3 AND #Entities = 0", 1),
        (r#"#ProtoEntities > 0 OR Entities contains "'cow'""#, 2),
        (r#"Entities contains "'cow'" OR #ProtoEntities > 0"#, 3),
    ] {
        let narrow = q(filter)?;
        let full = q(&format!("({filter}) AND Palette !contains bedrock"))?;
        assert_eq!(narrow, full, "{filter}");
        assert_eq!(world.count_selected(&narrow), total, "{filter}");
    }
    let mixed = q("#Entities > 0 AND #ProtoEntities > 0")?;
    assert_eq!(world.count_selected(&mixed), 1);
    assert_eq!(mixed, q("#Entities > 0 AND Entities contains cat")?);
    cache.clear();
    for (filter, indexed) in [
        ("#Entities > 0 AND #ProtoEntities > 0", false),
        ("#Entities = 0 OR #ProtoEntities = 2", true),
        ("#ProtoEntities > 1", true),
    ] {
        let progress = Progress::default();
        let result = cache.select(&Query::parse(filter)?, &world, None, &progress)?;
        assert_eq!(result, q(filter)?);
        assert_eq!(progress.used_index(), indexed);
    }
    fs::remove_file(entities.join(r.name()))?;
    let stale = cache
        .select(
            &Query::parse("#Entities = 1")?,
            &world,
            None,
            &Progress::default(),
        )
        .unwrap_err();
    assert!(stale.to_string().contains("Reload"));
    Ok(())
}

#[test]
fn edits_reloads_and_cancellation_never_return_stale_selection() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sample");
    fixture::generate(&path, 2, false)?;
    let world = Arc::new(World::open(&path)?);
    let cache = FilterIndex::default();
    let q = Query::parse("InhabitedTime >= 0")?;
    let stopped = Progress::default();
    stopped.cancel();
    assert!(cache.select(&q, &world, None, &stopped).is_err());
    assert_eq!(cache.bytes(), 0);
    let before = cache.select(&q, &world, None, &Progress::default())?;
    assert_eq!(world.count_selected(&before), 4096);
    assert!(cache.select(&q, &world, None, &stopped).is_err());
    let axes = Query::parse("xPos < 0 AND zPos < 0")?;
    assert!(cache.select(&axes, &world, None, &stopped).is_err());
    fs::remove_file(path.join("region").join(Region(0, 0).name()))?;
    // Even an area that misses the changed file must validate the index.
    let progress = Progress::default();
    let stale = cache.select(&axes, &world, None, &progress).unwrap_err();
    assert!(progress.used_index() && stale.to_string().contains("Reload"));
    let area = Query::parse("Rectangle contains -32;-32;-1;-1 AND InhabitedTime >= 0")?;
    let progress = Progress::default();
    let stale = cache.select(&area, &world, None, &progress).unwrap_err();
    assert!(progress.used_index() && stale.to_string().contains("Reload"));
    let error = cache
        .select(&q, &world, None, &Progress::default())
        .unwrap_err();
    assert!(error.to_string().contains("Reload"));
    let reload = Arc::new(World::open(&path)?);
    let result = cache.select(&q, &reload, None, &Progress::default())?;
    assert_eq!(reload.count_selected(&result), 3072);
    assert!(!result.contains(0, 0));
    assert_eq!(result, q.run(&reload, None)?);
    Ok(())
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_threshold_edits() -> Result<()> {
    time_ticks(false)
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_range_edits() -> Result<()> {
    time_ticks(true)
}

fn time_ticks(range: bool) -> Result<()> {
    let cases = [
        1200, 2000, 3000, 4000, 5000, 6000, 7200, 9000, 250, 10, 11999,
    ]
    .into_iter()
    .map(|threshold| {
        let lower = if range { threshold / 3 } else { 0 };
        let mut text = format!("InhabitedTime < {threshold}");
        if range {
            text = format!("InhabitedTime >= {lower} AND {text}");
        }
        (text, lower..threshold)
    });
    time_scale_filters(cases, verify_ticks)
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_combined_edits() -> Result<()> {
    // Build both columns in one scan, then alternate launch order as the user
    // switches between conditions. Verify all slots against the fixture.
    let cases = [
        ("InhabitedTime < 1200 AND Status = full", 0..1200),
        ("InhabitedTime >= 1000", 1000..12000),
        ("Status = full AND InhabitedTime < 4000", 0..4000),
        ("Status != empty", 0..12000),
        ("Status = empty OR InhabitedTime >= 10000", 10000..12000),
        ("InhabitedTime < 1", 0..1),
        ("!(Status != full OR InhabitedTime >= 3000)", 0..3000),
        (
            "Status = full AND InhabitedTime >= 4000 AND InhabitedTime < 10000",
            4000..10000,
        ),
        ("Status = empty", 0..0),
        ("InhabitedTime >= 6999 AND Status != empty", 6999..12000),
        (
            "Status = 'minecraft:full' AND InhabitedTime < 5900",
            0..5900,
        ),
    ];
    time_scale_filters(cases, verify_ticks)
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_coordinate_edits() -> Result<()> {
    // Check every slot against the independently generated rectangle. Moving
    // a threshold across zero exercises both positive and negative regions.
    let cases = [
        (-700, -500, 250, 710),
        (-1024, -1024, 1024, 1024),
        (0, 0, 1, 1),
        (-999, -874, -127, -18),
        (-13, -14, 16, 15),
        (1023, 1023, 1024, 1024),
        (0, -1024, 1024, 1024),
        (-1024, 0, 1024, 1024),
        (1120, 1291, 1130, 1400),
        (-1024, -1024, 1023, 1023),
        (-501, -424, 362, 42),
    ]
    .into_iter()
    .map(|(left, top, right, bottom)| {
        (
            format!("xPos >= {left} AND zPos >= {top} AND xPos < {right} AND zPos < {bottom}"),
            (left..right, top..bottom),
        )
    });
    time_scale_filters(cases, |world, selected, (xs, zs)| {
        for (&region, occupied) in &world.regions {
            let mask = selected.mask(region);
            for slot in occupied.indices() {
                let (x, z) = region.chunk(slot);
                assert_eq!(mask.contains(slot), xs.contains(&x) && zs.contains(&z));
            }
        }
    })
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_area_edits() -> Result<()> {
    // Start with a whole-world activity column. Alternate half-widths
    // and shapes, keeping the threshold and the input data identical.
    let initial = ("InhabitedTime < 1200".to_owned(), None);
    let areas = [128, 256, 512, 768, 1024].into_iter().flat_map(|radius| {
        let left = -radius;
        [
            (
                format!(
                    "Rectangle contains {left};{left};{radius};{radius} AND InhabitedTime < 1200"
                ),
                Some((radius, false)),
            ),
            (
                format!("InhabitedTime < 1200 AND Circle contains 0;0;{radius}"),
                Some((radius, true)),
            ),
        ]
    });
    time_scale_filters(
        std::iter::once(initial).chain(areas),
        |world, selected, area| {
            for (&region, occupied) in &world.regions {
                let row = selected.mask(region);
                for slot in occupied.indices() {
                    let (x, z) = region.chunk(slot);
                    let in_area = match area {
                        None => true,
                        // Use Euclidean distance and Java’s 0.3-chunk tolerance.
                        Some((r, true)) => f64::from(x * x + z * z).sqrt() <= f64::from(r) + 0.3,
                        Some((r, false)) => x.abs() <= r && z.abs() <= r,
                    };
                    let ticks = (193 * x + 317 * z).rem_euclid(12000);
                    assert_eq!(row.contains(slot), in_area && ticks < 1200, "{x},{z}");
                }
            }
        },
    )
}

fn verify_ticks(world: &World, selected: &Selection, expected: std::ops::Range<i64>) {
    for (&region, occupied) in &world.regions {
        let row = selected.mask(region);
        for slot in occupied.indices() {
            let (x, z) = region.chunk(slot);
            let ticks = (193i64 * i64::from(x) + 317i64 * i64::from(z)).rem_euclid(12000);
            assert_eq!(row.contains(slot), expected.contains(&ticks));
        }
    }
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_status_edits() -> Result<()> {
    // Every generated slot is full. Exercise both positive and negative
    // results, different names, multiple conditions and both spellings.
    let cases = [
        ("Status = full", true),
        ("Status = empty", false),
        ("Status != empty", true),
        ("Status != full", false),
        ("Status = minecraft:full", true),
        ("Status = noise_biomes", false),
        ("Status = full OR Status = biomes", true),
        ("Status = spawn OR Status = light", false),
        ("!(Status = terrain OR Status = features)", true),
        ("Status != full AND Status != spawn", false),
        ("Status = full AND Status != noise_biomes", true),
        ("Status = 'full'", false),
        ("Status = 'minecraft:full'", true),
        ("Status != 'minecraft:full'", false),
        ("Status intersects \"empty,full\"", true),
    ];
    time_scale_filters(cases, |world, selected, all| {
        for (&region, occupied) in &world.regions {
            assert_eq!(
                selected.mask(region),
                if all { *occupied } else { Default::default() }
            );
        }
    })
}

fn time_scale_filters<S: AsRef<str>, T>(
    cases: impl IntoIterator<Item = (S, T)>,
    verify: impl Fn(&World, &Selection, T),
) -> Result<()> {
    let path = std::env::var_os("MCA_SELECTOR_SCALE_FIXTURE").unwrap();
    let world = Arc::new(World::open(path.as_ref())?);
    assert_eq!(world.count, 4194304);
    let cache = FilterIndex::default();
    eprintln!("{} workers", rayon::current_num_threads());
    let mut elapsed = [vec![], vec![]];
    for (round, (query, expected)) in cases.into_iter().enumerate() {
        let text = query.as_ref();
        let q = Query::parse(text)?;
        let mut results = [Selection::default(), Selection::default()];
        let mut times = [0.; 2];
        for which in [round % 2, 1 - round % 2] {
            let progress = Progress::default();
            let start = std::time::Instant::now();
            results[which] = if which == 0 {
                q.run_with_progress(&world, None, &progress)?
            } else {
                cache.select(&q, &world, None, &progress)?
            };
            times[which] = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(progress.used_index(), which == 1 && round > 0);
            if round > 0 {
                elapsed[which].push(times[which]);
            }
        }
        assert_eq!(results[0], results[1]);
        assert!((1..=32 * 1024 * 1024).contains(&cache.bytes()));
        eprintln!(
            "{text}, fresh {:.2} ms, index {:.2} ms, {} bytes",
            times[0],
            times[1],
            cache.bytes()
        );
        verify(&world, &results[1], expected);
    }
    for mut elapsed in elapsed {
        assert!(!elapsed.is_empty());
        elapsed.sort_by(f64::total_cmp);
        let last = elapsed.len() - 1;
        eprintln!(
            "Median {:.2} ms, max {:.2} ms",
            (elapsed[last / 2] + elapsed[elapsed.len() / 2]) / 2.,
            elapsed[last]
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a copy of the MCWorldLib fixture at MCA_SELECTOR_ENTITY_FIXTURE"]
fn time_entity_thresholds() -> Result<()> {
    let path = std::env::var_os("MCA_SELECTOR_ENTITY_FIXTURE").unwrap();
    let world = Arc::new(World::open(path.as_ref())?);
    assert_eq!(world.count, 1967);
    let cache = FilterIndex::default();
    let mut times = [vec![], vec![]];
    // Counts above each threshold come from the separate NBT reader.
    for (round, (limit, expected)) in [
        (0, 201),
        (1, 84),
        (2, 49),
        (3, 25),
        (4, 12),
        (5, 5),
        (6, 3),
        (7, 2),
        (9, 1),
        (21, 0),
        (0, 201),
    ]
    .into_iter()
    .enumerate()
    {
        let q = Query::parse(&format!("#Entities > {limit}"))?;
        let mut results = [Selection::default(), Selection::default()];
        for which in [round % 2, 1 - round % 2] {
            let p = Progress::default();
            let start = std::time::Instant::now();
            results[which] = if which == 0 {
                q.run_with_progress(&world, None, &p)?
            } else {
                cache.select(&q, &world, None, &p)?
            };
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(p.used_index(), round > 0 && which == 1);
            if round > 0 {
                times[which].push(ms);
            }
        }
        assert_eq!(world.count_selected(&results[0]), expected);
        assert_eq!(results[0], results[1]);
    }
    eprintln!(
        "{} workers, {} bytes",
        rayon::current_num_threads(),
        cache.bytes()
    );
    for (name, mut elapsed) in ["fresh", "indexed"].into_iter().zip(times) {
        elapsed.sort_by(f64::total_cmp);
        eprintln!(
            "{name} median {:.3} ms, max {:.3} ms",
            (elapsed[4] + elapsed[5]) / 2.,
            elapsed[9]
        );
    }
    Ok(())
}

#[test]
fn mixed_entity_and_palette_queries_match_the_full_decoder() -> Result<()> {
    use fastnbt::{IntArray, nbt};
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    for layer in ["region", "entities"] {
        fs::create_dir(tmp.path().join(layer))?;
    }
    let r = Region(-1, -1);
    let mut terrain = Writer::create(&tmp.path().join("region").join(r.name()))?;
    let mut side = Writer::create(&tmp.path().join("entities").join(r.name()))?;
    let payload = |v| -> Result<_> { encode(&fastnbt::to_bytes(&v)?) };
    let old = nbt!({"DataVersion":2730, "Level":{
        "Biomes":IntArray::new(vec![24;1024]),
        "Sections":[{"Palette":[{"Name":"minecraft:stone"}]}],
        "Entities":[{"id":"cow"}], "TileEntities":[{}]
    }});
    let current = nbt!({"DataVersion":3465,
        "sections":[{"biomes":{"palette":["minecraft:plains"]},
            "block_states":{"palette":[{"Name":"minecraft:dirt"}]}}],
        "Entities":[{"id":"sheep"}], "entities":[{},{}], "block_entities":[{},{}]
    });
    for (i, value) in [&old, &old, &current, &current].into_iter().enumerate() {
        terrain.push(i, 10, &payload(value.clone())?)?;
    }
    // An empty sidecar suppresses embedded entities. A passenger is not
    // a second top-level mob. A malformed ID must use full-value semantics.
    side.push(1, 10, &payload(nbt!({"Entities":[]}))?)?;
    side.push(
        2,
        10,
        &payload(nbt!({"Entities":[{"id":"minecraft:pig",
        "Passengers":[{"id":"llama"}]}]}))?,
    )?;
    side.push(
        3,
        10,
        &payload(nbt!({"Entities":[{"id":9i32},{"id":"cat"}]}))?,
    )?;
    terrain.finish()?;
    side.finish()?;
    let world = World::open(tmp.path())?;
    for (expression, slots) in [
        ("Biome contains deep_ocean AND #ProtoEntities = 0", &[][..]),
        // DataVersion 2730 reads live entities only from a sidecar.
        ("Palette contains stone AND Entities contains cow", &[]),
        (
            "Palette contains stone AND #Entities = 0 AND #TileEntities = 1",
            &[0, 1],
        ),
        (
            "Biome contains plains AND Entities contains pig AND #Entities = 1",
            &[2],
        ),
        ("Palette contains dirt AND Entities contains sheep", &[]),
        ("Biome contains plains AND Entities contains llama", &[]),
        (
            "Palette contains dirt AND #Entities = 2 AND Entities contains cat",
            &[],
        ),
        (
            r#"Palette contains dirt AND #Entities = 2 AND Entities contains "'cat'""#,
            &[3],
        ),
        (
            "Biome contains deep_ocean OR Entities contains pig",
            &[0, 1, 2],
        ),
        (
            "!(Palette contains stone OR #ProtoEntities < 2) AND #TileEntities = 2",
            &[2, 3],
        ),
    ] {
        let q = Query::parse(expression)?;
        let selected = q.run(&world, None)?;
        let full = Query::parse(&format!(r#"({expression}) AND Custom = "return true""#))?;
        assert_eq!(selected, full.run(&world, None)?, "{expression}");
        assert_eq!(
            world.count_selected(&selected),
            slots.len() as u64,
            "{expression}"
        );
        for &i in slots {
            let (x, z) = r.chunk(i);
            assert!(selected.contains(x, z), "{expression} slot {i}");
        }
    }
    Ok(())
}

#[test]
fn status_filters_keep_custom_names_and_exact_spelling_distinct() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let pos = Region(0, 0);
    let mut file = Writer::create(&dir.join(pos.name()))?;
    let records = [
        (0, nbt!({"DataVersion":3465,"Status":"minecraft:full"})),
        (2, nbt!({"DataVersion":2230,"Level":{"Status":"full"}})),
        (3, nbt!({"DataVersion":5136,"status":"mod:full"})),
        (5, nbt!({"DataVersion":1343})),
        (
            7,
            nbt!({"DataVersion":5141,"status":"minecraft:noise_biomes","Status":"full"}),
        ),
        (
            63,
            nbt!({"DataVersion":5115,"Status":"empty","status":"minecraft:full"}),
        ),
        (64, nbt!({"DataVersion":5116,"status":"minecraft:empty"})),
        (1023, nbt!({"DataVersion":5141,"status":"mod:phase"})),
    ];
    for (slot, tag) in records.iter().rev() {
        file.push(*slot, 10, &encode(&fastnbt::to_bytes(tag)?)?)?;
    }
    file.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    let mut scope = Selection::default();
    for slot in [0, 1, 3, 7, 64, 1023] {
        let (x, z) = pos.chunk(slot);
        scope.set(x, z, true);
    }
    for (text, slots, cached) in [
        ("Status=full", &[0, 2][..], true),
        ("Status=minecraft:full", &[0, 2], true),
        ("Status!='mod:phase'", &[0, 2, 3, 5, 7, 63, 64], false),
        ("Status='full'", &[2], true),
        ("Status='minecraft:full'", &[0], true),
        ("Status='minecraft:noise_biomes'", &[7], true),
        (
            "Status!='minecraft:empty'",
            &[0, 2, 3, 5, 7, 63, 1023],
            true,
        ),
        ("Status='full' OR Status='minecraft:empty'", &[2, 64], true),
        ("Status=full AND Status!='full'", &[0], true),
        ("Status='mod:full'", &[3], false),
        ("Status='minecraft:minecraft:full'", &[], false),
        ("Status=mod:full", &[3], false),
        ("Status=mod:phase", &[1023], false),
        ("Status=noise_biomes", &[7], true),
        ("!(Status=full OR Status=empty)", &[3, 5, 7, 1023], true),
        (
            "Status != full AND Status != noise_biomes",
            &[3, 5, 63, 64, 1023],
            true,
        ),
        ("Status intersects \"full,empty\"", &[0, 2, 63, 64], true),
        ("Status contains \"full,empty\"", &[], true),
        ("Status intersects \"full,mod:phase\"", &[0, 2, 1023], false),
    ] {
        let query = Query::parse(text)?;
        for limit in [None, Some(&scope)] {
            let warm = cache.bytes() != 0;
            let progress = Progress::default();
            let found = cache.select(&query, &world, limit, &progress)?;
            assert_eq!(progress.used_index(), warm && cached, "{text}");
            assert_eq!(found, query.run(&world, limit)?, "{text}");
            let expected: Vec<_> = slots
                .iter()
                .copied()
                .filter(|&i| {
                    let (x, z) = pos.chunk(i);
                    limit.is_none_or(|s| s.contains(x, z))
                })
                .collect();
            assert_eq!(
                found.mask(pos).indices().collect::<Vec<_>>(),
                expected,
                "{text}"
            );
        }
    }
    Ok(())
}

#[test]
fn missing_numbers_do_not_compare_even_for_inequality_or_restricted_cache_hits() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let r = Region(-1, 2);
    let mut file = Writer::create(&dir.join(r.name()))?;
    for (slot, tag) in [
        (
            0,
            nbt!({"DataVersion":2844,"xPos":i32::MIN,"zPos":63,"yPos":-4}),
        ),
        (1, nbt!({"DataVersion":2844})),
        (33, nbt!({"DataVersion":2843,"Level":{"xPos":-31,"yPos":0}})),
        (64, nbt!({"Level":{"xPos":0,"DataVersion":100}})),
        (65, nbt!({"DataVersion":2844,"xPos":0i16,"yPos":"0"})),
        (66, nbt!({"Level":{"xPos":0}})),
        (
            128,
            nbt!({"DataVersion":2844,"xPos":i32::MAX,"yPos":0,"Level":{"xPos":7}}),
        ),
        (1023, nbt!({"DataVersion":0})),
    ] {
        file.push(slot, 7, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    file.finish()?;
    // No positional tags anywhere in the second region.
    let other = Region(0, 2);
    let mut file = Writer::create(&dir.join(other.name()))?;
    file.push(
        0,
        7,
        &encode(&fastnbt::to_bytes(&nbt!({ "DataVersion": 2844 }))?)?,
    )?;
    file.finish()?;
    let world = Arc::new(World::open(tmp.path())?);
    let cache = FilterIndex::default();
    let mut clipped = Selection {
        inverted: true,
        ..Default::default()
    };
    for slot in [0, 1, 64, 65] {
        let (x, z) = r.chunk(slot);
        clipped.set(x, z, true);
    }
    for (expr, slots) in [
        ("xPos != 0", &[0, 33, 128][..]),
        ("xPos < 0", &[0, 33]),
        ("xPos = 0", &[64, 66]),
        ("xPos >= 0", &[64, 66, 128]),
        ("xPos > 0", &[128]),
        ("xPos <= 0", &[0, 33, 64, 66]),
        ("yPos = 0", &[128]),
        ("yPos != 0", &[0]),
        ("zPos != 0", &[0]),
        ("DataVersion = 0", &[1023]),
        ("DataVersion != 2844", &[33, 64, 1023]),
        ("!(xPos != 0) AND DataVersion != 2844", &[64, 1023]),
        ("xPos = 0 OR yPos = 0", &[64, 66, 128]),
        ("Rectangle contains -32;64;-31;66 AND xPos < 0", &[0, 33]),
        ("xPos = 0 AND Circle !contains -32;66;1", &[66]),
    ] {
        let q = Query::parse(expr)?;
        let fresh = q.run(&world, None)?;
        assert_eq!(fresh.mask(r).indices().collect::<Vec<_>>(), slots, "{expr}");
        assert!(fresh.mask(other).is_empty(), "{expr}");
        let forced = Query::parse(&format!("Timestamp = 7 AND ({expr})"))?;
        assert_eq!(forced.run(&world, None)?, fresh, "{expr}");
        assert_eq!(
            cache.select(&q, &world, None, &Progress::default())?,
            fresh,
            "{expr}"
        );
        for limit in [None, Some(&clipped)] {
            let progress = Progress::default();
            assert_eq!(
                cache.select(&q, &world, limit, &progress)?,
                q.run(&world, limit)?,
                "{expr}"
            );
            assert!(progress.used_index(), "{expr}");
        }
    }
    Ok(())
}
