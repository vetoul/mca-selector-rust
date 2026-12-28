//! Remember which occupied slots agree with their stored xPos and zPos.
//! Map renders and full scans share activity, generation stages and data versions.
//! Re-evaluate the current expression every time. Cache misses cost a scan.
use super::{
    Expr, Fields, Mask, Needs, Phase, Query, Test,
    columns::{Decoded, Kind, Packed, Store},
    index,
};
use crate::{
    selection::Region,
    tiles::cache_prefix,
    world::{Layers, Revision, World, WorldFiles},
};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

#[path = "query_totals.rs"]
mod totals;
pub(crate) use totals::Totals;

const MAX_ROWS: usize = 65_536;

// Only indexed stages can use the shared codes. Literal custom names
// require the original tag, including its spelling and namespace.
// Other predicates can still benefit from partial decisions.
fn cache_only(expr: &Expr) -> bool {
    match expr {
        Expr::Test(Phase::Position, _) | Expr::Test(Phase::Metadata, Test::Stages(_)) => true,
        Expr::Test(Phase::Metadata, Test::Number(name, ..)) => {
            matches!(
                name.as_str(),
                "xpos"
                    | "zpos"
                    | "ypos"
                    | "inhabitedtime"
                    | "lastupdate"
                    | "dataversion"
                    | "lightpopulated"
            )
        }
        Expr::Not(a) => cache_only(a),
        Expr::And(a, b) | Expr::Or(a, b) => cache_only(a) && cache_only(b),
        _ => false,
    }
}

const CREATE: &str = "CREATE TABLE IF NOT EXISTS coordinate_checks(
    id INTEGER PRIMARY KEY, world TEXT NOT NULL, x INTEGER NOT NULL,
    z INTEGER NOT NULL, token BLOB NOT NULL, slots BLOB, activity BLOB, status BLOB,
    data_version BLOB, last_update BLOB, light BLOB, y_pos BLOB, UNIQUE(world,x,z)
) STRICT;";
const INSERT: &str =
    "INSERT OR REPLACE INTO coordinate_checks(world,x,z,token,slots,activity,status,data_version,last_update,light,y_pos)
    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)";

fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(CREATE)?;
    if db
        .prepare("SELECT slots FROM coordinate_checks LIMIT 0")
        .is_err()
    {
        db.prepare("SELECT id,world,x,z,token FROM coordinate_checks LIMIT 0")?;
        db.execute_batch("ALTER TABLE coordinate_checks ADD COLUMN slots BLOB")?;
    }
    for name in [
        "activity",
        "status",
        "data_version",
        "last_update",
        "light",
        "y_pos",
    ] {
        if db
            .prepare(&format!("SELECT {name} FROM coordinate_checks LIMIT 0"))
            .is_err()
        {
            db.execute_batch(&format!(
                "ALTER TABLE coordinate_checks ADD COLUMN {name} BLOB"
            ))?;
        }
    }
    // Let SQLite answer coordinate searches without fetching the much
    // larger metadata rows. Older profiles acquire slots above before
    // the index is created on their next write.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS coordinate_layout ON coordinate_checks(world,x,z,token,slots)",
    )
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
            .prepare_cached("SELECT token FROM coordinate_checks WHERE world=?1 AND x=?2 AND z=?3 AND activity IS NOT NULL AND status IS NOT NULL AND data_version IS NOT NULL AND last_update IS NOT NULL AND light IS NOT NULL AND y_pos IS NOT NULL")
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
            columns: Decoded::all(),
            pos,
            token,
            occupied: mask,
            remaining: mask,
            exceptions: Mask::default(),
        })
    }

    /// Optional filter metadata shares the tile commit, but an invalid
    /// metadata table must not prevent storage of a good image.
    pub(crate) fn save_tile(
        &self,
        tx: &mut rusqlite::Transaction<'_>,
        row: TileRow,
    ) -> rusqlite::Result<()> {
        let point = tx.savepoint()?;
        let columns = row.columns;
        point.prepare_cached(INSERT)?.execute(params![
            self.key,
            row.pos.0,
            row.pos.1,
            row.token,
            slots(&row.occupied),
            columns.activity,
            columns.status,
            columns.data_version,
            columns.last_update,
            columns.light,
            columns.y_pos
        ])?;
        trim(&point)?;
        point.commit()
    }
}

pub(crate) struct TileRow {
    columns: super::columns::Columns<Vec<u8>>,
    pos: Region,
    token: Vec<u8>,
    occupied: Mask,
}

