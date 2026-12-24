//! Remember regions whose stored xPos and zPos agree with every occupied
//! slot. A record is useful for *any* later X/Z predicate, never as a saved
//! selection. A miss, an unsupported volume or a busy database costs a scan.
use super::{Expr, Fields, Mask, Phase, Test, index};
use crate::{
    selection::Region,
    tiles::cache_prefix,
    world::{Revision, World},
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const MAX_ROWS: usize = 65_536;

fn only_coordinates(expr: &Expr) -> bool {
    match expr {
        Expr::Test(Phase::Position, _) => true,
        Expr::Test(Phase::Metadata, Test::Number(name, ..)) => {
            matches!(name.as_str(), "xpos" | "zpos")
        }
        Expr::Not(a) => only_coordinates(a),
        Expr::And(a, b) | Expr::Or(a, b) => only_coordinates(a) && only_coordinates(b),
        _ => false,
    }
}

const CREATE: &str = "CREATE TABLE IF NOT EXISTS coordinate_checks(
    id INTEGER PRIMARY KEY, world TEXT NOT NULL, x INTEGER NOT NULL,
    z INTEGER NOT NULL, token BLOB NOT NULL, UNIQUE(world,x,z)
) STRICT;";
const INSERT: &str =
    "INSERT OR REPLACE INTO coordinate_checks(world,x,z,token) VALUES(?1,?2,?3,?4)";

fn trim(db: &Connection) -> rusqlite::Result<()> {
    db.prepare_cached(
        "DELETE FROM coordinate_checks WHERE id <=
        (SELECT MAX(id) FROM coordinate_checks) - ?1",
    )?
    .execute([MAX_ROWS as i64])?;
    Ok(())
}

/// Map renders and query scans must agree on both the source identity
/// and every occupied coordinate before either may skip a future read.
pub(crate) struct Layout {
    key: String,
    seed: Sha256,
}

impl Layout {
    fn new(region: &Path, prefix: &str) -> Option<Self> {
        let region = region.canonicalize().ok()?;
        let volume = Revision::volume(&region)?;
        Some(Self {
            key: format!("{prefix}coordinates1"),
            seed: Sha256::new()
                .chain_update(region.to_str()?.as_bytes())
                .chain_update(volume.to_le_bytes()),
        })
    }

    fn token(&self, pos: Region, occupied: &Mask, stamp: &str) -> [u8; 32] {
        self.seed
            .clone()
            .chain_update(pos.0.to_le_bytes())
            .chain_update(pos.1.to_le_bytes())
            .chain_update(bytemuck::cast_slice::<u64, u8>(&occupied.0))
            .chain_update(stamp.as_bytes())
            .finalize()
            .into()
    }

    pub(crate) fn for_tiles(region: &Path, prefix: &str, db: &Connection) -> Option<Self> {
        let layout = Self::new(region, prefix)?;
        db.execute_batch(CREATE).ok()?;
        Some(layout)
    }

    /// A matching record already covers every zoom level and display style.
    pub(crate) fn begin(
        &self,
        db: &Connection,
        pos: Region,
        mask: Mask,
        stamp: &str,
    ) -> Option<TileCheck> {
        if mask.is_empty() {
            return None;
        }
        let token = self.token(pos, &mask, stamp);
        let mut exists = db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM coordinate_checks
             WHERE world=?1 AND x=?2 AND z=?3 AND token=?4)",
            )
            .ok()?;
        let known = exists
            .query_row(params![self.key, pos.0, pos.1, token.as_slice()], |row| {
                row.get::<_, bool>(0)
            })
            .ok()?;
        (!known).then_some(TileCheck {
            pos,
            token,
            remaining: mask,
        })
    }

    /// Called only after the renderer checks the final file stamp and
    /// accepts the tile. Cache failure must never invalidate map pixels.
    pub(crate) fn save_tile(&self, db: &Connection, check: TileCheck) -> rusqlite::Result<()> {
        if !check.remaining.is_empty() {
            return Ok(());
        }
        let tx = db.unchecked_transaction()?;
        tx.prepare_cached(INSERT)?.execute(params![
            self.key,
            check.pos.0,
            check.pos.1,
            check.token.as_slice()
        ])?;
        trim(&tx)?;
        tx.commit()
    }
}

pub(crate) struct TileCheck {
    pos: Region,
    token: [u8; 32],
    remaining: Mask,
}

impl TileCheck {
    /// Use the filter reader's type and version rules, including legacy
    /// Level tags. A renderable chunk is not necessarily a valid query row.
    pub(crate) fn accept(&mut self, i: usize, method: u8, bytes: &[u8]) -> bool {
        let (x, z) = self.pos.chunk(i);
        if method & 128 != 0 || !Fields::read(bytes).is_ok_and(|f| agrees(&f, method, x, z)) {
            return false;
        }
        self.remaining.set(i, false);
        true
    }
}

