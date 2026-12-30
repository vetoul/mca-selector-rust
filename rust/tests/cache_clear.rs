use anyhow::Result;
use mca_selector::{
    fixture,
    selection::{Region, Selection},
    tiles::{Display, Tiles},
};
use rusqlite::{Connection, params};
use std::{fs, path::Path, time::Instant};

// Give the tests real dimension prefixes and use a private database.
fn opened(root: &Path, db: &Path) -> Result<(Tiles, String)> {
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = mca_selector::region::Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 42, &fixture::chunk(0, 0, true)?)?;
    writer.finish()?;
    let mut cache = Tiles::open(root, db, Display::default())?;
    cache.tile(Region(0, 0))?;
    let key = Connection::open(db)?.query_row("SELECT world FROM tiles", [], |row| row.get(0))?;
    assert_eq!(
        cache.clear(&Selection {
            inverted: true,
            ..Default::default()
        })?,
        1
    );
    Ok((cache, key))
}

fn insert(sql: &Connection, key: &str, r: Region) -> Result<()> {
    sql.execute(
        "INSERT INTO tiles(world,x,z,stamp,saved,data) VALUES(?1,?2,?3,'now',1,x'00')",
        params![key, r.0, r.1],
    )?;
    sql.execute(
        "INSERT INTO previews(world,x,z,stamp,data) VALUES(?1,?2,?3,'now',x'00')",
        params![format!("{key}:stride=16"), r.0, r.1],
    )?;
    Ok(())
}

fn all() -> Selection {
    Selection {
        inverted: true,
        ..Default::default()
    }
}

#[test]
fn view_edges_clear_all_variants_even_if_the_region_is_gone() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let root = temp.path().join("地図_%");
    let (mut active, key) = opened(&root, &db)?;
    let (mut sibling, other) = opened(&temp.path().join("地図_x"), &db)?;
    let (mut nether, lower) = opened(&root.join("DIM-1"), &db)?;
    let sql = Connection::open(&db)?;
    let corners = [Region(-3, -8), Region(-3, -2), Region(2, -8), Region(2, -2)];
    let outside = [
        Region(-4, -5),
        Region(-2, -9),
        Region(3, -5),
        Region(-2, -1),
    ];
    for r in corners.into_iter().chain(outside) {
        for k in [&key, &format!("{key}:other"), &other, &lower] {
            insert(&sql, k, r)?;
        }
    }
    assert_eq!(active.clear_visible([-3, -8, 2, -2])?, 16);
    assert_eq!(active.clear_visible([-3, -8, 2, -2])?, 0);
    for Region(x, z) in outside {
        assert_eq!(active.clear_visible([x, z, x, z])?, 4);
    }
    assert_eq!(active.clear(&all())?, 0);
    assert_eq!(sibling.clear(&all())?, 16);
    assert_eq!(nether.clear(&all())?, 16);
    Ok(())
}

#[test]
fn selected_regions_handle_large_sparse_and_partial_inverted_masks() -> Result<()> {
    use mca_selector::selection::Mask;
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let (mut cache, key) = opened(&temp.path().join("map"), &db)?;
    let sql = Connection::open(&db)?;
    let mut selection = Selection::default();
    assert_eq!(cache.clear(&selection)?, 0);
    for x in -48..48 {
        for k in [&key, &format!("{key}:old")] {
            insert(&sql, k, Region(x, 0))?;
        }
        if x % 2 == 0 {
            selection.set(x * 32 + 31, 18, true);
        }
    }
    assert_eq!(cache.clear(&selection)?, 48 * 4);
    assert_eq!(cache.clear(&selection)?, 0);
    let mut inverse = all();
    inverse.set(-32, 0, false);
    inverse.set_mask(Region(-3, 0), Mask::default());
    assert_eq!(cache.clear(&inverse)?, 47 * 4);
    let mut last = Selection::default();
    last.set(-96, 0, true);
    assert_eq!(cache.clear(&last)?, 4);
    assert_eq!(cache.clear(&all())?, 0);
    Ok(())
}

