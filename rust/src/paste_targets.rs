//! Classify only the visible part of a paste when individual chunks are
//! selectable. Region views retain the compressed whole-clipboard outline.
use super::{Camera, Mask, Region, Selection, regions_in};
use std::{collections::BTreeMap, sync::Arc};

pub enum Paste {
    Footprint(Arc<Selection>, (i32, i32)),
    Chunks(BTreeMap<Region, Destinations>),
}

#[derive(Default)]
pub struct Destinations {
    pub eligible: Mask,
    pub skipped: Mask,
}

impl Paste {
    pub fn new(
        camera: Camera,
        chunks: &Arc<Selection>,
        offset: (i32, i32),
        mut allowed: impl FnMut(Region) -> Mask,
    ) -> Self {
        if camera.region_mode() {
            return Self::Footprint(chunks.clone(), offset);
        }

        // At a non-aligned offset, up to four source regions share each
        // destination. Join their disjoint pieces before checking occupancy.
        let mut targets = BTreeMap::<Region, Destinations>::new();
        let [x0, z0, x1, z1] = camera.region_bounds();
        for (&region, mask) in regions_in(&chunks.regions, camera.source_bounds(offset)) {
            mask.translated(region, offset, |to, part| {
                if (x0..=x1).contains(&to.0) && (z0..=z1).contains(&to.1) {
                    let entry = targets.entry(to).or_default();
                    entry.eligible = entry.eligible.union(part);
                }
            });
        }
        for (&region, entry) in &mut targets {
            let active = allowed(region);
            entry.skipped = entry.eligible.intersect(active.inverted());
            entry.eligible = entry.eligible.intersect(active);
        }
        Self::Chunks(targets)
    }
}
