pub use crate::map_export::{
    PngBounds, PngExport, PngScale, export_image, export_tracked, export_with_overlay,
};
#[path = "cache_clear.rs"]
mod cache_clear;
#[path = "cache_queue.rs"]
mod cache_queue;
#[path = "tile_damage.rs"]
mod damage;
#[path = "preview_rows.rs"]
mod preview_rows;
#[path = "preview_terrain.rs"]
mod preview_terrain;
use crate::overlay::Overlay;
use crate::query::{
    Progress,
    coordinates::{Layout, TileCheck},
};
use crate::region::Reader;
use crate::selection::{Mask, Region, Selection};
use crate::world::World;
use crate::write_progress::WriteProgress;
use anyhow::{Result, ensure};
pub(crate) use cache_queue::{RegionQueue, for_each_region};
pub use conic_worldmap::VerticalView;
use conic_worldmap::{
    RenderOptions, RenderRequest, WorldError, render_prepared, render_streamed_recording,
};
pub use damage::Unreadable;
pub use preview_rows::{PreviewRows, PreviewSession};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub view: VerticalView,
    pub shading: bool,
    pub water: bool,
    pub altitude: bool,
}
impl Default for Display {
    fn default() -> Self {
        Self {
            view: VerticalView::Surface,
            shading: true,
            water: true,
            altitude: true,
        }
    }
}

use rusqlite::{Connection, params};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const WIDTH: usize = 512;
const BYTES: usize = WIDTH * WIDTH * 4;

pub fn cache_path() -> Result<PathBuf> {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("MCA Selector");
    fs::create_dir_all(&path)?;
    Ok(path.join("tiles.sqlite"))
}

/// Shared by every cached view and the stored-coordinate checks. Keep
/// the dimension prefix stable so Clear evicts older variants too.
pub(crate) fn cache_prefix(root: &Path, region: &Path) -> Result<String> {
    if region == root.join("region") {
        Ok(format!("v4:{}:", root.canonicalize()?.display()))
    } else {
        Ok(format!("v4-region:{}:", region.canonicalize()?.display()))
    }
}

/// A connection belongs to a worker. Only the persistent SQLite cache is shared.
pub struct Tiles {
    db: Connection,
    layout: Option<Layout>,
    layers: crate::world::Layers,
    prefix: String,
    key: String,
    display: Display,
    // Only populated by batch jobs. Interactive callers own their pixels.
    scratch: Vec<u8>,
}

pub(crate) use crate::world::fingerprint;

pub(crate) fn matches_stamp(
    saved: &str,
    current: &str,
    region_path: &Path,
    r: Region,
) -> Result<bool> {
    let mut parts = saved.split('|');
    if parts.next() != Some(current) {
        return Ok(false);
    }
    for part in parts {
        let Some((slot, stamp)) = part.split_once('=') else {
            return Ok(false);
        };
        let Ok(i) = slot.parse::<usize>() else {
            return Ok(false);
        };
        if i >= 1024 {
            return Ok(false);
        }
        let (x, z) = r.chunk(i);
        if fingerprint(&region_path.with_file_name(format!("c.{x}.{z}.mcc")))? != stamp {
            return Ok(false);
        }
    }
    Ok(true)
}

pub struct Rendered {
    pub pixels: Vec<u8>,
    pub values: Option<Box<[i64; 1024]>>,
}

struct Preview<'a> {
    unreadable: Unreadable,
    session: &'a PreviewSession,
    stamp: Option<String>,
    recording: Option<preview_terrain::Recording>,
}

