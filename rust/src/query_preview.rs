//! Provisional masks belong to a single foreground search. The selection
//! itself is published only after the complete scan and revision checks.
use super::{Mask, Progress, Region};
use crate::selection::Combine;
use anyhow::Result;
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Keep at most one mask per terrain tile, independent of the world size.
pub const MAX_PREVIEW_REGIONS: usize = 8192;

pub(super) struct Preview {
    mode: Combine,
    order: Vec<Region>,
    // Only allocated on a scan. A hit in the desktop's in-memory index
    // can finish before the first progress frame.
    masks: OnceLock<HashMap<Region, OnceLock<Mask>>>,
}

impl Progress {
    /// Request early results for visible regions in camera order. Use only
    /// for native selections without radius expansion. Results are for
    /// display, never for saving, editing or building another query.
    pub fn with_preview(mode: Combine, visible: impl IntoIterator<Item = Region>) -> Self {
        let order: Vec<_> = visible.into_iter().take(MAX_PREVIEW_REGIONS).collect();
        Self {
            preview: (!order.is_empty()).then(|| {
                Box::new(Preview {
                    mode,
                    order,
                    masks: OnceLock::new(),
                })
            }),
            ..Self::default()
        }
    }

    /// None keeps the committed mask visible. An empty mask can be a
    /// completed region with zero matches, including in an inverted CSV.
    pub fn preview_mask(&self, region: Region, committed: Mask) -> Option<Mask> {
        let preview = self.preview.as_ref()?;
        if self.cancelled() {
            return None;
        }
        let found = *preview.masks.get()?.get(&region)?.get()?;
        Some(match preview.mode {
            Combine::Replace => found,
            Combine::Add => committed.union(found),
            Combine::Subtract => committed.intersect(found.inverted()),
            Combine::Intersect => committed.intersect(found),
        })
    }
}