pub(crate) struct TileCheck {
    columns: Decoded,
    pos: Region,
    token: [u8; 32],
    occupied: Mask,
    remaining: Mask,
    exceptions: Mask,
}

impl TileCheck {
    /// Compress and bind the columns in parallel, before taking the SQLite
    /// writer. Only complete, verifiable scans can seed future searches.
    pub(crate) fn finish(self) -> Option<TileRow> {
        if !self.remaining.is_empty() || self.exceptions == self.occupied {
            return None;
        }
        let token = encode(
            &self.token,
            (!self.exceptions.is_empty()).then_some(&self.exceptions),
        );
        Some(TileRow {
            columns: self.columns.pack().bind(&token),
            pos: self.pos,
            token: token.into_owned(),
            occupied: self.occupied,
        })
    }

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
            self.columns.record(i, &fields);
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
    columns: Store,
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
    columns: Packed,
}

#[derive(Default)]
struct Pending {
    rows: Vec<Learned>,
    column_bytes: usize,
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
    // Verified slots still undecided until we read the timestamp header.
    // This never includes a misplaced, external or otherwise unchecked slot.
    pub(super) header_pending: Mask,
    // Seed a desktop column or combine the verified fields with timestamps.
    pub(super) columns: Decoded,
}

impl Checks {
    fn prepare(
        base: &Path,
        root: &Path,
        layers: &Layers,
        revision: &Revision,
        cache_only: bool,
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
            cache_only,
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
            cache_only(&query.expr),
            parent,
        )?;
        checks.known = checks
            .read(
                &world.revision,
                Some(&world.regions),
                &query.needs,
                None,
                None,
            )
            .unwrap_or_default();
        Some(checks)
    }

    /// Only CSV queries may derive header occupancy from a previous scan.
    /// Edits and ordinary world opens always read the actual region headers.
    pub(super) fn for_csv(files: &WorldFiles, query: &Query) -> Option<Self> {
        let mut checks = Self::prepare(
            &files.base,
            &files.root,
            &files.layers,
            &files.revision,
            cache_only(&query.expr),
            &cache_root()?,
        )?;
        checks.known = checks
            .read(&files.revision, None, &query.needs, None, None)
            .unwrap_or_default();
        Some(checks)
    }

    pub(super) fn occupancy(&self, pos: Region) -> Option<Mask> {
        self.known.occupancy(pos)
    }

    // New proofs collect all shared fields while the chunks are already decoded.
    // For a known layout we load and repair only the requested columns.
    pub(super) fn collect_columns(&self, pos: Region, needs: &Needs) -> Decoded {
        if self.last.is_some_and(|last| pos > last) {
            Decoded::default()
        } else if self.known.positions.contains(&pos) {
            self.known.columns.missing(pos, needs)
        } else {
            Decoded::all()
        }
    }

    pub(super) fn reused_headers(&self) -> usize {
        self.known.positions.len()
    }

    // Recompute the complete lookup token from the current inventory.
    fn token(&self, world: &World, pos: Region) -> Option<[u8; 32]> {
        let stamp = world.revision.terrain_stamp(pos)?;
        if !stamp.current(&self.layout.region) {
            return None;
        }
        let occupied = world.regions.get(&pos)?;
        Some(self.layout.token(pos, occupied, &stamp.key()))
    }

    fn read(
        &self,
        revision: &Revision,
        indexed: Option<&BTreeMap<Region, Mask>>,
        needs: &Needs,
        selection: Option<&super::Selection>,
        progress: Option<&super::Progress>,
    ) -> rusqlite::Result<Verified> {
        use rusqlite::types::ValueRef;
        let conn = Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::ZERO)?;
        // Select only requested blobs. Older read-only databases may
        // have any subset of the optional columns.
        let column = |name: &'static str, requested: bool| {
            if requested
                && conn
                    .prepare(&format!("SELECT {name} FROM coordinate_checks LIMIT 0"))
                    .is_ok()
            {
                name
            } else {
                "NULL"
            }
        };
        let sql = format!(
            "SELECT x,z,token,{},{},{},{},{},{},{} FROM coordinate_checks WHERE world=?1",
            column("slots", indexed.is_none()),
            column("activity", needs.activity),
            column("status", needs.status),
            column("data_version", needs.data_version),
            column("last_update", needs.last_update),
            column("light", needs.light),
            column("y_pos", needs.y_pos),
        );
        let mut known = Verified::default();
        let mut candidates = Vec::new();
        let mut collect = |mut rows: rusqlite::Rows<'_>| -> rusqlite::Result<()> {
            while let Some(row) = rows.next()? {
                if progress.is_some_and(super::Progress::cancelled) {
                    break;
                }
                let pos = Region(row.get(0)?, row.get(1)?);
                if selection.is_some_and(|s| s.mask(pos).is_empty()) {
                    continue;
                }
                let Some(stamp) = revision.terrain_stamp(pos) else {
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
                let expected = self.layout.token(pos, &occupied, &stamp.key());
                if let ValueRef::Blob(token) = row.get_ref(2)?
                    && let Some(exceptions) = verify(&expected, &occupied, token)
                {
                    for (index, kind) in [
                        (4, Kind::Activity),
                        (5, Kind::Status),
                        (6, Kind::DataVersion),
                        (7, Kind::LastUpdate),
                        (8, Kind::Light),
                        (9, Kind::YPosition),
                    ] {
                        if let ValueRef::Blob(blob) = row.get_ref(index)? {
                            known.columns.insert(pos, kind, token, blob);
                        }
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
                    if cfg!(windows) {
                        candidates.push(stamp);
                    }
                }
            }
            Ok(())
        };
        // On a large save, a small selection should not page every cached
        // column into SQLite. Seek on the unique (world, x, z) index instead.
        if let Some(selected) = selection.filter(|s| {
            !s.inverted
                && s.regions.len() <= MAX_ROWS
                && indexed.is_some_and(|all| s.regions.len() < all.len() / 4)
        }) {
            let mut query = conn.prepare(&format!("{sql} AND x=?2 AND z=?3 LIMIT 2"))?;
            for &Region(x, z) in selected.regions.keys() {
                if progress.is_some_and(super::Progress::cancelled) {
                    break;
                }
                collect(query.query(params![self.layout.key, x, z])?)?;
            }
        } else {
            let mut query = conn.prepare(&format!("{sql} LIMIT ?2"))?;
            collect(query.query(params![self.layout.key, MAX_ROWS as i64])?)?;
        }
        // End the SQLite read before checking the files. Only matching
        // directory entries need an NTFS lookup. Discard every part of
        // a stale row, including the activity used directly by sums.
        drop(conn);
        let stale: Vec<_> = candidates
            .into_par_iter()
            .with_min_len(32)
            .filter_map(|stamp| {
                (progress.is_some_and(super::Progress::cancelled)
                    || !stamp.current(&self.layout.region))
                .then_some(stamp.region)
            })
            .collect();
        for pos in stale {
            known.positions.remove(&pos);
            known.sparse.remove(&pos);
            known.exceptions.remove(&pos);
            known.columns.remove(pos);
        }
        Ok(known)
    }

    /// Use verified coordinates and metadata even in a compound filter.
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
        // Partial pruning cannot seed a complete desktop column. Fall
        // back to the full scan if this job needs other data for its index.
        let columns = if self.cache_only || capture.is_none() {
            self.known.columns.get(region)
        } else {
            Decoded::default()
        };
        if self.cache_only && columns.complete(&query.needs) {
            let hits = match capture {
                Some(index) => {
                    debug_assert_eq!(pending, occupied);
                    if !unchecked.is_empty() {
                        // Capture::rows supplies the checked slots. The scan
                        // fills in the rest before evaluating the full column.
                        return Some(Narrowed {
                            hits: Mask::default(),
                            rest: unchecked,
                            header_pending: Mask::default(),
                            columns,
                        });
                    }
                    index.add_aligned(region, occupied, columns)
                }
                None => index::aligned(region, occupied, checked, expr, columns),
            };
            return Some(Narrowed {
                hits,
                rest: unchecked,
                header_pending: Mask::default(),
                columns: Decoded::default(),
            });
        }
        if !query.needs.stored_axes && columns.is_empty() {
            return None;
        }
        let (hits, rest) = expr.verified_positions(region, occupied, checked, &columns, None);
        let use_header = query.needs.timestamps && capture.is_none() && !rest.is_empty();
        if rest == checked && !use_header {
            return None;
        }
        // A later query can widen the area. Never publish a column
        // with values missing outside this selection.
        if let Some(batch) = capture.take() {
            batch.discard();
        }
        Some(Narrowed {
            hits,
            rest: rest.union(unchecked),
            header_pending: if use_header { rest } else { Mask::default() },
            columns: if use_header {
                columns
            } else {
                Decoded::default()
            },
        })
    }

    pub(super) fn remember(
        &self,
        pos: Region,
        occupied: &Mask,
        exceptions: &Mask,
        columns: Decoded,
    ) {
        if exceptions == occupied || self.last.is_some_and(|last| pos > last) {
            return;
        }
        // Pack on the worker before acquiring the shared queue lock.
        let known = self.known.positions.contains(&pos);
        if known && columns.is_empty() {
            return;
        }
        let mut packed = columns.pack();
        let mut pending = self.learned.lock().unwrap_or_else(|e| e.into_inner());
        if pending.rows.len() >= MAX_ROWS {
            return;
        }
        self.known
            .columns
            .reserve(&mut pending.column_bytes, &mut packed);
        if known && packed.is_empty() {
            return;
        }
        pending.rows.push(Learned {
            pos,
            exceptions: (!exceptions.is_empty()).then(|| Box::new(*exceptions)),
            columns: packed,
        });
    }

    /// Only called after the whole query and the final revision check succeed.
    /// No SQLite connection or write lock is held while decoding terrain.
    pub(super) fn save(mut self, world: &World) -> anyhow::Result<()> {
        let mut pending = std::mem::take(self.learned.get_mut().unwrap_or_else(|e| e.into_inner()));
        // Store each batch in the same order as metadata scans through
        // the (world,x,z) index, independent of worker completion order.
        pending.rows.sort_unstable_by_key(|row| row.pos);
        // File metadata lookups must not hold the tile cache's write lock.
        let prepared = pending
            .rows
            .into_par_iter()
            .with_min_len(32)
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
                "UPDATE coordinate_checks SET activity=coalesce(?1,activity), status=coalesce(?2,status),
                 data_version=coalesce(?3,data_version), last_update=coalesce(?4,last_update),
                 light=coalesce(?5,light), y_pos=coalesce(?6,y_pos) WHERE world=?7 AND x=?8 AND z=?9 AND token=?10"
            )?;
            for (row, base) in prepared {
                let pos = row.pos;
                let token = encode(&base, row.exceptions.as_deref());
                let columns = row.columns.bind(&token);
                if self.known.positions.contains(&pos) {
                    // Avoid aging out unrelated regions on a column upgrade.
                    fill.execute(params![
                        columns.activity,
                        columns.status,
                        columns.data_version,
                        columns.last_update,
                        columns.light,
                        columns.y_pos,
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
                        columns.activity,
                        columns.status,
                        columns.data_version,
                        columns.last_update,
                        columns.light,
                        columns.y_pos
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

#[cfg(all(test, windows))]
#[test]
fn stale_inventory_cannot_supply_occupancy_exceptions_or_totals() -> anyhow::Result<()> {
    use crate::region::{Writer, encode};
    use fastnbt::nbt;
    use std::fs;

    let temp = tempfile::tempdir()?;
    let root = temp.path().join("world");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    for x in -48..48 {
        let mut writer = Writer::create(&dir.join(Region(x, 0).name()))?;
        let data = encode(&fastnbt::to_bytes(&nbt!({
            "DataVersion":3465, "xPos":32*x, "zPos":0, "InhabitedTime":15i64, "Status":"full"
        }))?)?;
        writer.push(0, 7, &data)?;
        // A second record with the same coordinates is an exception.
        writer.push(1, 7, &data)?;
        writer.finish()?;
    }
    let changed = Region(-4, 0);
    let other = temp.path().join("alias.mca");
    fs::hard_link(dir.join(changed.name()), &other)?;
    let world = World::open(&root)?;
    let query = Query::parse("InhabitedTime > 0 AND DataVersion = 3465 AND Status = full")?;
    query.run_inner(&world, None, true, None, None, Some(temp.path()))?;
    let checks = Checks::open(&world, &query, temp.path()).unwrap();
    let read = || checks.read(&world.revision, None, &query.needs, None, None);
    let before = read()?;
    assert_eq!(before.positions.len(), 96);
    assert!(before.sparse.contains_key(&changed));
    assert!(before.exceptions[&changed].contains(1));
    assert_eq!(before.columns.activity(changed).unwrap()[0], 15);

    // Keep the original inventory so the database key still matches.
    // Only the per-file check can see a write through this other link.
    fs::write(other, [0; 8192])?;
    let after = read()?;
    assert_eq!(after.positions.len(), 95);
    assert!(after.occupancy(changed).is_none());
    assert!(!after.sparse.contains_key(&changed));
    assert!(!after.exceptions.contains_key(&changed));
    assert!(after.columns.get(changed).is_empty());
    assert_eq!(after.columns.activity(Region(-3, 0)).unwrap()[0], 15);
    Ok(())
}