#[test]
fn indexed_eviction_matches_masks_across_gaps_variants_and_extreme_keys() -> Result<()> {
    use mca_selector::selection::Mask;
    use std::collections::BTreeSet;

    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let (mut active, key) = opened(&temp.path().join("map_%"), &db)?;
    let (_, other) = opened(&temp.path().join("map_x"), &db)?;
    let second = format!("{key}:alternate");
    let mut sql = Connection::open(&db)?;
    let mut mask = Selection::default();
    let mut bit = Mask::default();
    bit.set(1023, true);
    let mut coords = Vec::new();
    for x in [i32::MIN, -1000, -1, 0, 1, 12, i32::MAX] {
        for z in [i32::MIN, -8, -7, -3, 0, 2, 3, 4, i32::MAX] {
            let r = Region(x, z);
            if z == i32::MAX || z == -7 {
                mask.set_mask(r, bit);
            } else if z != 0 {
                mask.set_mask(r, Mask::FULL);
            }
            coords.push(r);
        }
    }
    // Cross multiple read/write batches with both retained and deleted
    // coordinates inside each batch. Partial exclusions must still evict.
    for z in 10..1040 {
        let r = Region(3, z);
        match z % 4 {
            0 => mask.set_mask(r, Mask::FULL),
            1 => mask.set_mask(r, bit),
            _ => {}
        }
        coords.push(r);
    }
    // Miss several consecutive keys before and after a populated run.
    for z in -900..-20 {
        mask.set_mask(Region(-1, z), Mask::FULL);
    }
    for inverted in [false, true] {
        mask.inverted = inverted;
        let mut keep = [BTreeSet::new(), BTreeSet::new(), BTreeSet::new()];
        let tx = sql.transaction()?;
        let mut removed = 0;
        for (variant, name) in [&key, &second, &other].into_iter().enumerate() {
            for (slot, &r) in coords.iter().enumerate() {
                if variant == 1 && slot % 3 == 1 {
                    continue;
                }
                insert(&tx, name, r)?;
                tx.execute(
                    "INSERT INTO coordinate_checks(world,x,z,token) VALUES(?1,?2,?3,x'01')",
                    params![name, r.0, r.1],
                )?;
                if name == &other || mask.mask(r).is_empty() {
                    keep[0].insert((name.clone(), r));
                    keep[1].insert((format!("{name}:stride=16"), r));
                    keep[2].insert((name.clone(), r));
                } else {
                    removed += 2;
                }
            }
        }
        tx.commit()?;
        assert_eq!(active.clear(&mask)?, removed);
        assert_eq!(active.clear(&mask)?, 0);
        for (table, expected) in ["tiles", "previews", "coordinate_checks"]
            .into_iter()
            .zip(keep)
        {
            let mut statement = sql.prepare(&format!("SELECT world,x,z FROM {table}"))?;
            let actual = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, Region(row.get(1)?, row.get(2)?)))
                })?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            assert_eq!(actual, expected, "{table}, inverted={inverted}");
            sql.execute(&format!("DELETE FROM {table}"), [])?;
        }
    }
    Ok(())
}

