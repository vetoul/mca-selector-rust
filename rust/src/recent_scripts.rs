//! Local script paths only. Listing and clearing never open a script file.
use super::{Connection, LIMIT, OpenFlags, Path, PathBuf, Result, TransactionBehavior, file};
use crate::jobs::ScriptTarget;
use anyhow::{Context, ensure};
use mca_selector::groovy::ScriptHistory;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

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

// A live Groovy map checks the generation when it redraws. Never open
// SQLite from a frame callback, or consult a script path on disk.
static REVISION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

pub(crate) fn record(target: ScriptTarget, path: &Path) -> Result<()> {
    update(&file()?, target, Some(path))?;
    REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

pub(crate) fn clear(target: ScriptTarget) -> Result<()> {
    update(&file()?, target, None)?;
    REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

fn open(path: &Path) -> Result<Option<Connection>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(100))?;
    Ok(super::table(&db, "recent_scripts")?.then_some(db))
}

fn load(path: &Path, target: ScriptTarget) -> Result<Vec<PathBuf>> {
    let Some(db) = open(path)? else {
        return Ok(Vec::new());
    };
    Ok(entries(&db, target)?
        .into_iter()
        .map(|(_, path)| path)
        .collect())
}

pub(crate) fn snapshot() -> Result<ScriptHistory> {
    read_history(&file()?)
}

fn read_history(path: &Path) -> Result<ScriptHistory> {
    let revision = revision();
    let Some(mut db) = open(path)? else {
        return Ok(ScriptHistory {
            revision,
            ..Default::default()
        });
    };
    let tx = db.transaction()?;
    let history = ScriptHistory {
        revision,
        filter: entries(&tx, ScriptTarget::Filter)?,
        change: entries(&tx, ScriptTarget::Change)?,
        overlay: entries(&tx, ScriptTarget::Overlay)?,
    };
    tx.commit()?;
    Ok(history)
}

fn entries(db: &Connection, target: ScriptTarget) -> Result<Vec<(i64, PathBuf)>> {
    let mut q = db.prepare(
        "SELECT id, path FROM recent_scripts WHERE kind=?1
        AND length(CAST(path AS BLOB)) BETWEEN 1 AND 131072 ORDER BY id DESC LIMIT ?2",
    )?;
    let mut rows = q.query((kind(target), LIMIT as i64))?;
    let mut paths = Vec::new();
    while let Some(row) = rows.next()? {
        let path = row.get_ref(1)?.as_str()?;
        if !path.contains('\0')
            && Path::new(path).is_absolute()
            && Path::new(path).file_name().is_some()
        {
            paths.push((row.get(0)?, PathBuf::from(path)));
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
        // Java keys RecentFiles by epoch milliseconds. Keep pre-existing
        // sequence numbers and break ties if two opens share a clock tick.
        let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        tx.execute(
            "INSERT OR REPLACE INTO recent_scripts(id,kind,path)
             SELECT max(?3, coalesce(max(id)+1, ?3)), ?1, ?2 FROM recent_scripts",
            (key, text, now),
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
    fn script_history_keeps_old_keys_and_does_not_open_script_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = temp.path().join("recent.sqlite");
        let old = temp.path().join("missing/old.groovy");
        let new = temp.path().join("missing/雪 山 $script.groovy");
        assert!(read_history(&db)?.filter.is_empty());
        assert!(!db.exists());
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "CREATE TABLE recent_scripts(
                id INTEGER PRIMARY KEY, kind TEXT NOT NULL, path TEXT NOT NULL,
                UNIQUE(kind, path)) STRICT;",
        )?;
        conn.execute(
            "INSERT INTO recent_scripts VALUES(1,'filter',?1),(2,'filter','relative.groovy')",
            [old.to_str().unwrap()],
        )?;
        let before = std::fs::read(&db)?;
        assert_eq!(read_history(&db)?.filter, [(1, old.clone())]);
        assert_eq!(std::fs::read(&db)?, before);
        update(&db, Filter, Some(&new))?;
        update(&db, Change, Some(&old))?;
        update(&db, Overlay, Some(&new))?;
        let approved = read_history(&db)?;
        assert_eq!(approved.filter.len(), 2);
        assert_eq!(approved.filter[0].1, new);
        assert!(approved.filter[0].0 > 1_000_000_000_000);
        assert_eq!(approved.filter[1], (1, old.clone()));
        assert!(approved.change[0].0 > approved.filter[0].0);
        assert_eq!(approved.change[0].1, old);
        assert_eq!(approved.overlay[0].1, new);

        // Simulate a clock rollback. A later open must still sort first.
        let future = approved.overlay[0].0 + 86_400_000;
        conn.execute(
            "UPDATE recent_scripts SET id=?1 WHERE kind='overlay'",
            [future],
        )?;
        update(&db, Filter, Some(&old))?;
        update(&db, Change, None)?;
        let next = read_history(&db)?;
        assert_eq!(next.filter[0], (future + 1, old));
        assert!(next.change.is_empty());
        assert_eq!(approved.change.len(), 1);
        assert!(!new.parent().unwrap().exists());
        Ok(())
    }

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
