//! Remember which occupied slots agree with their stored xPos and zPos.
//! Map renders and full metadata scans share compressed InhabitedTime rows.
//! Re-evaluate the current expression every time. Cache misses cost a scan.
use super::{Expr, Fields, Mask, Phase, Query, Test, activity, index};
use crate::{
    selection::Region,
    tiles::cache_prefix,
    world::{Layers, Revision, World, WorldFiles},
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const MAX_ROWS: usize = 65_536;

// Only these expressions can be evaluated entirely from aligned columns.
// Other predicates can still benefit from partial decisions.
fn cache_only(expr: &Expr) -> bool {
    match expr {
        Expr::Test(Phase::Position, _) => true,
        Expr::Test(Phase::Metadata, Test::Number(name, ..)) => {
            matches!(name.as_str(), "xpos" | "zpos" | "inhabitedtime")
        }
        Expr::Not(a) => cache_only(a),
        Expr::And(a, b) | Expr::Or(a, b) => cache_only(a) && cache_only(b),
        _ => false,
    }
}

const CREATE: &str = "CREATE TABLE IF NOT EXISTS coordinate_checks(
    id INTEGER PRIMARY KEY, world TEXT NOT NULL, x INTEGER NOT NULL,
    z INTEGER NOT NULL, token BLOB NOT NULL, slots BLOB, activity BLOB, UNIQUE(world,x,z)
) STRICT;";
const INSERT: &str = "INSERT OR REPLACE INTO coordinate_checks(world,x,z,token,slots,activity) VALUES(?1,?2,?3,?4,?5,?6)";

fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(CREATE)?;
    if db
        .prepare("SELECT slots FROM coordinate_checks LIMIT 0")
        .is_err()
    {
        db.prepare("SELECT id,world,x,z,token FROM coordinate_checks LIMIT 0")?;
        db.execute_batch("ALTER TABLE coordinate_checks ADD COLUMN slots BLOB")?;
    }
    if db
        .prepare("SELECT activity FROM coordinate_checks LIMIT 0")
        .is_err()
    {
        db.execute_batch("ALTER TABLE coordinate_checks ADD COLUMN activity BLOB")?;
    }
    Ok(())
}

fn slots(mask: &Mask) -> Option<&[u8]> {
    (*mask != Mask::FULL).then(|| bytemuck::cast_slice(&mask.0))
}

// Keep the original 32-byte digest for a completely aligned region.
// Otherwise append one bit per exceptional slot and bind those bits to
// the file and occupancy digest. Older clients reject the longer token.
// Truncating it cannot promote the row to a fully verified region.
fn encode<'a>(base: &'a [u8; 32], exceptions: Option<&Mask>) -> std::borrow::Cow<'a, [u8]> {
    use std::borrow::Cow;
    let Some(mask) = exceptions else {
        return Cow::Borrowed(base);
    };
    let bits = bytemuck::cast_slice::<u64, u8>(&mask.0);
    let mut result = Vec::with_capacity(32 + bits.len());
    result.extend_from_slice(
        &Sha256::new()
            .chain_update(base)
            .chain_update(bits)
            .finalize(),
    );
    result.extend_from_slice(bits);
    Cow::Owned(result)
}

fn verify(base: &[u8; 32], occupied: &Mask, token: &[u8]) -> Option<Mask> {
    if token == base {
        return Some(Mask::default());
    }
    let (digest, bits) = token.split_at_checked(32)?;
    let mask = Mask(bytemuck::try_pod_read_unaligned(bits).ok()?);
    if mask.is_empty() || &mask == occupied || mask.intersect(*occupied) != mask {
        return None;
    }
    let expected = Sha256::new()
        .chain_update(base)
        .chain_update(bits)
        .finalize();
    (digest == &expected[..]).then_some(mask)
}

fn trim(db: &Connection) -> rusqlite::Result<()> {
    db.prepare_cached(
        "DELETE FROM coordinate_checks WHERE id <=
        (SELECT MAX(id) FROM coordinate_checks) - ?1",
    )?
    .execute([MAX_ROWS as i64])?;
    Ok(())
}

