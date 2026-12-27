//! Prepared terrain for the regions nearest the camera. Restrict admission
//! before dispatch so a large pan cannot fill the cache in completion order.
//! No file handles, external payloads or editable NBT are retained.
use super::Region;
use crate::selection::Mask;
use conic_worldmap::PreparedChunk;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 128;

#[derive(Default)]
pub(super) struct TerrainCache {
    // A removed slot is detached, including writers still working on it.
    active: Mutex<HashMap<Region, Arc<Slot>>>,
    used: Arc<AtomicUsize>,
}

#[derive(Default)]
pub(super) struct Slot(Mutex<Option<Entry<Arc<Terrain>>>>);

// A fully measured region may not have fit on the first draw. Keep its
// size with the same revision so the next draw can reserve it in one step.
// Never publish partially prepared chunks.
pub(super) struct Entry<T> {
    dimension: String,
    stamp: String,
    measured: usize,
    payload: Option<T>,
}

pub(super) type Recording = Entry<Terrain>;

pub(super) struct Terrain {
    pub chunks: Vec<PreparedChunk>,
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl TerrainCache {
    pub fn renewed(&self) -> Self {
        self.focus(&[]);
        Self {
            active: Mutex::default(),
            used: self.used.clone(),
        }
    }

    pub fn usage(&self) -> (usize, usize) {
        let slots = self.active.lock().unwrap();
        let ready = slots
            .values()
            .filter(|s| {
                s.0.lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|e| e.payload.is_some())
            })
            .count();
        (ready, self.used.load(Relaxed))
    }

    pub fn focus(&self, nearest: &[(Region, Mask)]) {
        let nearest = &nearest[..nearest.len().min(MAX_FILES)];
        let mut slots = self.active.lock().unwrap();
        if slots.len() == nearest.len() && nearest.iter().all(|(r, _)| slots.contains_key(r)) {
            return;
        }
        let mut retired = std::mem::take(&mut *slots);
        for &(r, _) in nearest {
            slots.insert(r, retired.remove(&r).unwrap_or_default());
        }
        // Releasing thousands of section and palette allocations can stall
        // the event loop. Keep their bytes charged until the worker retires.
        if !retired.is_empty() {
            rayon::spawn(move || drop(retired));
        }
    }

    pub fn slot(&self, r: Region) -> Option<Arc<Slot>> {
        self.active.lock().unwrap().get(&r).cloned()
    }

    pub fn begin(
        &self,
        dimension: &str,
        stamp: &str,
        count: usize,
        estimate: usize,
    ) -> Option<Recording> {
        if count == 0 || count > 1024 {
            return None;
        }
        let mut terrain = Terrain {
            chunks: Vec::new(),
            used: self.used.clone(),
            bytes: 0,
        };
        let measured = size_of::<Terrain>()
            + size_of::<Recording>()
            + dimension.len()
            + stamp.len()
            + count * size_of::<PreparedChunk>();
        if !terrain.reserve(measured.max(estimate)) {
            return None;
        }
        terrain.chunks = Vec::with_capacity(count);
        Some(Recording {
            dimension: dimension.to_owned(),
            stamp: stamp.to_owned(),
            measured,
            payload: Some(terrain),
        })
    }
}

impl Slot {
    pub fn lookup(&self, dimension: &str, stamp: &str) -> (Option<Arc<Terrain>>, usize) {
        let mut entry = self.0.lock().unwrap();
        if let Some(hit) = &*entry {
            if hit.dimension == dimension && hit.stamp == stamp {
                return (hit.payload.clone(), hit.measured);
            }
            let stale = entry.take();
            drop(entry);
            drop(stale);
        }
        (None, 0)
    }

    pub fn publish(&self, recording: Recording) {
        let Entry {
            dimension,
            stamp,
            measured,
            payload,
        } = recording;
        if payload.as_ref().is_some_and(|p| p.chunks.is_empty()) {
            return;
        }
        let mut entry = self.0.lock().unwrap();
        // A simultaneous streamed draw must not evict a completed capture.
        if payload.is_none()
            && entry.as_ref().is_some_and(|e| {
                e.dimension == dimension && e.stamp == stamp && e.payload.is_some()
            })
        {
            return;
        }
        let old = entry.replace(Entry {
            dimension,
            stamp,
            measured,
            payload: payload.map(Arc::new),
        });
        drop(entry);
        drop(old);
    }
}

