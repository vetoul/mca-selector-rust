//! A radius preview depends on hits outside the viewport. Queue each source
//! once, then publish successively larger groups as their inputs finish.
use super::{MAX_PREVIEW_REGIONS, Mask, Region, Selection};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

type Tile<'a> = (&'a Region, &'a Mask);

struct Batch {
    // This batch needs the first 'end' entries in the scan queue, including
    // any neighbors it shares with earlier batches.
    end: usize,
    remaining: AtomicUsize,
    targets: BTreeMap<Region, Mask>,
}

pub(super) struct Expansion {
    radius: i32,
    hits: Vec<OnceLock<Mask>>,
    batches: Vec<Batch>,
}

impl Expansion {
    pub(super) fn source_count(&self) -> usize {
        self.hits.len()
    }

    pub(super) fn schedule<'a>(
        queue: &mut Vec<Tile<'a>>,
        regions: &'a BTreeMap<Region, Mask>,
        limit: Option<&Selection>,
        radius: i32,
        active: impl Fn() -> bool,
    ) -> Result<Self> {
        // Grow one full region to find exactly which offsets can contribute.
        // This also handles the cross at radius one and Java's rounded discs.
        let mut origin = Selection::default();
        origin.set_mask(Region(0, 0), Mask::FULL);
        let offsets = origin.expand_into_while(radius, None, &active)?;
        let visible = std::mem::replace(queue, Vec::with_capacity(regions.len()));
        let mut sources = HashSet::new();
        let mut batches = Vec::new();
        let mut targets = BTreeMap::new();
        // The first four tiles straddle the center at a region corner.
        // Keep later batches large to amortize the row sweep on wide views.
        for (i, (&pos, &occupied)) in visible.into_iter().enumerate() {
            ensure!(active(), "Filter cancelled");
            // Even a disjoint set of requested tiles cannot make temporary
            // storage proportional to world size. Leave the rest unpainted.
            if sources.len() + offsets.regions.len() > 2 * MAX_PREVIEW_REGIONS {
                break;
            }
            if matches!(i, 4 | 64) {
                batches.push(Batch::new(queue.len(), std::mem::take(&mut targets)));
            }
            targets.insert(
                pos,
                limit.map_or(occupied, |l| occupied.intersect(l.mask(pos))),
            );
            for &Region(dx, dz) in offsets.regions.keys() {
                let r = Region(pos.0 + dx, pos.1 + dz);
                if !sources.contains(&r)
                    && let Some(pair) = regions.get_key_value(&r)
                {
                    sources.insert(r);
                    queue.push(pair);
                }
            }
        }
        if !targets.is_empty() {
            batches.push(Batch::new(queue.len(), targets));
        }
        let hits = (0..queue.len()).map(|_| OnceLock::new()).collect();
        queue.extend(regions.iter().filter(|(r, _)| !sources.contains(*r)));
        Ok(Self {
            radius,
            hits,
            batches,
        })
    }

    pub(super) fn record(
        &self,
        i: usize,
        found: Mask,
        queue: &[Tile<'_>],
        masks: &HashMap<Region, OnceLock<Mask>>,
        active: impl Fn() -> bool,
    ) -> Result<bool> {
        let Some(slot) = self.hits.get(i) else {
            return Ok(false);
        };
        let _ = slot.set(found);
        let mut published = false;
        for batch in &self.batches {
            if i >= batch.end || batch.remaining.fetch_sub(1, Ordering::AcqRel) != 1 {
                continue;
            }
            // Only the last worker to finish this prefix performs the sweep.
            // Other workers keep scanning the world, even behind a slow tile.
            let mut seeds = Selection::default();
            for (&(&r, _), hit) in queue[..batch.end].iter().zip(&self.hits) {
                let mask = *hit.get().expect("completed preview prefix");
                if !mask.is_empty() {
                    seeds.set_mask(r, mask);
                }
            }
            let grown = seeds.expand_into_while(self.radius, Some(&batch.targets), &active)?;
            for r in batch.targets.keys() {
                let _ = masks[r].set(grown.mask(*r));
            }
            published = true;
        }
        Ok(published)
    }
}

impl Batch {
    fn new(end: usize, targets: BTreeMap<Region, Mask>) -> Self {
        Self {
            end,
            remaining: AtomicUsize::new(end),
            targets,
        }
    }
}
