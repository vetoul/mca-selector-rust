//! Local script paths only. Listing and clearing never open a script file.
use super::{Connection, LIMIT, OpenFlags, Path, PathBuf, Result, TransactionBehavior, file};
use crate::jobs::ScriptTarget;
use anyhow::{Context, ensure};
use std::time::Duration;

fn kind(target: ScriptTarget) -> &'static str {
    match target {
        ScriptTarget::Change => "change",
        ScriptTarget::Filter => "filter",
        ScriptTarget::Overlay => "overlay",
    }
}

pub(crate) fn list(target: ScriptTarget) -> Result<Vec<PathBuf>> {
    load(&file()?, target)
}

pub(crate) fn record(target: ScriptTarget, path: &Path) -> Result<()> {
    update(&file()?, target, Some(path))
}

pub(crate) fn clear(target: ScriptTarget) -> Result<()> {
    update(&file()?, target, None)
}

fn load(db: &Path, target: ScriptTarget) -> Result<Vec<PathBuf>> {
    if !db.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !super::table(&db, "recent_scripts")? {
        return Ok(Vec::new());
    }
    let mut q = db.prepare(
        "SELECT path FROM recent_scripts WHERE kind=?1
        AND length(CAST(path AS BLOB)) BETWEEN 1 AND 131072 ORDER BY id DESC LIMIT ?2",
    )?;
    let rows = q.query_map((kind(target), LIMIT as i64), |r| r.get::<_, String>(0))?;
    let mut paths = Vec::new();
    for row in rows {
        let path = PathBuf::from(row?);
        if path.is_absolute() && path.file_name().is_some() {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn update(db: &Path, target: ScriptTarget, path: Option<&Path>) -> Result<()> {
    if path.is_none() && !db.try_exists()? {
        return Ok(());
    }
    let mut db = Connection::open(db)?;
    db.busy_timeout(Duration::from_secs(2))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS recent_scripts(
        id INTEGER PRIMARY KEY, kind TEXT NOT NULL, path TEXT NOT NULL,
        UNIQUE(kind, path)) STRICT;",
    )?;
    let key = kind(target);
    if let Some(path) = path {
        ensure!(path.is_absolute(), "Expected an absolute script path");
        let text = path.to_str().context("Script path is not Unicode")?;
        tx.execute(
            "INSERT OR REPLACE INTO recent_scripts(kind,path) VALUES(?1,?2)",
            (key, text),
        )?;
        tx.execute(
            "DELETE FROM recent_scripts WHERE kind=?1 AND id NOT IN
            (SELECT id FROM recent_scripts WHERE kind=?1 ORDER BY id DESC LIMIT ?2)",
            (key, LIMIT as i64),
        )?;
    } else {
        tx.execute("DELETE FROM recent_scripts WHERE kind=?1", [key])?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScriptTarget::{Change, Filter, Overlay};

    #[test]
    fn history_is_bounded_independent_and_does_not_visit_saved_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = temp.path().join("recent.sqlite");
        let path = |i| temp.path().join(format!("missing/空 {i}.rhai"));
        assert!(load(&db, Filter)?.is_empty());
        update(&db, Filter, None)?;
        assert!(!db.exists());
        update(&db, Filter, Some(&path(1)))?;
        assert!(super::super::load(&db)?.is_empty());
        Connection::open(&db)?.execute_batch(
            "CREATE TABLE recent (id INTEGER PRIMARY KEY);
            INSERT INTO recent VALUES(1);",
        )?;
        assert_eq!(load(&db, Filter)?, [path(1)]);
        for i in 0..(LIMIT + 2) {
            update(&db, Filter, Some(&path(i)))?;
        }
        update(&db, Filter, Some(&path(3)))?;
        update(&db, Overlay, Some(&path(3)))?;
        update(&db, Change, Some(&path(7)))?;
        assert!(update(&db, Filter, Some(Path::new("relative"))).is_err());
        let paths = load(&db, Filter)?;
        assert_eq!(paths.len(), LIMIT);
        assert_eq!(paths[0], path(3));
        assert_eq!(paths[1], path(LIMIT + 1));
        assert_eq!(paths.last(), Some(&path(2)));
        let real = temp.path().join("test.rhai");
        std::fs::write(&real, "true")?;
        update(&db, Filter, Some(&real))?;
        update(&db, Filter, None)?;
        assert_eq!(std::fs::read_to_string(&real)?, "true");
        assert!(load(&db, Filter)?.is_empty());
        assert_eq!(load(&db, Change)?, [path(7)]);
        assert_eq!(load(&db, Overlay)?, [path(3)]);
        assert_eq!(
            Connection::open(db)?.query_row("SELECT id FROM recent", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(!temp.path().join("missing").exists());
        Ok(())
    }
}