impl Recording {
    pub fn push(&mut self, chunk: PreparedChunk) {
        self.measured = self.measured.saturating_add(chunk.heap_bytes());
        let Some(terrain) = &mut self.payload else {
            return;
        };
        if terrain.chunks.len() == terrain.chunks.capacity()
            || (self.measured > terrain.bytes && !terrain.reserve(self.measured - terrain.bytes))
        {
            // Continue counting without retaining further chunks. An
            // unchanged region can retry when the camera frees enough space.
            self.payload = None;
            return;
        }
        terrain.chunks.push(chunk);
    }
}

impl Terrain {
    // Account for all workers and for old views still reading an evicted
    // entry. Reaching the limit simply resumes ordinary streamed rendering.
    fn reserve(&mut self, bytes: usize) -> bool {
        if self
            .used
            .try_update(Relaxed, Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= MAX_BYTES)
            })
            .is_err()
        {
            return false;
        }
        self.bytes += bytes;
        true
    }
}

impl Drop for Terrain {
    fn drop(&mut self) {
        // Release allocations before returning their reservation to other jobs.
        drop(std::mem::take(&mut self.chunks));
        self.used.fetch_sub(self.bytes, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Display, PreviewSession, Tiles, VerticalView, fingerprint};
    use super::*;
    use crate::{fixture, region::Writer};
    use anyhow::Result;

    #[test]
    fn only_replay_whole_unchanged_terrain_in_the_same_dimension() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let r = Region(-1, 0);
        let dir = root.join("region");
        std::fs::create_dir(&dir)?;
        let path = dir.join(r.name());
        let mut writer = Writer::create(&path)?;
        writer.push(0, 0, &fixture::chunk(-32, 0, true)?)?;
        writer.finish()?;
        let session = PreviewSession::default();
        session.rows.focus_sources(&[(r, Mask::FULL)]);
        let slot = session.rows.terrain.slot(r).unwrap();
        let stamp = fingerprint(&path)?;
        let open = |view| {
            Tiles::open(
                root,
                std::path::Path::new(":memory:"),
                Display {
                    view,
                    ..Display::default()
                },
            )
        };
        let tiles = open(VerticalView::Surface)?;
        let (pixels, damage) = tiles.preview_tracked(r, None, 1, &session)?;
        assert!(damage.is_none());
        let hit = slot.lookup(&tiles.prefix, &stamp).0.unwrap();
        for (view, stride) in [
            (VerticalView::Below(56), 1),
            (VerticalView::Caves(62), 2),
            (VerticalView::Layer(52), 4),
            (VerticalView::Surface, 1),
        ] {
            let (actual, damage) = open(view)?.preview_tracked(r, None, stride, &session)?;
            assert!(damage.is_none());
            assert!(actual.pixels == open(view)?.render_at(r, None, stride)?.pixels);
            assert!(Arc::ptr_eq(
                &hit,
                &slot.lookup(&tiles.prefix, &stamp).0.unwrap()
            ));
        }
        let mut writer = Writer::create(&dir.join("new.mca"))?;
        writer.push(0, 0, &fixture::chunk(-32, 0, false)?)?;
        writer.push(1, 0, &fixture::chunk(-31, 0, false)?)?;
        writer.finish()?;
        std::fs::rename(dir.join("new.mca"), &path)?;
        let new_stamp = fingerprint(&path)?;
        assert_ne!(stamp, new_stamp);
        let (replacement, damage) = tiles.preview_tracked(r, None, 1, &session)?;
        assert!(damage.is_none());
        assert!(replacement.pixels != pixels.pixels);
        assert!(replacement.pixels == open(VerticalView::Surface)?.tile(r)?);
        assert_eq!(
            slot.lookup(&tiles.prefix, &new_stamp)
                .0
                .unwrap()
                .chunks
                .len(),
            2
        );
        assert!(slot.lookup("another dimension", &new_stamp).0.is_none());
        assert_eq!(slot.lookup(&tiles.prefix, &new_stamp).1, 0);
        Ok(())
    }

