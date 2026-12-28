//! A rendered tile is already a complete answer for a view or PNG.
//! Only a cache-warming request actually needs to acquire the WAL writer.
use super::Region;
use anyhow::Result;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) const BUSY_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
pub(super) enum WriteMode<'a> {
    View,
    Export(&'a Mutex<()>),
    Warm(&'a Mutex<()>),
}

impl WriteMode<'_> {
    fn check(self, cancelled: bool) -> Result<()> {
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
            Self::View => Duration::from_millis(8),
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