impl Preview {
    pub(super) fn scan(
        &self,
        regions: &BTreeMap<Region, Mask>,
        run: impl Fn(Region, Mask) -> Result<(Region, Mask)> + Sync,
    ) -> Result<Vec<(Region, Mask)>> {
        // Rayon also collects BTreeMap references into a vector before
        // splitting. Move the visible references to its front. A shared
        // cursor lets all workers take those entries first without a
        // barrier behind a slow tile or a second read of any chunk.
        let mut queue = Vec::with_capacity(regions.len());
        let mut masks = HashMap::with_capacity(self.order.len());
        for &pos in &self.order {
            if let Some(pair) = regions.get_key_value(&pos)
                && let Entry::Vacant(entry) = masks.entry(pos)
            {
                entry.insert(OnceLock::new());
                queue.push(pair);
            }
        }
        let visible = queue.len();
        queue.extend(regions.iter().filter(|(pos, _)| !masks.contains_key(*pos)));
        anyhow::ensure!(
            self.masks.set(masks).is_ok(),
            "Search progress already used"
        );
        let masks = self.masks.get().unwrap();
        let next = AtomicUsize::new(0);
        (0..queue.len())
            .into_par_iter()
            .map(|_| {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let (&pos, &occupied) = queue[i];
                let (_, found) = run(pos, occupied)?;
                if i < visible {
                    // The queue contains this key exactly once.
                    let _ = masks[&pos].set(found);
                }
                Ok((pos, found))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixture,
        query::{FilterIndex, Query},
        selection::Selection,
        world::World,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn visible_masks_arrive_before_the_tail_and_disappear_on_cancel() -> Result<()> {
        let a = Region(2, -3);
        let b = Region(-4, 9);
        let rest = Region(-20, 0);
        let missing = Region(8, 7);
        let regions = BTreeMap::from([(a, Mask::FULL), (b, Mask::FULL), (rest, Mask::FULL)]);
        let mut old = Selection {
            inverted: true,
            ..Default::default()
        };
        old.set(a.0 * 32, a.1 * 32, false);
        let mut found = Selection::default();
        found.set(a.0 * 32, a.1 * 32, true);
        found.set(a.0 * 32 + 1, a.1 * 32, true);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        for mode in [
            Combine::Replace,
            Combine::Add,
            Combine::Subtract,
            Combine::Intersect,
        ] {
            let p = Progress::with_preview(mode, [a, missing, a, b]);
            let seen = Mutex::new(Vec::new());
            let expected = old.combine(found.clone(), mode);
            let early = |r| p.preview_mask(r, old.mask(r));
            let rows = pool.install(|| {
                p.preview.as_ref().unwrap().scan(&regions, |r, mask| {
                    assert_eq!(mask, Mask::FULL);
                    assert_eq!(early(r), None);
                    if r == rest {
                        assert_eq!(early(a), Some(expected.mask(a)));
                        assert_eq!(early(b), Some(expected.mask(b)));
                    }
                    seen.lock().unwrap().push(r);
                    Ok((r, found.mask(r)))
                })
            })?;
            assert_eq!(rows.len(), 3);
            assert_eq!(seen.into_inner().unwrap(), [a, b, rest]);
            assert_eq!(early(missing), None);
            assert_eq!(early(rest), None);
            p.cancel();
            assert_eq!(early(a), None);
            assert_eq!(early(b), None);
        }
        Ok(())
    }

    #[test]
    fn a_failed_region_cannot_publish_a_partial_index() -> Result<()> {
        use std::io::{Seek, SeekFrom, Write};

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("damaged");
        fixture::generate(&path, 2, false)?;
        // Leave the location table intact so the error is discovered
        // during the scan, after the visible region was read.
        let mut file = std::fs::File::options()
            .write(true)
            .open(path.join("region/r.-1.-1.mca"))?;
        file.seek(SeekFrom::Start(8192))?;
        file.write_all(&[0; 4])?;
        drop(file);
        let world = Arc::new(World::open(&path)?);
        let center = Region(0, 0);
        let p = Progress::with_preview(Combine::Replace, [center]);
        let index = FilterIndex::default();
        let query = Query::parse("xPos >= 0")?;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        let error = pool
            .install(|| index.select(&query, &world, None, &p))
            .unwrap_err();
        assert!(format!("{error:#}").contains("invalid payload length"));
        assert_eq!(p.completed(), 1);
        assert_eq!(index.bytes(), 0);
        Ok(())
    }

    #[test]
    fn an_uncached_preview_rechecks_the_world_before_returning() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("changed");
        fixture::generate(&path, 1, false)?;
        let world = World::open(&path)?;
        let p = Progress::with_preview(Combine::Replace, [Region(0, 0)]);
        let query = Query::parse("Palette contains sand")?;
        std::fs::write(path.join("region/r.2.0.mca"), [0; 8192])?;
        let error = query.run_with_progress(&world, None, &p).unwrap_err();
        assert!(error.to_string().contains("r.2.0.mca"));
        assert_eq!(p.completed(), 1);
        Ok(())
    }

    #[test]
    fn previews_match_the_final_selection_with_and_without_a_limit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("world");
        fixture::generate(&path, 2, false)?;
        let world = Arc::new(World::open(&path)?);
        let query = Query::parse("xPos >= -10 AND InhabitedTime < 6000")?;
        let mut selection = Selection::default();
        selection.set_mask(Region(0, -1), Mask::FULL);
        for limit in [Some(&selection), None] {
            let p = Progress::with_preview(Combine::Replace, world.regions.keys().copied());
            let index = FilterIndex::default();
            let hits = index.select(&query, &world, limit, &p)?;
            assert_eq!(hits, query.run(&world, limit)?);
            assert_eq!(p.completed(), world.regions.len());
            for &pos in world.regions.keys() {
                assert_eq!(p.preview_mask(pos, Mask::FULL), Some(hits.mask(pos)));
            }
            if limit.is_none() {
                let repeat = Progress::with_preview(Combine::Add, world.regions.keys().copied());
                assert_eq!(index.select(&query, &world, None, &repeat)?, hits);
                assert!(repeat.used_index());
                assert!(repeat.preview.unwrap().masks.get().is_none());
            }
        }
        Ok(())
    }
}
