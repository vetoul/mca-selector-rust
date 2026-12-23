//! Recently opened dimensions. Only paths selected as main worlds are recorded.
//! Never inspect a saved location until its row is explicitly activated.
use crate::input_paths::InputPaths;
use anyhow::{Context, Result, ensure};
use mca_selector::{tiles::cache_path, world::World};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[path = "recent_scripts.rs"]
pub(crate) mod scripts;

const LIMIT: usize = 10;

fn table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    pub dimension: String,
    pub inputs: InputPaths,
}

fn file() -> Result<PathBuf> {
    Ok(cache_path()?.with_file_name("recent.sqlite"))
}

fn has_inputs(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('recent') WHERE name='inputs')",
        [],
        |row| row.get(0),
    )?)
}

fn entries(db: &Connection) -> Result<Vec<Recent>> {
    // Old databases must stay read-only until an explicit open or clear.
    let inputs = if has_inputs(db)? { "inputs" } else { "''" };
    let mut q = db.prepare(&format!(
        "SELECT root, dimension, {inputs} FROM recent
         WHERE octet_length(root) BETWEEN 1 AND 131072
         AND octet_length(dimension) BETWEEN 1 AND 4096
         AND octet_length({inputs}) <= ?2
         ORDER BY id DESC LIMIT ?1",
    ))?;
    let mut rows = q.query([LIMIT as i64, InputPaths::MAX_STORED_BYTES as i64])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let (Ok(root), Ok(dimension), Ok(body)) = (
            row.get_ref(0)?.as_str(),
            row.get_ref(1)?.as_str(),
            row.get_ref(2)?.as_str(),
        ) else {
            continue;
        };
        if Path::new(root).is_absolute()
            && !root.contains('\0')
            && !dimension.contains('\0')
            && let Ok(inputs) = InputPaths::parse(body)
        {
            items.push(Recent {
                path: root.into(),
                dimension: dimension.into(),
                inputs,
            });
        }
    }
    Ok(items)
}

fn load(path: &Path) -> Result<Vec<Recent>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(30))?;
    if !table(&db, "recent")? {
        return Ok(Vec::new());
    }
    entries(&db)
}

fn update(file: &Path, item: Option<&Recent>) -> Result<Vec<Recent>> {
    let mut db = Connection::open(file)?;
    db.busy_timeout(Duration::from_millis(500))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS recent(
        id INTEGER PRIMARY KEY,root TEXT NOT NULL,dimension TEXT NOT NULL,
        inputs TEXT NOT NULL DEFAULT '', UNIQUE(root, dimension)) STRICT;",
    )?;
    if !has_inputs(&tx)? {
        tx.execute_batch("ALTER TABLE recent ADD COLUMN inputs TEXT NOT NULL DEFAULT '';")?;
    }
    if let Some(item) = item {
        ensure!(item.path.is_absolute(), "Expected an absolute world path");
        let root = item.path.to_str().context("World path is not Unicode")?;
        tx.execute(
            "INSERT OR REPLACE INTO recent(root,dimension,inputs) VALUES(?1,?2,?3)",
            (root, &item.dimension, item.inputs.stored()?),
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
            inputs: InputPaths::current(world),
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
    fn legacy_history_upgrades_on_write_and_retains_custom_inputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("history.sqlite");
        let db = Connection::open(&file)?;
        db.execute_batch("CREATE TABLE recent(id INTEGER PRIMARY KEY, root TEXT NOT NULL,dimension TEXT NOT NULL,UNIQUE(root,dimension)) STRICT;")?;
        db.execute(
            "INSERT INTO recent(root,dimension) VALUES(?1,'minecraft:overworld')",
            [dir.path().to_str().unwrap()],
        )?;
        let mut item = load(&file)?.pop().unwrap();
        assert_eq!(item.inputs, InputPaths::default());
        assert!(!has_inputs(&db)?);
        item.inputs.poi = Some(dir.path().join("points of interest"));
        update(&file, Some(&item))?;
        assert!(has_inputs(&db)?);
        assert_eq!(load(&file)?, [item]);
        db.execute("UPDATE recent SET inputs=?1", [r#"{"region":"local"}"#])?;
        assert!(load(&file)?.is_empty());
        Ok(())
    }

    #[test]
    fn oversized_inputs_are_skipped_before_decoding_recent_worlds() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("recent.sqlite");
        let valid = Recent {
            path: temp.path().join("offline"),
            dimension: "minecraft:overworld".into(),
            inputs: InputPaths::default(),
        };
        update(&file, Some(&valid))?;
        let db = Connection::open(&file)?;
        let root = temp.path().to_str().unwrap();
        // Invalid UTF-8 should only affect the individual row. The oversized
        // entry must be excluded before applying the display limit.
        for i in 1..LIMIT {
            db.execute(
                "INSERT INTO recent(root,dimension,inputs) VALUES(?1,?2,CAST(x'ff' AS TEXT))",
                (root, i.to_string()),
            )?;
        }
        db.execute(
            "INSERT INTO recent(root,dimension,inputs)
             VALUES(?1,'other',CAST(zeroblob(?2) AS TEXT))",
            (root, InputPaths::MAX_STORED_BYTES as i64 + 1),
        )?;
        assert_eq!(load(&file)?, [valid]);
        Ok(())
    }

    #[test]
    fn history_is_bounded_deduplicated_and_dimension_specific() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("recent.sqlite");
        assert!(load(&file)?.is_empty());
        assert!(!file.exists());
        let item = |n: usize| Recent {
            path: temp.path().join(format!("地図 {n}")),
            inputs: InputPaths::default(),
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
