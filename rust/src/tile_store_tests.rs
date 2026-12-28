//! Verify PNG and preview delivery separately from durable cache operations.
use super::*;
use rusqlite::Connection;
use std::cell::Cell;

fn count(db: &Connection, table: &str) -> rusqlite::Result<i64> {
    db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
}

fn check_idle(db: &Connection) -> Result<()> {
    assert!(db.is_autocommit());
    let timeout: i64 = db.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
    assert_eq!(timeout, store::BUSY_TIMEOUT.as_millis() as i64);
    Ok(())
}

#[test]
fn busy_cache_delivers_both_resolutions_and_retries_on_next_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("world");
    crate::fixture::generate(&root, 1, false)?;
    let reference = Tiles::open(&root, &dir.path().join("ref"), Display::default())?;
    let file = dir.path().join("cache");
    let mut renderer = Tiles::open(&root, &file, Display::default())?;
    let writer = Connection::open(&file)?;
    let region = Region(0, 0);
    let gate = Mutex::new(());
    let progress = WriteProgress::default();
    let table = |stride| if stride == 1 { "tiles" } else { "previews" };
    for stride in [1, 16] {
        let expected = reference.render_at(region, None, stride)?.pixels;
        let scale = stride.to_string().parse().unwrap();
        writer.execute_batch("BEGIN IMMEDIATE")?;
        let (image, damaged) = renderer.preview_at(region, None, stride)?;
        assert!(damaged.is_none());
        assert_eq!(image.pixels, expected);
        assert_eq!(
            renderer.export_tile(region, &Mask::FULL, scale, None, &progress, &gate)?,
            expected
        );
        check_idle(&renderer.store().db)?;
        assert_eq!(count(&writer, table(stride))?, 0);
        writer.execute_batch("ROLLBACK")?;
        assert_eq!(renderer.render_at(region, None, stride)?.pixels, expected);
        assert_eq!(count(&writer, table(stride))?, 1);
    }
    Ok(())
}

#[test]
fn failed_initialization_only_bypasses_a_busy_writer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("world");
    crate::fixture::generate(&root, 1, false)?;
    let world = World::open(&root)?;
    let file = dir.path().join("cache");
    let invalid = [0x77; 4096];
    std::fs::write(&file, invalid)?;
    let error = Tiles::for_rendering(&world, &file, Display::default())
        .err()
        .expect("invalid database should not be ignored");
    assert_eq!(
        error
            .downcast_ref::<rusqlite::Error>()
            .unwrap()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase)
    );
    assert_eq!(std::fs::read(&file)?, invalid);
    Ok(())
}

#[test]
fn explicit_warm_retries_and_checks_for_cancellation_between_attempts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA journal_mode=WAL")?;
    let owner = Connection::open(&path)?;
    owner.execute_batch("BEGIN IMMEDIATE")?;
    let gate = Mutex::new(());
    let mode = WriteMode::Warm(&gate);
    let poll = Cell::new(0);
    let cancelled = mode.write(
        &db,
        || {
            poll.set(poll.get() + 1);
            poll.get() >= 2
        },
        |_| panic!("cancelled warm-up wrote a tile"),
    );
    assert_eq!(cancelled.unwrap_err().to_string(), "Export cancelled");
    check_idle(&db)?;
    assert!(!owner.is_autocommit());
    poll.set(0);
    let wrote = Cell::new(false);
    mode.write(
        &db,
        || {
            poll.set(poll.get() + 1);
            if poll.get() == 2 {
                owner.execute_batch("ROLLBACK").unwrap();
            }
            false
        },
        |tx| {
            assert!(!tx.is_autocommit());
            wrote.set(true);
            Ok(())
        },
    )?;
    assert!(wrote.get(), "cache warming must take the writer");
    check_idle(&db)
}

#[test]
fn cancellation_after_insert_rolls_back_pixels_and_filter_columns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("world");
    crate::fixture::generate(&root, 1, false)?;
    let tiles = Tiles::open(&root, &dir.path().join("db"), Display::default())?;
    let gate = Mutex::new(());
    for (stride, table) in [(1, "tiles"), (16, "previews")] {
        let result = tiles.tile_at(
            Region(0, 0),
            stride,
            None,
            WriteMode::Warm(&gate),
            Vec::new(),
            || {
                if tiles.store().db.is_autocommit() || count(&tiles.store().db, table).unwrap() == 0
                {
                    return false;
                }
                if tiles.store().layout.is_some() {
                    assert_eq!(count(&tiles.store().db, "coordinate_checks").unwrap(), 1);
                }
                true
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "Export cancelled");
        check_idle(&tiles.store().db)?;
        assert_eq!(count(&tiles.store().db, table)?, 0);
        if tiles.store().layout.is_some() {
            assert_eq!(count(&tiles.store().db, "coordinate_checks")?, 0);
        }
    }
    Ok(())
}

#[test]
fn optional_metadata_failure_keeps_pixels_but_tile_errors_propagate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("world");
    crate::fixture::generate(&root, 1, false)?;
    let tiles = Tiles::open(&root, &dir.path().join("db"), Display::default())?;
    if tiles.store().layout.is_some() {
        // FAIL leaves the offending row in place unless the savepoint is
        // rolled back. The image must still be a valid committed tile.
        tiles.store().db.execute_batch(
            "CREATE TRIGGER metadata_failure AFTER INSERT ON coordinate_checks
            BEGIN SELECT RAISE(FAIL,'test metadata error'); END;",
        )?;
    }
    let r = Region(0, 0);
    assert_eq!(tiles.tile(r)?.len(), BYTES);
    if tiles.store().layout.is_some() {
        assert_eq!(count(&tiles.store().db, "coordinate_checks")?, 0);
    }
    assert_eq!(count(&tiles.store().db, "tiles")?, 1);
    tiles.store().db.execute_batch(
        "DELETE FROM tiles;
        CREATE TRIGGER pixel_failure AFTER INSERT ON tiles
        BEGIN SELECT RAISE(FAIL,'test pixel error'); END;",
    )?;
    let result = tiles.tile(r);
    assert!(format!("{:#}", result.unwrap_err()).contains("test pixel error"));
    check_idle(&tiles.store().db)?;
    assert_eq!(count(&tiles.store().db, "tiles")?, 0);
    Ok(())
}
