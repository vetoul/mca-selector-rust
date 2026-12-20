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