pub(super) struct Checks {
    db: PathBuf,
    layout: Layout,
    known: HashSet<Region>,
    learned: Mutex<Vec<Region>>,
    can_answer: bool,
    last: Option<Region>,
}

// Keep query results independent of shared temporary directories.
pub(super) fn cache_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

impl Checks {
    pub(super) fn open(world: &World, expr: &Expr, parent: &Path) -> Option<Self> {
        if !parent.is_absolute() {
            return None;
        }
        let parent = parent.canonicalize().ok()?;
        let folder = parent.join("MCA Selector");
        let db = folder.join("tiles.sqlite");
        if [
            &world.base,
            &world.layers.region,
            &world.layers.entities,
            &world.layers.poi,
        ]
        .iter()
        .any(|p| db.starts_with(p))
            || redirected(&folder)
            || redirected(&db)
        {
            return None;
        }
        let prefix = cache_prefix(&world.root, &world.layers.region).ok()?;
        let mut checks = Self {
            db,
            layout: Layout::new(&world.layers.region, &prefix)?,
            known: HashSet::new(),
            learned: Mutex::default(),
            can_answer: only_coordinates(expr),
            // Keep a stable subset on worlds larger than the table limit.
            // Otherwise parallel completions would churn the cache on every run.
            last: world.revision.regions("region").nth(MAX_ROWS - 1),
        };
        checks.known = checks.read(world).unwrap_or_default();
        Some(checks)
    }

    // Recompute the complete lookup token from the current inventory. Never
    // interpret unchecked database bytes as a slot mask or a coordinate.
    fn token(&self, world: &World, pos: Region) -> Option<[u8; 32]> {
        let stamp = world.revision.terrain_stamp(pos)?;
        let occupied = world.regions.get(&pos)?;
        Some(self.layout.token(pos, occupied, &stamp))
    }

    fn read(&self, world: &World) -> rusqlite::Result<HashSet<Region>> {
        let conn = Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::ZERO)?;
        let mut query =
            conn.prepare("SELECT x,z,token FROM coordinate_checks WHERE world=?1 LIMIT ?2")?;
        let mut rows = query.query(params![self.layout.key, MAX_ROWS as i64])?;
        let mut known = HashSet::new();
        while let Some(row) = rows.next()? {
            let pos = Region(row.get(0)?, row.get(1)?);
            if let Some(expected) = self.token(world, pos)
                && row
                    .get_ref(2)?
                    .as_blob()
                    .is_ok_and(|bytes| bytes == expected)
            {
                known.insert(pos);
            }
        }
        Ok(known)
    }

    /// A verified layout makes X/Z tests exact even in a compound filter.
    /// Return the definite hits and the slots that still need payloads.
    pub(super) fn narrow(
        &self,
        region: Region,
        occupied: Mask,
        pending: Mask,
        expr: &Expr,
        capture: &mut Option<&index::Capture<'_>>,
    ) -> Option<(Mask, Mask)> {
        if !self.known.contains(&region) {
            return None;
        }
        if self.can_answer {
            let hits = match capture {
                Some(index) => {
                    debug_assert_eq!(pending, occupied);
                    index.add_aligned(region, occupied)
                }
                None => index::aligned(region, occupied, pending, expr),
            };
            return Some((hits, Mask::default()));
        }
        let (hits, rest) = expr.verified_positions(region, occupied, pending);
        if rest == pending {
            return None;
        }
        // A later query can widen the area. Do not publish an activity
        // or status column with values missing outside this selection.
        if let Some(batch) = capture.take() {
            batch.discard();
        }
        Some((hits, rest))
    }

    pub(super) fn remember(&self, pos: Region) {
        if self.last.is_some_and(|last| pos > last) || self.known.contains(&pos) {
            return;
        }
        let mut learned = self.learned.lock().unwrap_or_else(|e| e.into_inner());
        if learned.len() < MAX_ROWS {
            learned.push(pos);
        }
    }

    /// Only called after the whole query and the final revision check succeed.
    /// No SQLite connection or write lock is held while decoding terrain.
    pub(super) fn save(mut self, world: &World) -> anyhow::Result<()> {
        let pending = std::mem::take(self.learned.get_mut().unwrap_or_else(|e| e.into_inner()));
        if pending.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(self.db.parent().unwrap())?;
        let mut conn = Connection::open(&self.db)?;
        conn.busy_timeout(Duration::ZERO)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(CREATE)?;
        {
            let mut insert = tx.prepare(INSERT)?;
            for pos in pending {
                if let Some(token) = self.token(world, pos) {
                    insert.execute(params![self.layout.key, pos.0, pos.1, token.as_slice()])?;
                }
            }
        }
        trim(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// External payloads can change independently of the region.
pub(super) fn agrees(fields: &Fields, method: u8, x: i32, z: i32) -> bool {
    method & 128 == 0
        && fields.coordinate("xpos") == Some(x)
        && fields.coordinate("zpos") == Some(z)
}

fn redirected(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(meta) => meta.is_symlink(),
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}