/// Map renders and query scans must agree on both the source identity
/// and the coordinates of each slot they skip on a future read.
pub(crate) struct Layout {
    region: PathBuf,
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
            region,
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
        schema(db).ok()?;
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
        let mut query = db
            .prepare_cached("SELECT token FROM coordinate_checks WHERE world=?1 AND x=?2 AND z=?3 AND activity IS NOT NULL")
            .ok()?;
        let mut rows = query.query(params![self.key, pos.0, pos.1]).ok()?;
        let known = rows.next().ok()?.is_some_and(|row| {
            row.get_ref(0)
                .ok()
                .and_then(|v| v.as_blob().ok())
                .and_then(|stored| verify(&token, &mask, stored))
                .is_some()
        });
        (!known).then(|| TileCheck {
            activity: Box::new([0; 1024]),
            pos,
            token,
            occupied: mask,
            remaining: mask,
            exceptions: Mask::default(),
        })
    }

    /// Called only after the renderer checks the final file stamp and
    /// accepts the tile. Cache failure must never invalidate map pixels.
    pub(crate) fn save_tile(&self, db: &Connection, check: TileCheck) -> rusqlite::Result<()> {
        if !check.remaining.is_empty() || check.exceptions == check.occupied {
            return Ok(());
        }
        let token = encode(
            &check.token,
            (!check.exceptions.is_empty()).then_some(&check.exceptions),
        );
        let activity = activity::pack(&check.activity).map(|row| activity::bind(&token, &row));
        let tx = db.unchecked_transaction()?;
        tx.prepare_cached(INSERT)?.execute(params![
            self.key,
            check.pos.0,
            check.pos.1,
            token.as_ref(),
            slots(&check.occupied),
            activity
        ])?;
        trim(&tx)?;
        tx.commit()
    }
}

pub(crate) struct TileCheck {
    activity: Box<index::Row>,
    pos: Region,
    token: [u8; 32],
    occupied: Mask,
    remaining: Mask,
    exceptions: Mask,
}

impl TileCheck {
    /// Use the filter reader's type and version rules, including legacy
    /// Level tags. A renderable chunk is not necessarily a valid query row.
    pub(crate) fn accept(&mut self, i: usize, method: u8, bytes: &[u8]) -> bool {
        let (x, z) = self.pos.chunk(i);
        let Ok(fields) = Fields::read(bytes) else {
            return false;
        };
        if !agrees(&fields, method, x, z) {
            self.exceptions.set(i, true);
        } else {
            self.activity[i] = fields.inhabited_time();
        }
        self.remaining.set(i, false);
        true
    }
}

// Full regions need only a key for occupancy. Sparse maps live until indexing
// finishes and are discarded together if any part of the database read fails.
#[derive(Default)]
struct Verified {
    positions: HashSet<Region>,
    sparse: HashMap<Region, Mask>,
    exceptions: HashMap<Region, Mask>,
    activity: activity::Store,
}

impl Verified {
    fn occupancy(&self, pos: Region) -> Option<Mask> {
        self.positions
            .contains(&pos)
            .then(|| self.sparse.get(&pos).copied().unwrap_or(Mask::FULL))
    }
}

struct Learned {
    pos: Region,
    exceptions: Option<Box<Mask>>,
    activity: Option<Box<[u8]>>,
}

#[derive(Default)]
struct Pending {
    rows: Vec<Learned>,
    activity_bytes: usize,
}

pub(super) struct Checks {
    db: PathBuf,
    layout: Layout,
    known: Verified,
    learned: Mutex<Pending>,
    cache_only: bool,
    last: Option<Region>,
}

// Keep query results independent of shared temporary directories.
pub(super) fn cache_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

pub(super) struct Narrowed {
    pub(super) hits: Mask,
    pub(super) rest: Mask,
    // Seed the desktop column if it still needs exceptional records.
    pub(super) activity: Option<Box<index::Row>>,
}

impl Checks {
    fn prepare(
        base: &Path,
        root: &Path,
        layers: &Layers,
        revision: &Revision,
        query: &Query,
        parent: &Path,
    ) -> Option<Self> {
        if !parent.is_absolute() {
            return None;
        }
        let folder = parent.canonicalize().ok()?.join("MCA Selector");
        let db = folder.join("tiles.sqlite");
        if [base, &layers.region, &layers.entities, &layers.poi]
            .iter()
            .any(|p| db.starts_with(p))
            || redirected(&folder)
            || redirected(&db)
        {
            return None;
        }
        let prefix = cache_prefix(root, &layers.region).ok()?;
        Some(Self {
            db,
            layout: Layout::new(&layers.region, &prefix)?,
            known: Verified::default(),
            learned: Mutex::default(),
            cache_only: cache_only(&query.expr),
            // Keep a stable subset on worlds larger than the table limit.
            // Otherwise parallel completions would churn the cache on every run.
            last: revision.regions("region").nth(MAX_ROWS - 1),
        })
    }

    pub(super) fn open(world: &World, query: &Query, parent: &Path) -> Option<Self> {
        let mut checks = Self::prepare(
            &world.base,
            &world.root,
            &world.layers,
            &world.revision,
            query,
            parent,
        )?;
        checks.known = checks
            .read(&world.revision, Some(&world.regions), query.needs.activity)
            .unwrap_or_default();
        Some(checks)
    }