    #[test]
    fn never_retain_damaged_or_external_regions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        for (x, raw, broken) in [
            (0, &[0, 0, 0, 2, 1, 0][..], true),
            (1, &[0, 0, 0, 1, 130][..], false),
        ] {
            let r = Region(x, 0);
            let mut writer = Writer::create(&dir.join(r.name()))?;
            writer.push(0, 0, &fixture::chunk(x * 32, 0, true)?)?;
            writer.push(1, 0, raw)?;
            writer.finish()?;
            if !broken {
                std::fs::write(dir.join("c.33.0.mcc"), &fixture::chunk(33, 0, true)?[5..])?;
            }
            let session = PreviewSession::default();
            session.rows.focus_sources(&[(r, Mask::FULL)]);
            let tiles = Tiles::open(tmp.path(), &tmp.path().join("tiles.db"), Display::default())?;
            let (_, damage) = tiles.preview_tracked(r, None, 1, &session)?;
            assert_eq!(damage.is_some(), broken);
            assert_eq!(session.rows.terrain.used.load(Relaxed), 0);
            let slot = session.rows.terrain.slot(r).unwrap();
            assert!(slot.0.lock().unwrap().is_none(), "unexpected size hint");
        }
        Ok(())
    }

    #[test]
    fn reservations_survive_overlapping_reloads_without_sharing_data() {
        let rows = super::super::PreviewRows::default();
        let region = Region(1, 2);
        rows.focus_sources(&[(region, Mask::FULL)]);
        let previous = rows.terrain.slot(region).unwrap();
        let first = rows.terrain.begin("a", "1", 1024, MAX_BYTES).unwrap();
        let next = rows.renewed().renewed();
        assert!(next.terrain.slot(region).is_none());
        next.focus_sources(&[(region, Mask::FULL)]);
        assert!(!Arc::ptr_eq(&previous, &next.terrain.slot(region).unwrap()));
        assert_eq!(next.source_usage(), (0, MAX_BYTES));
        assert!(next.terrain.begin("b", "2", 1, 0).is_none());
        drop(first);
        assert_eq!(next.source_usage(), (0, 0));
        assert!(next.terrain.begin("b", "2", 1024, MAX_BYTES).is_some());
    }

    #[test]
    fn retry_measured_region_only_when_its_whole_payload_fits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = root.join("region");
        std::fs::create_dir(&dir)?;
        let r = Region(0, 0);
        let path = dir.join(r.name());
        let mut writer = Writer::create(&path)?;
        for i in 0..4 {
            writer.push(i, 0, &fixture::chunk(i as i32, 0, true)?)?;
        }
        writer.finish()?;
        let session = PreviewSession::default();
        session.rows.focus_sources(&[(r, Mask::FULL)]);
        let cache = &session.rows.terrain;
        let slot = cache.slot(r).unwrap();
        let open = || Tiles::open(root, std::path::Path::new(":memory:"), Display::default());
        let prefix = open()?.prefix;
        let stamp = fingerprint(&path)?;
        let draw = || -> Result<_> {
            let (tile, damage) = open()?.preview_tracked(r, None, 1, &session)?;
            assert!(damage.is_none());
            Ok(tile.pixels)
        };
        let busy = cache.begin("other", "1", 1, MAX_BYTES - 2048).unwrap();
        let first = draw()?;
        let (hit, estimate) = slot.lookup(&prefix, &stamp);
        assert!(hit.is_none() && estimate > 2048);
        assert_eq!(cache.usage(), (0, MAX_BYTES - 2048));
        assert!(cache.begin(&prefix, &stamp, 4, estimate).is_none());
        assert!(first == draw()?);
        drop(busy);
        assert!(first == draw()?);
        let (hit, measured) = slot.lookup(&prefix, &stamp);
        assert_eq!(measured, estimate);
        assert_eq!(hit.unwrap().chunks.len(), 4);
        assert_eq!(cache.usage(), (1, estimate));
        // A slower concurrent measurement must not discard the good entry.
        slot.publish(Recording {
            dimension: prefix.clone(),
            stamp: stamp.clone(),
            measured,
            payload: None,
        });
        assert!(slot.lookup(&prefix, &stamp).0.is_some());
        assert_eq!(slot.lookup(&prefix, "changed").1, 0);
        assert_eq!(cache.usage(), (0, 0));
        slot.publish(Recording {
            dimension: prefix.clone(),
            stamp: stamp.clone(),
            measured: estimate,
            payload: None,
        });
        assert_eq!(slot.lookup(&prefix, &stamp).1, estimate);
        assert_eq!(slot.lookup(&prefix, "changed").1, 0);
        Ok(())
    }

    #[test]
    fn camera_retains_overlap_but_detaches_previous_workers() {
        let cache = TerrainCache::default();
        let regions: Vec<_> = (0..130).map(|x| (Region(x, 0), Mask::FULL)).collect();
        cache.focus(&regions);
        assert!(cache.slot(Region(128, 0)).is_none());
        let old = cache.slot(Region(0, 0)).unwrap();
        let keep = cache.slot(Region(1, 0)).unwrap();
        cache.focus(&regions[1..3]);
        assert!(cache.slot(Region(0, 0)).is_none());
        assert!(Arc::ptr_eq(&keep, &cache.slot(Region(1, 0)).unwrap()));
        cache.focus(&regions[..2]);
        assert!(!Arc::ptr_eq(&old, &cache.slot(Region(0, 0)).unwrap()));
        assert!(Arc::ptr_eq(&keep, &cache.slot(Region(1, 0)).unwrap()));
    }
}
