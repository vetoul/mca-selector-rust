//! Recently opened dimensions. Only paths selected as main worlds are recorded.
//! Never inspect a saved location until its row is explicitly activated.
use anyhow::{Context, Result, ensure};
use mca_selector::{tiles::cache_path, world::World};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    pub dimension: String,
}

fn file() -> Result<PathBuf> {
    Ok(cache_path()?.with_file_name("recent.sqlite"))
}

fn entries(db: &Connection) -> Result<Vec<Recent>> {
    let mut q = db.prepare(
        "SELECT root, dimension FROM recent
         WHERE length(CAST(root AS BLOB)) BETWEEN 1 AND 131072
         AND length(CAST(dimension AS BLOB)) BETWEEN 1 AND 4096
         ORDER BY id DESC LIMIT ?1",
    )?;
    let items = q
        .query_map([LIMIT as i64], |row| {
            Ok(Recent {
                path: PathBuf::from(row.get::<_, String>(0)?),
                dimension: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(items.into_iter().filter(|r| r.path.is_absolute()).collect())
}

fn load(path: &Path) -> Result<Vec<Recent>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(30))?;
    entries(&db)
}

fn update(file: &Path, item: Option<&Recent>) -> Result<Vec<Recent>> {
    let mut db = Connection::open(file)?;
    db.busy_timeout(Duration::from_millis(500))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS recent(
        id INTEGER PRIMARY KEY,root TEXT NOT NULL,dimension TEXT NOT NULL,
        UNIQUE(root, dimension)) STRICT;",
    )?;
    if let Some(item) = item {
        ensure!(item.path.is_absolute(), "Expected an absolute world path");
        let root = item.path.to_str().context("World path is not Unicode")?;
        tx.execute(
            "INSERT OR REPLACE INTO recent(root,dimension) VALUES(?1,?2)",
            (root, &item.dimension),
        )?;
        tx.execute(
            "DELETE FROM recent WHERE id NOT IN (SELECT id FROM recent ORDER BY id DESC LIMIT ?1)",
            [LIMIT as i64],
        )?;
    } else {
        tx.execute("DELETE FROM recent", [])?;
    }
    let result = entries(&tx)?;
    tx.commit()?;
    Ok(result)
}

pub fn list() -> Result<Vec<Recent>> {
    load(&file()?)
}
pub fn record(world: &World) -> Result<Vec<Recent>> {
    update(
        &file()?,
        Some(&Recent {
            path: world.base.clone(),
            dimension: world.dimensions[world.dimension].0.clone(),
        }),
    )
}
pub fn clear() -> Result<Vec<Recent>> {
    update(&file()?, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_is_bounded_deduplicated_and_dimension_specific() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("recent.sqlite");
        assert!(load(&file)?.is_empty());
        assert!(!file.exists());
        let item = |n: usize| Recent {
            path: temp.path().join(format!("地図 {n}")),
            dimension: "minecraft:overworld".into(),
        };
        for n in 0..LIMIT + 2 {
            update(&file, Some(&item(n)))?;
        }
        let rows = load(&file)?;
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows.last(), Some(&item(2)));
        let latest = update(&file, Some(&item(4)))?;
        assert_eq!(latest.first(), Some(&item(4)));
        assert_eq!(latest.last(), Some(&item(2)));
        let other = Recent {
            dimension: "pack:custom/tall".into(),
            ..item(4)
        };
        let newest = update(&file, Some(&other))?;
        assert_eq!(newest[..2], [other, item(4)]);
        assert_eq!(newest, load(&file)?);
        assert!(!item(4).path.exists());
        let invalid = Recent {
            path: "relative".into(),
            ..item(4)
        };
        assert!(update(&file, Some(&invalid)).is_err());
        assert_eq!(load(&file)?, newest);
        std::fs::create_dir(item(4).path)?;
        assert!(update(&file, None)?.is_empty());
        assert!(load(&file)?.is_empty());
        assert!(item(4).path.exists());
        Ok(())
    }
}