    /// Only CSV queries may derive header occupancy from a previous scan.
    /// Edits and ordinary world opens always read the actual region headers.
    pub(super) fn for_csv(
        files: WorldFiles,
        query: &Query,
    ) -> anyhow::Result<(World, Option<Self>)> {
        let mut checks = cache_root().and_then(|parent| {
            Self::prepare(
                &files.base,
                &files.root,
                &files.layers,
                &files.revision,
                query,
                &parent,
            )
        });
        let verified = checks
            .as_ref()
            .and_then(|cache| cache.read(&files.revision, None, query.needs.activity).ok())
            .unwrap_or_default();
        let world = files.index_with(|| Ok(()), || {}, |pos| verified.occupancy(pos))?;
        if let Some(cache) = &mut checks {
            cache.known = Verified {
                sparse: HashMap::new(),
                ..verified
            };
        }
        Ok((world, checks))
    }

    // A complete scan already decodes activity while checking the layout.
    // Queries without a time predicate deliberately don't load cached activity,
    // so only populate new rows for those queries. Never overwrite an existing
    // time column just because it wasn't requested.
    pub(super) fn collect_activity(&self, pos: Region, requested: bool) -> bool {
        self.last.is_none_or(|last| pos <= last)
            && if requested {
                !self.known.activity.contains(pos)
            } else {
                !self.known.positions.contains(&pos)
            }
    }

    // Compute coordinate-only results once per region. The caller must still
    // verify every record and evaluate exceptions from the actual fields.
    pub(super) fn aligned_coordinates(
        &self,
        pos: Region,
        occupied: Mask,
        query: &Query,
    ) -> Option<Mask> {
        (self.cache_only && !query.needs.activity)
            .then(|| index::aligned(pos, occupied, occupied, &query.expr, None))
    }

    pub(super) fn reused_headers(&self) -> usize {
        self.known.positions.len()
    }

    // Recompute the complete lookup token from the current inventory.
    fn token(&self, world: &World, pos: Region) -> Option<[u8; 32]> {
        let stamp = world.revision.terrain_stamp(&self.layout.region, pos)?;
        let occupied = world.regions.get(&pos)?;
        Some(self.layout.token(pos, occupied, &stamp))
    }

