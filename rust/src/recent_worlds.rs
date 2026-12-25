//! The database keeps a directory snapshot alongside each recent entry.
//! Normal startup never decodes it. Only an explicit Groovy approval reads it.
use super::{Connection, LIMIT, OpenFlags, Path, Result, World, file, has_column, table};
use mca_selector::groovy::{RecentWorld, WorldHistory};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

static REVISION: AtomicU64 = AtomicU64::new(0);
const MAX_BYTES: usize = 1 << 20;

pub(super) fn changed() {
    REVISION.fetch_add(1, Ordering::Release);
}

pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

pub(super) fn encode(world: &World) -> Option<String> {
    // Keep the ordinary history usable even if an unusually large or
    // non-Unicode pack cannot be represented by the Java adapter.
    let data = serde_json::to_string(&RecentWorld::capture(world)).ok()?;
    (data.len() <= MAX_BYTES).then_some(data)
}

pub(crate) fn snapshot() -> Result<WorldHistory> {
    read(&file()?)
}

fn read(path: &Path) -> Result<WorldHistory> {
    let mut history = WorldHistory {
        revision: revision(),
        entries: Vec::new(),
    };
    if !path.try_exists()? {
        return Ok(history);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(100))?;
    if !table(&db, "recent")? || !has_column(&db, "catalog")? {
        return Ok(history);
    }
    let mut statement = db.prepare(
        "SELECT id, catalog FROM recent
         WHERE octet_length(catalog) BETWEEN 1 AND ?1 ORDER BY id DESC LIMIT ?2",
    )?;
    let mut rows = statement.query([MAX_BYTES as i64, LIMIT as i64])?;
    while let Some(row) = rows.next()? {
        let Ok(text) = row.get_ref(1)?.as_str() else {
            continue;
        };
        let Ok(world) = serde_json::from_str::<RecentWorld>(text) else {
            continue;
        };
        let valid = |p: &Path| p.is_absolute() && !p.as_os_str().as_encoded_bytes().contains(&0);
        // Two editor entries can refer to one Java folder, for example
        // when a dimension was also opened directly. Keep the newest.
        if valid(&world.folder)
            && !world.dimensions.is_empty()
            && world.dimensions.iter().all(|p| valid(p))
            && !history
                .entries
                .iter()
                .any(|(_, entry)| entry.folder == world.folder)
        {
            history.entries.push((row.get(0)?, world));
        }
    }
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recent::{Recent, write};
    use mca_selector::{fixture, world::Overrides};

    #[test]
    fn world_snapshots_are_bounded_portable_and_read_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("history.sqlite");
        assert!(read(&db)?.entries.is_empty() && !db.exists());
        let root = tmp.path().join("save");
        let custom = tmp.path().join("alternate");
        fixture::generate(&root, 1, false)?;
        fixture::generate(&custom, 1, false)?;
        let region = custom.join("region");
        let world = World::open_layers(
            &root,
            None,
            Overrides {
                region: Some(&region),
                ..Default::default()
            },
        )?;
        let recent = Recent::from_world(&world);
        write(&db, Some(&recent), Some(&world))?;
        let before = std::fs::read(&db)?;
        let expected = custom.canonicalize()?;
        std::fs::rename(&custom, tmp.path().join("offline"))?;
        let history = read(&db)?;
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].1.folder, expected);
        assert_eq!(
            history.entries[0].1.dimensions,
            std::slice::from_ref(&world.root)
        );
        assert_eq!(std::fs::read(&db)?, before);
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "INSERT INTO recent(root,dimension,catalog)
            SELECT root,'duplicate',catalog FROM recent",
        )?;
        conn.execute("INSERT INTO recent(root,dimension,catalog) VALUES('bad','bad',CAST(zeroblob(?1) AS TEXT))",[MAX_BYTES as i64+1])?;
        conn.execute(
            "INSERT INTO recent(root,dimension,catalog) VALUES('relative','relative',?1)",
            [r#"{"folder":"relative","dimensions":["relative"]}"#],
        )?;
        let filtered = read(&db)?;
        assert_eq!(filtered.entries.len(), 1);
        assert!(filtered.entries[0].0 > history.entries[0].0);
        assert_eq!(filtered.entries[0].1.folder, expected);
        write(&db, None, None)?;
        assert!(read(&db)?.entries.is_empty());
        assert!(!custom.exists());
        Ok(())
    }
}
