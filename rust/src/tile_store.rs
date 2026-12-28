//! A rendered tile is already a complete answer for a view or PNG.
//! Only a cache-warming request actually needs to acquire the WAL writer.
use super::{Layout, Region};
use anyhow::Result;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) const BUSY_TIMEOUT: Duration = Duration::from_secs(4);

const RENDER_TIMEOUT: Duration = Duration::from_millis(8);

pub(super) enum OpenMode {
    Render,
    Required,
}

pub(super) struct Store {
    pub(super) db: Connection,
    pub(super) layout: Option<Layout>,
}

impl Store {
    pub(super) fn open(
        db: &Path,
        region: &Path,
        prefix: &str,
        mode: OpenMode,
    ) -> Result<Option<Self>> {
        let db = Connection::open(db)?;
        // Several renderers can arrive here in the first frame, even from
        // separate windows. SQLite may skip its busy handler when upgrading
        // the journal lock. Retry only this idempotent initialization.
        let started = Instant::now();
        let timeout = match mode {
            OpenMode::Render => RENDER_TIMEOUT,
            OpenMode::Required => BUSY_TIMEOUT,
        };
        let mut delay = Duration::from_millis(2);
        loop {
            db.busy_timeout(timeout.saturating_sub(started.elapsed()))?;
            let result = db.execute_batch(
                "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA cache_size=-2048;
            CREATE TABLE IF NOT EXISTS tiles(
                world TEXT, x INTEGER, z INTEGER, stamp TEXT NOT NULL,
                saved INTEGER NOT NULL, data BLOB NOT NULL,
                PRIMARY KEY(world,x,z)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS oldest_tile ON tiles(saved);
            CREATE TABLE IF NOT EXISTS previews(
                id INTEGER PRIMARY KEY, world TEXT NOT NULL,
                x INTEGER NOT NULL, z INTEGER NOT NULL, stamp TEXT NOT NULL,
                data BLOB NOT NULL, UNIQUE(world,x,z)
            ) STRICT;
            CREATE TRIGGER IF NOT EXISTS evict_previews AFTER INSERT ON previews
            BEGIN
                DELETE FROM previews WHERE id <= NEW.id - 8192;
            END;",
            );
            match result {
                Ok(()) => break,
                Err(err)
                    if matches!(
                        err.sqlite_error_code(),
                        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                    ) && started.elapsed() < timeout =>
                {
                    std::thread::sleep(delay.min(timeout.saturating_sub(started.elapsed())));
                    delay = (delay * 2).min(Duration::from_millis(64));
                }
                Err(err)
                    if matches!(mode, OpenMode::Render)
                        && err.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(err.into()),
            }
        }
        // A search may still own the writer when a legacy cache needs
        // optional filter columns. Do not block the first map on that upgrade.
        db.busy_timeout(timeout.saturating_sub(started.elapsed()))?;
        let layout = Layout::for_tiles(region, prefix, &db);
        db.busy_timeout(BUSY_TIMEOUT)?;
        Ok(Some(Self { db, layout }))
    }

    /// Release the SQLite row before opening any external payload or
    /// decoding terrain. A stale or damaged entry is a cache miss.
    pub(super) fn read(
        &self,
        key: &str,
        r: Region,
        stamp: &str,
        coarse: bool,
        bytes: usize,
        buffer: &mut Vec<u8>,
    ) -> Result<Option<String>> {
        let lookup = if coarse {
            "SELECT stamp,data FROM previews WHERE world=?1 AND x=?2 AND z=?3"
        } else {
            "SELECT stamp,data FROM tiles WHERE world=?1 AND x=?2 AND z=?3"
        };
        let mut statement = self.db.prepare_cached(lookup)?;
        let mut rows = statement.query(params![key, r.0, r.1])?;
        if let Some(row) = rows.next()?
            && let Ok(saved) = row.get_ref(0)?.as_str()
            && saved.split('|').next() == Some(stamp)
            && let Ok(data) = row.get_ref(1)?.as_blob()
        {
            buffer.resize(bytes, 0);
            if matches!(lz4_flex::block::decompress_into(data, buffer), Ok(n) if n == bytes) {
                return Ok(Some(saved.to_owned()));
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Copy)]
pub(super) enum WriteMode<'a> {
    View,
    Export(&'a Mutex<()>),
    Warm(&'a Mutex<()>),
}

impl WriteMode<'_> {
    pub(super) fn check(self, cancelled: bool) -> Result<()> {
        if cancelled {
            let message = match self {
                Self::View => "Preview cancelled",
                Self::Export(_) | Self::Warm(_) => "Export cancelled",
            };
            anyhow::bail!(message);
        }
        Ok(())
    }

    pub(super) fn write(
        self,
        db: &Connection,
        cancelled: impl Fn() -> bool,
        insert: impl FnOnce(&mut Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        // Include time queued behind sibling writers. A busy database
        // must not cause a fresh four-second wait for each worker.
        let start = Instant::now();
        let _guard = match self {
            Self::View => None,
            Self::Export(gate) | Self::Warm(gate) => {
                Some(gate.lock().unwrap_or_else(|e| e.into_inner()))
            }
        };
        // A view gives other live renderers a short grace period. Never
        // multiply that delay by thousands of tiles during an export.
        let slice = match self {
            Self::View => RENDER_TIMEOUT,
            Self::Export(_) => Duration::ZERO,
            Self::Warm(_) => Duration::from_millis(25),
        };
        db.busy_timeout(slice)?;
        let result = self.acquire(db, start, &cancelled);
        // Keep the original timeout for later operations, including clear.
        db.busy_timeout(BUSY_TIMEOUT)?;
        self.check(cancelled())?;
        if let Some(mut tx) = result? {
            insert(&mut tx)?;
            self.check(cancelled())?;
            tx.commit()?;
        }
        Ok(())
    }

    fn acquire<'db>(
        self,
        db: &'db Connection,
        start: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Transaction<'db>>> {
        loop {
            self.check(cancelled())?;
            match Transaction::new_unchecked(db, TransactionBehavior::Immediate) {
                Ok(tx) => break Ok(Some(tx)),
                Err(e) if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                    if !matches!(self, Self::Warm(_)) {
                        break Ok(None);
                    }
                    if start.elapsed() >= BUSY_TIMEOUT {
                        break Err(e.into());
                    }
                }
                Err(e) => break Err(e.into()),
            }
        }
    }
}

pub(super) fn insert(
    tx: &Transaction<'_>,
    key: &str,
    r: Region,
    stamp: &str,
    packed: &[u8],
    coarse: bool,
) -> Result<()> {
    if coarse {
        // The insertion trigger expires old row IDs with one index
        // range scan. Replacing a key gives the new data a fresh ID.
        tx.prepare_cached(
            "INSERT OR REPLACE INTO previews(world,x,z,stamp,data) VALUES(?,?,?,?,?)",
        )?
        .execute(params![key, r.0, r.1, stamp, packed])?;
        return Ok(());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO tiles(world,x,z,stamp,saved,data) VALUES(?,?,?,?,?,?)",
    )?
    .execute(params![key, r.0, r.1, stamp, now, packed])?;
    // Limit stored tile count independently of the visible texture budget.
    if tx
        .prepare_cached("SELECT count(*) FROM tiles")?
        .query_row([], |row| row.get::<_, i64>(0))?
        > 2048
    {
        tx.execute("DELETE FROM tiles WHERE (world,x,z) IN (SELECT world,x,z FROM tiles ORDER BY saved LIMIT 128)",[])?;
    }
    Ok(())
}