    fn read(
        &self,
        revision: &Revision,
        indexed: Option<&BTreeMap<Region, Mask>>,
        activity: bool,
    ) -> rusqlite::Result<Verified> {
        use rusqlite::types::ValueRef;
        let conn = Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::ZERO)?;
        // Old versions stored the digest alone. It proves a full region
        // without extra data. A sparse one needs the actual header on a miss.
        const LAYOUT: &str =
            "SELECT x,z,token,slots,NULL FROM coordinate_checks WHERE world=?1 LIMIT ?2";
        const ACTIVITY: &str =
            "SELECT x,z,token,slots,activity FROM coordinate_checks WHERE world=?1 LIMIT ?2";
        const LEGACY: &str =
            "SELECT x,z,token,NULL,NULL FROM coordinate_checks WHERE world=?1 LIMIT ?2";
        let mut query = if activity {
            conn.prepare(ACTIVITY).or_else(|_| conn.prepare(LAYOUT))
        } else {
            conn.prepare(LAYOUT)
        }
        .or_else(|_| conn.prepare(LEGACY))?;
        let mut rows = query.query(params![self.layout.key, MAX_ROWS as i64])?;
        let mut known = Verified::default();
        while let Some(row) = rows.next()? {
            let pos = Region(row.get(0)?, row.get(1)?);
            let Some(stamp) = revision.terrain_stamp(&self.layout.region, pos) else {
                continue;
            };
            let occupied = if let Some(regions) = indexed {
                let Some(&mask) = regions.get(&pos) else {
                    continue;
                };
                mask
            } else {
                match row.get_ref(3)? {
                    ValueRef::Null => Mask::FULL,
                    ValueRef::Blob(bytes) if bytes.len() == size_of::<[u64; 16]>() => {
                        Mask(bytemuck::pod_read_unaligned(bytes))
                    }
                    _ => continue,
                }
            };
            let expected = self.layout.token(pos, &occupied, &stamp);
            if let ValueRef::Blob(token) = row.get_ref(2)?
                && let Some(exceptions) = verify(&expected, &occupied, token)
            {
                if let ValueRef::Blob(blob) = row.get_ref(4)? {
                    known.activity.insert(pos, token, blob);
                }
                if !exceptions.is_empty() {
                    known.exceptions.insert(pos, exceptions);
                }
                if !known.positions.insert(pos) {
                    // The schema requires unique positions. Treat a malformed
                    // table as a miss instead of combining conflicting rows.
                    return Err(rusqlite::Error::InvalidQuery);
                }
                if indexed.is_none() && occupied != Mask::FULL {
                    known.sparse.insert(pos, occupied);
                }
            }
        }
        Ok(known)
    }

    /// Use verified coordinates and activity even in a compound filter.
    /// Return the definite hits and the slots that still need payloads.
    pub(super) fn narrow(
        &self,
        region: Region,
        occupied: Mask,
        pending: Mask,
        query: &Query,
        capture: &mut Option<&index::Capture<'_>>,
    ) -> Option<Narrowed> {
        if !self.known.positions.contains(&region) {
            return None;
        }
        let unchecked = self
            .known
            .exceptions
            .get(&region)
            .map_or_else(Mask::default, |mask| pending.intersect(*mask));
        let checked = pending.intersect(unchecked.inverted());
        if checked.is_empty() {
            return None;
        }
        let expr = &query.expr;
        // Desktop captures need complete columns. For mixed predicates
        // pruning on activity could leave gaps in status or counts.
        let activity = if self.cache_only || capture.is_none() {
            self.known.activity.get(region)
        } else {
            None
        };
        if self.cache_only && (!query.needs.activity || activity.is_some()) {
            let hits = match capture {
                Some(index) => {
                    debug_assert_eq!(pending, occupied);
                    if !unchecked.is_empty() {
                        // Capture::rows supplies the checked slots. The scan
                        // fills in the rest before evaluating the full column.
                        return Some(Narrowed {
                            hits: Mask::default(),
                            rest: unchecked,
                            activity,
                        });
                    }
                    index.add_aligned(region, occupied, activity)
                }
                None => index::aligned(region, occupied, checked, expr, activity),
            };
            return Some(Narrowed {
                hits,
                rest: unchecked,
                activity: None,
            });
        }
        if !query.needs.stored_axes && activity.is_none() {
            return None;
        }
        let (hits, rest) = expr.verified_positions(region, occupied, checked, activity.as_deref());
        if rest == checked {
            return None;
        }
        // A later query can widen the area. Do not publish an activity
        // or status column with values missing outside this selection.
        if let Some(batch) = capture.take() {
            batch.discard();
        }
        Some(Narrowed {
            hits,
            rest: rest.union(unchecked),
            activity: None,
        })
    }

    pub(super) fn remember(
        &self,
        pos: Region,
        occupied: &Mask,
        exceptions: &Mask,
        activity: Option<&index::Row>,
    ) {
        if exceptions == occupied || self.last.is_some_and(|last| pos > last) {
            return;
        }
        // A layout learned by earlier builds or a coordinate-only query
        // can still lack activity. Pack outside the lock on the scan worker.
        let packed = activity.and_then(activity::pack);
        let known = self.known.positions.contains(&pos);
        if packed.is_none() && known {
            return;
        }
        let mut pending = self.learned.lock().unwrap_or_else(|e| e.into_inner());
        if pending.rows.len() >= MAX_ROWS {
            return;
        }
        let packed = packed.filter(|data| {
            self.known
                .activity
                .reserve(&mut pending.activity_bytes, data)
        });
        if packed.is_none() && known {
            return;
        }
        pending.rows.push(Learned {
            pos,
            exceptions: (!exceptions.is_empty()).then(|| Box::new(*exceptions)),
            activity: packed,
        });
    }

    /// Only called after the whole query and the final revision check succeed.
    /// No SQLite connection or write lock is held while decoding terrain.
    pub(super) fn save(mut self, world: &World) -> anyhow::Result<()> {
        let pending = std::mem::take(self.learned.get_mut().unwrap_or_else(|e| e.into_inner()));
        // File metadata lookups must not hold the tile cache's write lock.
        let prepared = pending
            .rows
            .into_iter()
            .filter_map(|row| self.token(world, row.pos).map(|token| (row, token)))
            .collect::<Vec<_>>();
        if prepared.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(self.db.parent().unwrap())?;
        let mut conn = Connection::open(&self.db)?;
        conn.busy_timeout(Duration::ZERO)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        schema(&tx)?;
        {
            let mut insert = tx.prepare(INSERT)?;
            let mut fill = tx.prepare(
                "UPDATE coordinate_checks SET activity=?1 WHERE world=?2 AND x=?3 AND z=?4 AND token=?5"
            )?;
            for (row, base) in prepared {
                let pos = row.pos;
                let token = encode(&base, row.exceptions.as_deref());
                let activity = row.activity.map(|data| activity::bind(&token, &data));
                if self.known.positions.contains(&pos) {
                    // Avoid aging out unrelated regions on a column upgrade.
                    fill.execute(params![
                        activity,
                        self.layout.key,
                        pos.0,
                        pos.1,
                        token.as_ref()
                    ])?;
                } else {
                    insert.execute(params![
                        self.layout.key,
                        pos.0,
                        pos.1,
                        token.as_ref(),
                        slots(&world.regions[&pos]),
                        activity
                    ])?;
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