impl Tiles {
    pub fn open(root: &Path, db: &Path, display: Display) -> Result<Self> {
        Self::open_layers(root, crate::world::Layers::standard(root), db, display)
    }
    pub fn open_world(world: &World, db: &Path, display: Display) -> Result<Self> {
        Self::open_layers(&world.root, world.layers.clone(), db, display)
    }
    fn open_layers(
        root: &Path,
        layers: crate::world::Layers,
        db: &Path,
        display: Display,
    ) -> Result<Self> {
        let db = Connection::open(db)?;
        // Several renderers can arrive here in the first frame, even from
        // separate windows. SQLite may skip its busy handler when upgrading
        // the journal lock. Retry only this idempotent initialization.
        let started = Instant::now();
        let timeout = Duration::from_secs(4);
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
                        Some(
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                    ) && started.elapsed() < timeout =>
                {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(64));
                }
                Err(err) => return Err(err.into()),
            }
        }
        db.busy_timeout(timeout)?;
        let prefix = cache_prefix(root, &layers.region)?;
        // grid9 includes heights outside 0–255 in wrapped 1.18 section palettes.
        let key = format!("{prefix}grid9:{display:?}");
        Ok(Self {
            layout: Layout::for_tiles(&layers.region, &prefix, &db),
            db,
            layers,
            key,
            prefix,
            display,
            scratch: Vec::new(),
        })
    }
    /// Budget at most four parallel decoders and reuse one connection per worker.
    pub fn warm(
        world: &World,
        db: &Path,
        display: Display,
        selection: &Selection,
    ) -> Result<usize> {
        Self::warm_tracked(world, db, display, selection, &WriteProgress::default())
    }

    /// Each tile has its own cache transaction. Stopping a warm-up leaves
    /// completed entries intact for the next visit.
    pub fn warm_tracked(
        world: &World,
        db: &Path,
        display: Display,
        selection: &Selection,
        progress: &WriteProgress,
    ) -> Result<usize> {
        let _active = progress.begin()?;
        let regions = world
            .regions
            .keys()
            .copied()
            .filter(|&pos| !selection.mask(pos).is_empty())
            .collect::<Vec<_>>();
        progress.layer("cache", regions.len())?;
        if regions.is_empty() {
            progress.publishing()?;
            return Ok(0);
        }
        // Establish WAL before multiple workers connect to a fresh database.
        let mut first = Self::open_world(world, db, display)?;
        let writes = Mutex::new(());
        let render = |cache: &mut Self, region| -> Result<()> {
            cache.load_batch(region, 1, progress, &writes)?;
            progress.prepared();
            Ok(())
        };
        if regions.len() == 1 || rayon::current_num_threads() == 1 {
            for &region in &regions {
                render(&mut first, region)?;
            }
        } else {
            for_each_region(&regions, || Self::open_world(world, db, display), render)?;
        }
        progress.publishing()?;
        Ok(regions.len())
    }

    pub fn render(&self, r: Region, overlay: Option<Overlay>) -> Result<Rendered> {
        self.render_at(r, overlay, 1)
    }
    /// Render directly at a power-of-two stride in blocks per output pixel.
    /// PNG exports choose a stride independent of the current viewport.
    pub fn render_at(
        &self,
        r: Region,
        overlay: Option<Overlay>,
        stride: usize,
    ) -> Result<Rendered> {
        self.compose(r, overlay, stride, None)
    }
    /// Only for the interactive viewer. A partial image never goes to SQLite,
    /// exports or the strict tile APIs. Keep overlay scripts off unreadable slots.
    pub fn preview_at(
        &self,
        r: Region,
        overlay: Option<Overlay>,
        stride: usize,
    ) -> Result<(Rendered, Option<Box<Unreadable>>)> {
        self.preview_tracked(r, overlay, stride, &PreviewSession::default())
    }
    /// Poll a shared view token while reading both terrain and overlay chunks.
    /// Discard the result if another view has replaced this one.
    pub fn preview_tracked(
        &self,
        r: Region,
        overlay: Option<Overlay>,
        stride: usize,
        session: &PreviewSession,
    ) -> Result<(Rendered, Option<Box<Unreadable>>)> {
        let progress = &session.progress;
        ensure!(!progress.cancelled(), "Preview cancelled");
        let mut preview = Preview {
            unreadable: Unreadable::default(),
            session,
            stamp: None,
            recording: None,
        };
        let mut rendered = self.compose(r, overlay, stride, Some(&mut preview))?;
        ensure!(!progress.cancelled(), "Preview cancelled");
        let unreadable = preview.unreadable;
        let damage = (!unreadable.slots.is_empty()).then(|| {
            unreadable.mark(&mut rendered.pixels, stride);
            Box::new(unreadable)
        });
        Ok((rendered, damage))
    }

    fn compose(
        &self,
        r: Region,
        overlay: Option<Overlay>,
        stride: usize,
        mut preview: Option<&mut Preview<'_>>,
    ) -> Result<Rendered> {
        let progress = preview.as_ref().map(|p| &p.session.progress);
        let mut pixels =
            self.tile_at(r, stride, preview.as_deref_mut(), None, Vec::new(), || {
                progress.is_some_and(Progress::cancelled)
            })?;
        let values = if let Some(overlay) = overlay {
            let allowed = preview
                .as_ref()
                .filter(|p| !p.unreadable.slots.is_empty())
                .map(|p| p.unreadable.slots.inverted());
            let scope = crate::overlay::Scope {
                chunks: allowed.as_ref(),
                preview: preview.is_some(),
                progress,
                ..Default::default()
            };
            let read = || overlay.read_scoped(&self.layers, r, scope);
            let values = if let Some(p) = preview.as_mut()
                && let Some(stamp) = p.stamp.take()
                && !overlay.uses_custom_data()
            {
                p.session
                    .rows
                    .read(r, overlay.metric, &self.prefix, stamp, read)?
            } else {
                read()?
            };
            let tile = crate::overlay::Tile {
                layers: &self.layers,
                region: r,
                scope,
                preview: preview.is_some(),
            };
            overlay.paint_at(&mut pixels, &values, stride, Some(tile))?;
            Some(values)
        } else {
            None
        };
        Ok(Rendered { pixels, values })
    }
    fn load_batch(
        &mut self,
        r: Region,
        stride: usize,
        progress: &WriteProgress,
        writes: &Mutex<()>,
    ) -> Result<()> {
        progress.check()?;
        let pixels = std::mem::take(&mut self.scratch);
        self.scratch = self.tile_at(r, stride, None, Some(writes), pixels, || {
            progress.cancelled()
        })?;
        progress.check()
    }

    /// Export needs only the selected overlays. In particular, never
    /// evaluate a user script on an unselected chunk just to crop it out.
    pub(crate) fn export_tile(
        &mut self,
        r: Region,
        mask: &crate::selection::Mask,
        scale: PngScale,
        overlay: Option<&Overlay>,
        progress: &WriteProgress,
        writes: &Mutex<()>,
    ) -> Result<&[u8]> {
        self.load_batch(r, scale.blocks(), progress, writes)?;
        if let Some(overlay) = overlay {
            let samples = overlay.export_samples(mask, scale.blocks());
            let scope = crate::overlay::Scope {
                chunks: Some(&samples),
                output: Some(progress),
                ..Default::default()
            };
            let values = overlay.read_scoped(&self.layers, r, scope)?;
            let tile = crate::overlay::Tile {
                layers: &self.layers,
                region: r,
                scope,
                preview: false,
            };
            overlay.paint_selection(&mut self.scratch, &values, mask, tile, scale.blocks())?;
        }
        Ok(&self.scratch)
    }

    pub fn tile(&self, r: Region) -> Result<Vec<u8>> {
        self.tile_at(r, 1, None, None, Vec::new(), || false)
    }
    fn tile_at(
        &self,
        r: Region,
        stride: usize,
        mut preview: Option<&mut Preview<'_>>,
        writes: Option<&Mutex<()>>,
        mut buffer: Vec<u8>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<u8>> {
        ensure!(
            stride.is_power_of_two() && stride <= 16,
            "invalid preview stride"
        );
        let bytes = BYTES / stride / stride;
        let variant;
        let key = if stride == 1 {
            &self.key
        } else {
            variant = format!("{}:stride={stride}", self.key);
            &variant
        };
        let path = self.layers.region.join(r.name());
        let stamp = fingerprint(&path)?;
        // Keep small distant views in a separate FIFO. A scan over a
        // multi-million chunk world must not evict the detail cache.
        let coarse = stride >= 8;
        let lookup = if coarse {
            "SELECT stamp,data FROM previews WHERE world=?1 AND x=?2 AND z=?3"
        } else {
            "SELECT stamp,data FROM tiles WHERE world=?1 AND x=?2 AND z=?3"
        };
        // Borrow the compressed bytes while the SQLite row is live. Release
        // the read transaction before checking external files or rendering.
        let saved = {
            let mut statement = self.db.prepare_cached(lookup)?;
            let mut rows = statement.query(params![key, r.0, r.1])?;
            if let Some(row) = rows.next()?
                && let Ok(saved) = row.get_ref(0)?.as_str()
                && saved.split('|').next() == Some(stamp.as_str())
                && let Ok(data) = row.get_ref(1)?.as_blob()
            {
                buffer.resize(bytes, 0);
                match lz4_flex::block::decompress_into(data, &mut buffer) {
                    Ok(n) if n == bytes => Some(saved.to_owned()),
                    _ => None,
                }
            } else {
                None
            }
        };
        if let Some(saved) = saved
            // If a previously cached external payload disappeared, reread the
            // region so the preview can identify its slot. Exports stay strict.
            && matches_stamp(&saved, &stamp, &path, r).unwrap_or(false)
        {
            if let Some(p) = preview {
                p.stamp = Some(saved);
            }
            return Ok(buffer);
        }
        // A miss renders into a new image. Don't keep the previous tile
        // alive, including any partially decoded bytes from a bad cache row.
        drop(buffer);
        let mut stamp = stamp;
        let slot = preview
            .as_ref()
            .filter(|_| !coarse)
            .and_then(|p| p.session.rows.terrain.slot(r));
        let mut check = None;
        let (hit, estimate) = slot
            .as_ref()
            .map(|s| s.lookup(&self.prefix, &stamp))
            .unwrap_or_default();
        let pixels = if let Some(hit) = hit {
            // No NBT is read on a hit, so never issue a coordinate check.
            let mut levels = render_prepared(
                &region_request(r),
                &self.display.options(),
                self.display.view,
                &[stride],
                hit.chunks.iter().take_while(|_| !cancelled()),
            )?;
            ensure!(!cancelled(), "Preview cancelled");
            levels.remove(0).pixels
        } else {
            let reader = Reader::open(&self.layers.region, r)?;
            if slot.is_some()
                && let Some(p) = preview.as_mut()
            {
                p.recording = p.session.rows.terrain.begin(
                    &self.prefix,
                    &stamp,
                    reader.mask.len() as usize,
                    estimate,
                );
            }
            check = self
                .layout
                .as_ref()
                .and_then(|layout| layout.begin(&self.db, r, reader.mask, &stamp));
            render_levels_inner(
                reader,
                &mut check,
                self.display,
                &mut stamp,
                &[stride],
                preview.as_deref_mut(),
                &cancelled,
            )?
            .remove(0)
        };
        ensure!(
            matches_stamp(&stamp, &fingerprint(&path)?, &path, r)?,
            "region changed while rendering"
        );
        if let Some(p) = preview {
            if !p.unreadable.slots.is_empty() {
                return Ok(pixels);
            }
            // External chunks have independent revisions. Keep them on the
            // full reader path, including when an external file disappears.
            if let (Some(slot), Some(terrain)) = (slot, p.recording.take())
                && !stamp.contains('|')
                && !p.session.progress.cancelled()
            {
                slot.publish(terrain);
            }
            p.stamp = Some(stamp.clone());
        }
        let packed = lz4_flex::block::compress(&pixels);
        // SQLite has one WAL writer. A batch shares this lock so sibling
        // connections wake on release instead of sleeping in SQLite's
        // busy handler. Keep decoding, compression and cache hits parallel.
        let _writer = writes.map(|lock| lock.lock().unwrap_or_else(|err| err.into_inner()));
        if writes.is_some() {
            ensure!(!cancelled(), "Export cancelled");
        }
        if let (Some(layout), Some(check)) = (&self.layout, check) {
            let _ = layout.save_tile(&self.db, check);
        }
        if coarse {
            // The insertion trigger expires old row IDs with one index
            // range scan. Replacing a key gives the new data a fresh ID.
            self.db
                .prepare_cached(
                    "INSERT OR REPLACE INTO previews(world,x,z,stamp,data) VALUES(?,?,?,?,?)",
                )?
                .execute(params![key, r.0, r.1, stamp, packed])?;
            return Ok(pixels);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
        self.db.execute(
            "INSERT OR REPLACE INTO tiles(world,x,z,stamp,saved,data) VALUES(?,?,?,?,?,?)",
            params![key, r.0, r.1, stamp, now, packed],
        )?;
        // Limit stored tile count independently of the visible texture budget.
        if self
            .db
            .query_row("SELECT count(*) FROM tiles", [], |row| row.get::<_, i64>(0))?
            > 2048
        {
            self.db.execute("DELETE FROM tiles WHERE (world,x,z) IN (SELECT world,x,z FROM tiles ORDER BY saved LIMIT 128)",[])?;
        }
        Ok(pixels)
    }
}

// Region tiles are aligned to 512 blocks. At zoom 32 each pixel samples
// the origin of the even X, even Z chunk in a 2×2 group. Each mask word
// covers two rows of 32 chunks, so only its low half has samples. Finer
// levels (including the full pyramid) need every occupied chunk.
fn sampled_slots(levels: &[usize]) -> Mask {
    if levels == [32] {
        Mask([0x5555_5555; 16])
    } else {
        Mask::FULL
    }
}

pub(crate) fn render_levels(
    region: &Path,
    r: Region,
    display: Display,
    stamp: &mut String,
    levels: &[usize],
) -> Result<Vec<Vec<u8>>> {
    render_levels_inner(
        Reader::open_for_scan(region, r, &sampled_slots(levels), false)?,
        &mut None,
        display,
        stamp,
        levels,
        None,
        || false,
    )
}

fn region_request(r: Region) -> RenderRequest {
    RenderRequest::new(r.0 * 512 + 256, r.1 * 512 + 256, 512, 512)
}

impl Display {
    fn options(self) -> RenderOptions {
        RenderOptions {
            shading: self.shading,
            water: self.shading && self.water,
            altitude_shading: self.altitude,
            columns: false,
        }
    }
}

fn render_levels_inner(
    mut reader: Reader,
    check: &mut Option<TileCheck>,
    display: Display,
    stamp: &mut String,
    levels: &[usize],
    mut preview: Option<&mut Preview<'_>>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Vec<u8>>> {
    let r = reader.pos;
    if reader.mask.is_empty() {
        return Ok(levels
            .iter()
            .map(|&scale| vec![0; BYTES / scale / scale])
            .collect());
    }
    let mut buf = Vec::new();
    let mut recording = preview.as_mut().and_then(|p| p.recording.take());
    // Use the legacy table only when a chunk predates DataVersion.
    // The terrain decoder reads each stored version in the same pass.
    let result = render_streamed_recording(
        0,
        &region_request(r),
        &display.options(),
        display.view,
        levels,
        reader
            .scan_order(sampled_slots(levels))
            .take_while(|_| !cancelled())
            .map(|i| r.chunk(i)),
        |x, z, out| {
            let (_, i) = Region::at(x, z);
            let (method, data) = reader
                .decode_into(i, &mut buf, out)
                .map_err(|err| WorldError::Region(format!("chunk {x},{z}: {err:#}")))?;
            if check.as_mut().is_some_and(|c| !c.accept(i, method, data)) {
                *check = None;
            }
            let len = data.len();
            out.truncate(len);
            if method & 128 != 0 {
                let value = fingerprint(&reader.external(i))
                    .map_err(|err| WorldError::Region(format!("chunk {x},{z}: {err:#}")))?;
                stamp.push_str(&format!("|{i}={value}"));
            }
            Ok(true)
        },
        |x, z, error| {
            let Some(p) = preview.as_deref_mut() else {
                return Err(error);
            };
            p.unreadable.record(r, Region::at(x, z).1, error);
            Ok(())
        },
        |chunk| {
            if let Some(terrain) = &mut recording {
                terrain.push(chunk);
            }
        },
    )?;
    // The streaming renderer can finish normally with a truncated iterator.
    // Reject that partial image before the SQLite write in tile_at.
    ensure!(!cancelled(), "Preview cancelled");
    if let Some(p) = preview {
        p.recording = recording;
    }
    Ok(result.into_iter().map(|level| level.pixels).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn cached_batches_reuse_pixels_across_regions_and_scales() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("world");
        let regions = root.join("region");
        fs::create_dir_all(&regions)?;
        let positions = [Region(-1, 0), Region(0, 1)];
        for (r, index) in positions.into_iter().zip([0, 1023]) {
            let (x, z) = r.chunk(index);
            let mut writer = crate::region::Writer::create(&regions.join(r.name()))?;
            writer.push(index, 1, &crate::fixture::chunk(x, z, true)?)?;
            writer.finish()?;
        }
        let mut tiles = Tiles::open(&root, &tmp.path().join("cache"), Display::default())?;
        let progress = WriteProgress::default();
        let writes = Mutex::new(());
        let mut expected = vec![];
        for scale in PngScale::ALL {
            for r in positions {
                let image = tiles.render_at(r, None, scale.blocks())?;
                expected.push((scale, r, image.pixels));
            }
        }
        assert_ne!(expected[0].2, expected[1].2);
        // Reject a fallback render even if the allocator returns the same address.
        tiles.db.execute_batch(
            "CREATE TRIGGER cold BEFORE INSERT ON tiles BEGIN SELECT RAISE(ABORT,'miss'); END;
             CREATE TRIGGER coarse BEFORE INSERT ON previews BEGIN SELECT RAISE(ABORT,'miss'); END;",
        )?;
        tiles.scratch = vec![0; BYTES];
        let storage = tiles.scratch.as_ptr();
        for (scale, region, expected) in expected.iter().chain(expected.iter().rev()) {
            // A real export can paint an overlay into the worker's buffer.
            tiles.scratch.fill(0x5a);
            let actual =
                tiles.export_tile(*region, &Mask::FULL, *scale, None, &progress, &writes)?;
            assert_eq!(storage, actual.as_ptr());
            assert_eq!(expected.as_slice(), actual);
        }
        Ok(())
    }

    #[test]
    fn stale_or_incomplete_cache_reads_are_repaired_before_reuse() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("world");
        crate::fixture::generate(&root, 1, false)?;
        let mut tiles = Tiles::open(&root, &tmp.path().join("cache"), Display::default())?;
        let r = Region(0, 0);
        let progress = WriteProgress::default();
        let writes = Mutex::new(());
        let stamp = fingerprint(&root.join("region").join(r.name()))?;
        for (stride, table) in [(1, "tiles"), (16, "previews")] {
            let expected = tiles.render_at(r, None, stride)?.pixels;
            let len = expected.len();
            let poison = lz4_flex::block::compress(&vec![99; len]);
            for (saved, bytes) in [
                (stamp.clone(), vec![0xff]),
                (stamp.clone(), lz4_flex::block::compress(&vec![5; len - 1])),
                (stamp.clone(), lz4_flex::block::compress(&vec![6; len + 1])),
                (format!("{stamp}|0=missing"), poison.clone()),
                ("stale".to_string(), poison),
            ] {
                let n = tiles.db.execute(
                    &format!("UPDATE {table} SET stamp=?1,data=?2"),
                    params![saved, bytes],
                )?;
                assert_eq!(n, 1);
                tiles.scratch.fill(17);
                tiles.load_batch(r, stride, &progress, &writes)?;
                assert_eq!(tiles.scratch, expected);
                let (repaired, data): (String, Vec<u8>) =
                    tiles
                        .db
                        .query_row(&format!("SELECT stamp,data FROM {table}"), [], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })?;
                assert_eq!(repaired, stamp);
                assert_eq!(lz4_flex::block::decompress(&data, len)?, expected);
            }
        }
        Ok(())
    }

    #[test]
    fn cancelled_batch_does_not_publish_after_waiting_for_the_writer() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("world");
        crate::fixture::generate(&root, 1, false)?;
        let db = tmp.path().join("tiles.sqlite");
        let first = Tiles::open(&root, &db, Display::default())?;
        let second = Tiles::open(&root, &db, Display::default())?;
        let region = Region(0, 0);
        let writes = Mutex::new(());

        // Simulate cancellation at the moment this worker gets the write
        // slot. No sleeps or assumptions about how often the decoder polls.
        let result = first.tile_at(region, 1, None, Some(&writes), Vec::new(), || {
            matches!(writes.try_lock(), Err(std::sync::TryLockError::WouldBlock))
        });
        assert_eq!(result.unwrap_err().to_string(), "Export cancelled");
        let count = |table: &str| {
            second
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
        };
        assert_eq!(count("tiles")?, 0);
        if first.layout.is_some() {
            assert_eq!(count("coordinate_checks")?, 0);
        }

        let pixels = second.tile_at(region, 1, None, Some(&writes), Vec::new(), || false)?;
        assert_eq!(count("tiles")?, 1);
        let cached = first.tile_at(region, 1, None, Some(&writes), Vec::new(), || {
            assert!(writes.try_lock().is_ok(), "cache hit waited for a writer");
            false
        })?;
        assert_eq!(cached, pixels);
        Ok(())
    }

    #[test]
    fn interrupted_stream_is_neither_cached_nor_reported_as_corrupt() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("world");
        crate::fixture::generate(&root, 1, false)?;
        let tiles = Tiles::open(&root, &tmp.path().join("test.sqlite"), Display::default())?;
        let region = Region(0, 0);
        for (stride, table) in [(16, "previews"), (1, "tiles")] {
            let count = || {
                tiles
                    .db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                        row.get::<_, i64>(0)
                    })
            };
            let checks = || -> Result<i64> {
                if tiles.layout.is_none() {
                    return Ok(0);
                }
                Ok(tiles
                    .db
                    .query_row("SELECT count(*) FROM coordinate_checks", [], |row| {
                        row.get(0)
                    })?)
            };
            let before = checks()?;
            let polls = Cell::new(0);
            let session = PreviewSession::default();
            session
                .rows
                .focus_sources(&[(region, crate::selection::Mask::FULL)]);
            let mut preview = Preview {
                session: &session,
                unreadable: Unreadable::default(),
                stamp: None,
                recording: None,
            };
            // Stop after the first readable chunk and part of the streaming pass.
            let result =
                tiles.tile_at(region, stride, Some(&mut preview), None, Vec::new(), || {
                    polls.set(polls.get() + 1);
                    polls.get() >= 100
                });
            assert_eq!(result.unwrap_err().to_string(), "Preview cancelled");
            assert!(polls.get() < 200);
            assert!(preview.unreadable.slots.is_empty());
            assert!(preview.stamp.is_none());
            let stamp = fingerprint(&root.join("region").join(region.name()))?;
            let slot = session.rows.terrain.slot(region).unwrap();
            let (hit, estimate) = slot.lookup(&tiles.prefix, &stamp);
            assert!(hit.is_none() && estimate == 0);
            assert_eq!(count()?, 0);
            // A cancelled stream never supplies evidence for a subsequent
            // filter. A different zoom may have verified it previously.
            assert_eq!(checks()?, before);

            let (tile, damage) = tiles.preview_at(region, None, stride)?;
            assert!(damage.is_none());
            assert_eq!(count()?, 1);
            assert_eq!(tiles.render_at(region, None, stride)?.pixels, tile.pixels);
            let cancelled = PreviewSession::default();
            cancelled.progress.cancel();
            assert!(
                tiles
                    .preview_tracked(region, None, stride, &cancelled)
                    .is_err()
            );
            assert_eq!(count()?, 1);
        }
        Ok(())
    }
}
