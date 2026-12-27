//! Provisional masks belong to a single foreground search. The selection
//! itself is published only after the complete scan and revision checks.
use super::{Mask, Progress, Region};
use crate::selection::{Combine, Selection};
use anyhow::Result;
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    sync::{
        Once, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Keep at most one mask per terrain tile, independent of the world size.
pub const MAX_PREVIEW_REGIONS: usize = 8192;

#[path = "query_preview_radius.rs"]
mod radius;

pub(super) struct Preview {
    mode: Combine,
    radius: i32,
    notify: Option<Box<dyn Fn() + Send + Sync>>,
    order: Vec<Region>,
    // Only allocated on a scan. A hit in the desktop's in-memory index
    // can finish before the first progress frame.
    masks: OnceLock<HashMap<Region, OnceLock<Mask>>>,
}

impl Progress {
    /// Request early results for visible regions in camera order. Results
    /// are for display, never for saving, editing or building another query.
    pub fn with_preview(mode: Combine, visible: impl IntoIterator<Item = Region>) -> Self {
        Self::with_radius_preview(mode, visible, 0)
    }

    /// Preview the expansion applied by the caller after the native scan.
    /// The query itself still returns the original, unexpanded matches.
    pub fn with_radius_preview(
        mode: Combine,
        visible: impl IntoIterator<Item = Region>,
        radius: i32,
    ) -> Self {
        if !(0..=128).contains(&radius) {
            return Self::default();
        }
        let order: Vec<_> = visible.into_iter().take(MAX_PREVIEW_REGIONS).collect();
        Self {
            preview: (!order.is_empty()).then(|| {
                Box::new(Preview {
                    mode,
                    radius,
                    notify: None,
                    order,
                    masks: OnceLock::new(),
                })
            }),
            ..Self::default()
        }
    }

    /// Wake the display once, after the first complete preview becomes
    /// readable. The callback runs on a scan worker and must not block.
    /// Cache hits and scans without visible results need no extra redraw.
    pub fn on_first_preview(mut self, notify: impl Fn() + Send + Sync + 'static) -> Self {
        if let Some(preview) = &mut self.preview {
            preview.notify = Some(Box::new(notify));
        }
        self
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
        limit: Option<&Selection>,
        active: impl Fn() -> bool + Sync,
        run: impl Fn(Region, Mask) -> Result<(Region, Mask)> + Sync,
    ) -> Result<Vec<(Region, Mask)>> {
        // Rayon also collects BTreeMap references into a vector before
        // splitting. Move the visible references to its front. A shared
        // cursor lets all workers take those entries first without a
        // barrier behind a slow tile or a second read of any chunk.
        let mut queue = Vec::with_capacity(if self.radius == 0 {
            regions.len()
        } else {
            self.order.len()
        });
        let mut masks = HashMap::with_capacity(self.order.len());
        for &pos in &self.order {
            if let Some(pair) = regions.get_key_value(&pos)
                && let Entry::Vacant(entry) = masks.entry(pos)
            {
                entry.insert(OnceLock::new());
                queue.push(pair);
            }
        }
        let expansion = if self.radius == 0 {
            queue.extend(regions.iter().filter(|(pos, _)| !masks.contains_key(*pos)));
            None
        } else {
            Some(radius::Expansion::schedule(
                &mut queue,
                regions,
                limit,
                self.radius,
                &active,
            )?)
        };
        anyhow::ensure!(
            self.masks.set(masks).is_ok(),
            "Search progress already used"
        );
        let masks = self.masks.get().unwrap();
        let next = AtomicUsize::new(0);
        let first = Once::new();
        // Claim the camera neighborhood first, regardless of which slice
        // Rayon assigned to a worker. Once those reads are in flight, let
        // Rayon subdivide the remaining ranges as workers become available.
        // A slow tile never holds up other workers or forces a second read.
        let front = expansion.as_ref().map_or(masks.len(), |e| e.source_count());
        (0..queue.len())
            .into_par_iter()
            .flat_map_iter(|slot| {
                let priority = std::iter::from_fn(|| {
                    if next.load(Ordering::Relaxed) >= front {
                        return None;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    (i < front).then_some(i)
                });
                priority.chain((slot >= front).then_some(slot))
            })
            .map(|i| {
                let (&pos, &occupied) = queue[i];
                if i >= front {
                    return run(pos, occupied);
                }
                let (_, found) = run(pos, occupied)?;
                let published = if let Some(expansion) = &expansion {
                    expansion.record(i, found, &queue, masks, &active)?
                } else {
                    // The queue contains this key exactly once.
                    masks[&pos].set(found).is_ok()
                };
                if published && let Some(notify) = &self.notify {
                    first.call_once(|| {
                        if active() {
                            notify();
                        }
                    });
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
                p.preview.as_ref().unwrap().scan(
                    &regions,
                    None,
                    || !p.cancelled(),
                    |r, mask| {
                        assert_eq!(mask, Mask::FULL);
                        assert_eq!(early(r), None);
                        if r == rest {
                            assert_eq!(early(a), Some(expected.mask(a)));
                            assert_eq!(early(b), Some(expected.mask(b)));
                        }
                        seen.lock().unwrap().push(r);
                        Ok((r, found.mask(r)))
                    },
                )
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
    fn parallel_scan_visits_every_region_once_across_uneven_slices() -> Result<()> {
        let regions: BTreeMap<_, _> = (-2048..=2048).map(|x| (Region(x, 0), Mask::FULL)).collect();
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build()?;
        for radius in [0, 1, 128] {
            let p = Progress::with_radius_preview(Combine::Replace, [Region(0, 0)], radius);
            let rows = pool.install(|| {
                p.preview.as_ref().unwrap().scan(
                    &regions,
                    None,
                    || true,
                    |r, occupied| Ok((r, occupied)),
                )
            })?;
            assert_eq!(rows.len(), regions.len());
            assert_eq!(rows.into_iter().collect::<BTreeMap<_, _>>(), regions);
        }
        Ok(())
    }

    #[test]
    fn one_wakeup_per_search_after_a_mask_is_readable_even_for_empty_hits() -> Result<()> {
        let regions: BTreeMap<_, _> = (-5..=5)
            .flat_map(|x| (-5..=5).map(move |z| (Region(x, z), Mask::FULL)))
            .collect();
        let visible: Vec<_> = regions.keys().copied().collect();
        for radius in [0, 1, 128] {
            let calls = Arc::new(AtomicUsize::new(0));
            let p = Arc::new_cyclic(|progress: &std::sync::Weak<Progress>| {
                let progress = progress.clone();
                let calls = calls.clone();
                let tiles = visible.clone();
                Progress::with_radius_preview(Combine::Replace, visible.iter().copied(), radius)
                    .on_first_preview(move || {
                        let p = progress.upgrade().unwrap();
                        assert!(
                            tiles
                                .iter()
                                .any(|&r| p.preview_mask(r, Mask::FULL) == Some(Mask::default()))
                        );
                        calls.fetch_add(1, Ordering::Relaxed);
                    })
            });
            p.preview.as_ref().unwrap().scan(
                &regions,
                None,
                || true,
                |r, _| Ok((r, Mask::default())),
            )?;
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
        Ok(())
    }

    #[test]
    fn radius_one_waits_for_edge_neighbors_but_not_diagonals() -> Result<()> {
        let center = Region(0, 0);
        let diagonal = Region(-1, -1);
        let regions = BTreeMap::from([
            (center, Mask::FULL),
            (Region(-1, 0), Mask::FULL),
            (Region(0, 1), Mask::FULL),
            (diagonal, Mask::FULL),
        ]);
        let mut seeds = Selection::default();
        seeds.set(-1, 2, true);
        seeds.set(5, 32, true);
        seeds.set(-1, -1, true);
        let mut expected = Selection::default();
        expected.set(0, 2, true);
        expected.set(5, 31, true);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        let (wake, rx) = std::sync::mpsc::channel();
        let rx = Mutex::new(rx);
        let p = Progress::with_radius_preview(Combine::Replace, [center, center], 1)
            .on_first_preview(move || wake.send(()).unwrap());
        let rows = pool.install(|| {
            p.preview.as_ref().unwrap().scan(
                &regions,
                None,
                || !p.cancelled(),
                |r, _| {
                    let ready = (r == diagonal).then(|| expected.mask(center));
                    assert_eq!(rx.lock().unwrap().try_recv().is_ok(), ready.is_some());
                    assert_eq!(p.preview_mask(center, Mask::FULL), ready);
                    assert_eq!(p.preview_mask(r, Mask::FULL), None);
                    Ok((r, seeds.mask(r)))
                },
            )
        })?;
        assert_eq!(rows.len(), regions.len());
        p.cancel();
        assert_eq!(p.preview_mask(center, Mask::FULL), None);
        Ok(())
    }

    #[test]
    fn radius_batches_match_full_expansion_across_borders_and_inverted_limits() -> Result<()> {
        let mut regions = BTreeMap::new();
        let mut seeds = Selection::default();
        let mut original = Selection {
            inverted: true,
            ..Default::default()
        };
        for x in -8..=8 {
            for z in -8..=8 {
                let r = Region(x, z);
                let mut occupied = Mask::FULL;
                occupied.set(31, false);
                regions.insert(r, occupied);
                original.set(x * 32 + 1, z * 32, false);
                if (x * 7 + z * 13) % 19 == 0 {
                    seeds.set(x * 32, z * 32, true);
                    seeds.set(x * 32 + 31, z * 32 + 31, true);
                }
            }
        }
        let visible: Vec<_> = regions
            .keys()
            .copied()
            .filter(|r| r.0.abs() <= 4 && r.1.abs() <= 4)
            .collect();
        for radius in [1, 2, 31, 32, 33, 44, 128] {
            let mut expanded = seeds.expand_into_while(radius, Some(&regions), || true)?;
            expanded.clip(&original);
            for mode in [
                Combine::Replace,
                Combine::Add,
                Combine::Subtract,
                Combine::Intersect,
            ] {
                let expected = original.combine(expanded.clone(), mode);
                let p = Progress::with_radius_preview(mode, visible.iter().copied(), radius);
                let rows = p.preview.as_ref().unwrap().scan(
                    &regions,
                    Some(&original),
                    || true,
                    |r, _| Ok((r, seeds.mask(r))),
                )?;
                assert_eq!(rows.len(), regions.len());
                let scanned = rows.into_iter().collect::<BTreeMap<_, _>>();
                assert_eq!(scanned.len(), regions.len());
                for &r in &visible {
                    assert_eq!(scanned[&r], seeds.mask(r));
                    assert_eq!(p.preview_mask(r, original.mask(r)), Some(expected.mask(r)));
                }
                assert_eq!(p.preview_mask(Region(5, 0), Mask::FULL), None);
            }
        }
        Ok(())
    }

    #[test]
    fn radius_preview_discards_an_incomplete_neighborhood_on_error() -> Result<()> {
        let center = Region(0, 0);
        let regions = BTreeMap::from([(center, Mask::FULL), (Region(1, 0), Mask::FULL)]);
        let p = Progress::with_radius_preview(Combine::Replace, [center], 1)
            .on_first_preview(|| panic!("incomplete neighborhood"));
        let result = p.preview.as_ref().unwrap().scan(
            &regions,
            None,
            || true,
            |r, mask| {
                anyhow::ensure!(r == center, "Neighbor read failed");
                Ok((r, mask))
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "Neighbor read failed");
        assert_eq!(p.preview_mask(center, Mask::default()), None);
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
                let repeat = Progress::with_preview(Combine::Add, world.regions.keys().copied())
                    .on_first_preview(|| panic!("cached result"));
                assert_eq!(index.select(&query, &world, None, &repeat)?, hits);
                assert!(repeat.used_index());
                assert!(repeat.preview.unwrap().masks.get().is_none());
            }
        }
        Ok(())
    }
}
