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
pub(super) struct Slot(Mutex<Option<Arc<Terrain>>>);

pub(super) struct Terrain {
    dimension: String,
    stamp: String,
    pub chunks: Vec<PreparedChunk>,
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl TerrainCache {
    pub fn usage(&self) -> (usize, usize) {
        let slots = self.active.lock().unwrap();
        let ready = slots
            .values()
            .filter(|s| s.0.lock().unwrap().is_some())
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

    pub fn begin(&self, dimension: &str, stamp: &str, count: usize) -> Option<Terrain> {
        if count == 0 || count > 1024 {
            return None;
        }
        let mut value = Terrain {
            dimension: dimension.to_owned(),
            stamp: stamp.to_owned(),
            chunks: Vec::with_capacity(count),
            used: self.used.clone(),
            bytes: 0,
        };
        let base = size_of::<Terrain>()
            + value.dimension.capacity()
            + value.stamp.capacity()
            + value.chunks.capacity() * size_of::<PreparedChunk>();
        value.reserve(base).then_some(value)
    }
}

impl Slot {
    pub fn get(&self, dimension: &str, stamp: &str) -> Option<Arc<Terrain>> {
        let mut entry = self.0.lock().unwrap();
        if let Some(hit) = &*entry {
            if hit.dimension == dimension && hit.stamp == stamp {
                return Some(hit.clone());
            }
            let stale = entry.take();
            drop(entry);
            drop(stale);
        }
        None
    }

    pub fn publish(&self, terrain: Terrain) {
        if !terrain.chunks.is_empty() {
            *self.0.lock().unwrap() = Some(Arc::new(terrain));
        }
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

    pub fn push(&mut self, chunk: PreparedChunk) -> bool {
        if self.chunks.len() == self.chunks.capacity() || !self.reserve(chunk.heap_bytes()) {
            return false;
        }
        self.chunks.push(chunk);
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
        let hit = slot.get(&tiles.prefix, &stamp).unwrap();
        for (view, stride) in [
            (VerticalView::Below(56), 1),
            (VerticalView::Caves(62), 2),
            (VerticalView::Layer(52), 4),
            (VerticalView::Surface, 1),
        ] {
            let (actual, damage) = open(view)?.preview_tracked(r, None, stride, &session)?;
            assert!(damage.is_none());
            assert!(actual.pixels == open(view)?.render_at(r, None, stride)?.pixels);
            assert!(Arc::ptr_eq(&hit, &slot.get(&tiles.prefix, &stamp).unwrap()));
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
        assert_eq!(slot.get(&tiles.prefix, &new_stamp).unwrap().chunks.len(), 2);
        assert!(slot.get("another dimension", &new_stamp).is_none());
        assert!(slot.get(&tiles.prefix, &new_stamp).is_none());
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
        }
        Ok(())
    }

    #[test]
    fn reservations_include_in_flight_and_evicted_sources() {
        let cache = TerrainCache::default();
        let mut first = cache.begin("a", "1", 1024).unwrap();
        assert!(first.reserve(MAX_BYTES - first.bytes));
        assert!(cache.begin("a", "2", 1).is_none());
        assert_eq!(cache.used.load(Relaxed), MAX_BYTES);
        drop(first);
        assert_eq!(cache.used.load(Relaxed), 0);
        assert!(cache.begin("a", "2", 1024).is_some());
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