#[test]
fn late_index_error_rolls_back_inverted_clear_and_images() -> Result<()> {
    use mca_selector::selection::Mask;
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let (mut cache, key) = opened(&temp.path().join("map"), &db)?;
    let mut sql = Connection::open(&db)?;
    let mut inverse = all();
    let tx = sql.transaction()?;
    // Fully excluded regions separate pairs of distant targets. Fail on
    // the last row, after the earlier coordinate deletes have run.
    for x in -64..=64 {
        inverse.set_mask(Region(x, 0), Mask::default());
        for z in [-8000, 0, 8000] {
            insert(&tx, &key, Region(x, z))?;
            tx.execute(
                "INSERT INTO coordinate_checks(world,x,z,token) VALUES(?1,?2,?3,x'01')",
                params![key, x, z],
            )?;
        }
    }
    tx.commit()?;
    sql.execute_batch(
        "CREATE TRIGGER fail BEFORE DELETE ON coordinate_checks
        WHEN OLD.x=64 AND OLD.z=8000
        BEGIN SELECT RAISE(ABORT, 'late failure'); END;",
    )?;
    assert!(
        cache
            .clear(&inverse)
            .unwrap_err()
            .to_string()
            .contains("late failure")
    );
    sql.execute_batch("DROP TRIGGER fail;")?;
    let check = |removed: bool| -> Result<()> {
        for table in ["tiles", "previews", "coordinate_checks"] {
            let mut query = sql.prepare(&format!("SELECT x,z FROM {table} ORDER BY x,z"))?;
            let rows = query
                .query_map([], |row| Ok(Region(row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let expected: Vec<_> = (-64..=64)
                .flat_map(|x| [-8000, 0, 8000].map(|z| Region(x, z)))
                .filter(|r| !removed || r.1 == 0)
                .collect();
            assert_eq!(rows, expected, "{table}");
        }
        Ok(())
    };
    check(false)?;
    assert_eq!(cache.clear(&inverse)?, 129 * 4);
    assert_eq!(cache.clear(&inverse)?, 0);
    check(true)
}

#[test]
fn failed_preview_delete_rolls_back_both_tables() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let (mut cache, key) = opened(&temp.path().join("map"), &db)?;
    let sql = Connection::open(&db)?;
    insert(&sql, &key, Region(1, 2))?;
    sql.execute_batch(
        "CREATE TRIGGER fail BEFORE DELETE ON previews
        BEGIN SELECT RAISE(ABORT, 'test rollback'); END;",
    )?;
    let mut target = Selection::default();
    target.set(32, 64, true);
    assert!(cache.clear(&target).is_err());
    assert!(cache.clear_visible([1, 2, 1, 2]).is_err());
    assert!(cache.clear(&all()).is_err());
    sql.execute_batch("DROP TRIGGER fail;")?;
    assert_eq!(cache.clear(&target)?, 2);
    Ok(())
}

#[test]
#[ignore = "Measures SQLite cache invalidation on a populated temporary database"]
fn time_cached_regions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("test.sqlite");
    let (mut cache, key) = opened(&temp.path().join("map_%"), &db)?;
    let (_, other) = opened(&temp.path().join("map_x"), &db)?;
    let mut sql = Connection::open(&db)?;
    let tx = sql.transaction()?;
    {
        let mut detail = tx.prepare(
            "INSERT INTO tiles(world,x,z,stamp,saved,data) VALUES(?1,?2,0,'now',1,zeroblob(8192))",
        )?;
        let mut coarse = tx.prepare(
            "INSERT INTO previews(world,x,z,stamp,data) VALUES(?1,?2,0,'now',zeroblob(1024))",
        )?;
        for x in 0..8192 {
            let k = if x % 4 == 0 { &key } else { &other };
            if x < 2048 {
                detail.execute(params![k, x])?;
            }
            coarse.execute(params![format!("{k}:stride=16"), x])?;
        }
    }
    tx.commit()?;
    let mut times = Vec::new();
    for i in 0..22 {
        let mut targets = Selection::default();
        targets.set(i * 4 * 32, 0, true);
        let start = Instant::now();
        let cleared = cache.clear(&targets)?;
        let elapsed = start.elapsed().as_micros();
        assert_eq!(cleared, 2);
        if i >= 3 {
            times.push(elapsed);
        }
    }
    times.sort_unstable();
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let start = Instant::now();
    assert_eq!(cache.clear(&all)?, 2560 - 44);
    eprintln!(
        "two_tiles_us={} dimension_us={}",
        times[times.len() / 2],
        start.elapsed().as_micros()
    );
    assert_eq!(cache.clear(&all)?, 0);
    assert_eq!(
        Tiles::open(&temp.path().join("map_x"), &db, Display::default())?.clear(&all)?,
        7680
    );
    Ok(())
}

// The search index can cover 65,536 regions, even when only a few
// of their images are resident. Keep payloads small to isolate key lookup.
#[test]
#[ignore = "Measures cache eviction with a full stored-coordinate index"]
fn time_indexed_clear() -> Result<()> {
    use mca_selector::selection::Mask;
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("indexed.sqlite");
    let root = temp.path().join("map");
    let (mut cache, key) = opened(&root, &db)?;
    // Unlike tile keys, the coordinate key is independent of display settings.
    let checks = format!("v4:{}:coordinates1", root.canonicalize()?.display());
    let mut sql = Connection::open(&db)?;
    let tx = sql.transaction()?;
    {
        let mut add = tx.prepare(
            "INSERT INTO coordinate_checks(world,x,z,token) VALUES(?1,?2,?3,zeroblob(32))",
        )?;
        for x in -128..128 {
            for z in -128..128 {
                add.execute(params![checks, x, z])?;
                if (-4..4).contains(&x) {
                    insert(&tx, &key, Region(x, z))?;
                }
            }
        }
    }
    tx.commit()?;
    let remaining = || {
        sql.query_row("SELECT count(*) FROM coordinate_checks", [], |r| {
            r.get::<_, i32>(0)
        })
    };
    let mut expected = 65_536;
    let mut images = 4096;
    assert_eq!(remaining()?, expected);
    for (offset, (label, width)) in [
        ("view", 1),
        ("point", 1),
        ("small", 32),
        ("medium", 33),
        ("wide", 256),
    ]
    .into_iter()
    .enumerate()
    {
        let mut times = Vec::new();
        for run in 0..11 {
            let z = -128 + run * 5 + offset as i32;
            let start = -(width / 2);
            let mut selection = Selection::default();
            for x in start..start + width {
                selection.set_mask(Region(x, z), Mask::FULL);
            }
            let before = Instant::now();
            let removed = if label == "view" {
                cache.clear_visible([0, z, 0, z])?
            } else {
                cache.clear(&selection)?
            };
            let elapsed = before.elapsed().as_micros();
            assert_eq!(removed, width.min(8) as usize * 2);
            images -= removed;
            expected -= width;
            assert_eq!(remaining()?, expected);
            if run > 1 {
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        println!("clear {label} median_us={}", times[4]);
    }
    let mut inverse = all();
    inverse.set_mask(Region(0, 64), Mask::default());
    inverse.set(0, 65 * 32, false);
    let before = Instant::now();
    assert_eq!(cache.clear(&inverse)?, images - 2);
    println!("clear inverted total_us={}", before.elapsed().as_micros());
    assert_eq!(remaining()?, 1);
    assert_eq!(
        sql.query_row("SELECT x,z FROM coordinate_checks", [], |r| Ok(Region(
            r.get(0)?,
            r.get(1)?
        )))?,
        Region(0, 64)
    );
    assert_eq!(cache.clear(&all())?, 2);
    assert_eq!(remaining()?, 0);
    Ok(())
}
