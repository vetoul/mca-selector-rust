//! Reversible selection changes. Store just the toggled bits for pointer edits.
//! A replaced selection remains a snapshot, shared with any running jobs.
use super::{Mask, Region, Selection, World};
use std::sync::Arc;

#[path = "selection_runs.rs"]
mod runs;
use runs::Changes;

pub enum SelectionEdit {
    Replace(Arc<Selection>),
    Invert,
    InvertRegions(Vec<Region>),
    Toggle(Changes),
}

impl SelectionEdit {
    pub(super) fn paint(
        base: &Selection,
        add: bool,
        regions: impl Iterator<Item = (Region, Mask)>,
    ) -> Option<Self> {
        Self::collect(base, add, regions, |r| base.regions.get(&r).map(|m| &**m))
    }

    /// Both the drag and the raw CSV exceptions are ordered, so a
    /// sweep needs no tree lookups even on partly generated terrain.
    pub(super) fn drag(
        base: &Selection,
        add: bool,
        regions: impl Iterator<Item = (Region, Mask)>,
        sweep: bool,
    ) -> Option<Self> {
        if !sweep {
            return Self::paint(base, add, regions);
        }
        let mut old = base.regions.iter().peekable();
        Self::collect(base, add, regions, |r| {
            while old.next_if(|(key, _)| **key < r).is_some() {}
            old.next_if(|(key, _)| **key == r).map(|(_, m)| &**m)
        })
    }

    #[inline]
    fn collect<'a>(
        base: &'a Selection,
        add: bool,
        regions: impl Iterator<Item = (Region, Mask)>,
        mut lookup: impl FnMut(Region) -> Option<&'a Mask>,
    ) -> Option<Self> {
        // Adding chunks to an inverted selection clears raw exceptions.
        let fill = add != base.inverted;
        let mut changes = Changes::default();
        // Let a rectangular iterator choose its traversal once per drag.
        regions.for_each(|(r, paint)| {
            if let Some(mask) = lookup(r) {
                let changed = paint.intersect(if fill { mask.inverted() } else { *mask });
                changes.push(r, Some(mask), changed);
            } else if fill {
                changes.push(r, None, paint);
            }
        });
        changes.trim();
        (changes.len() != 0).then_some(Self::Toggle(changes))
    }

    // Only the terrain-clipped rectangle path can guarantee that every
    // changed bit corresponds to a generated chunk in this world index.
    pub(super) fn mark_live_drag(&mut self, world: &Arc<World>, add: bool) {
        if let Self::Toggle(changes) = self
            && changes.len() >= 256
        {
            changes.mark_live_drag(world, add);
        }
    }

    /// Apply or undo this edit. Counts use the live region masks because
    /// reloading the same world can add or remove chunks between edits.
    pub fn swap(
        &mut self,
        selection: &mut Arc<Selection>,
        count: &mut u64,
        world: Option<&Arc<World>>,
    ) {
        match self {
            Self::Replace(other) => {
                std::mem::swap(selection, other);
                *count = world.map_or(0, |w| w.count_selected(selection));
            }
            Self::Invert => {
                let selected = Arc::make_mut(selection);
                selected.inverted = !selected.inverted;
                *count = world.map_or(0, |w| w.count - *count);
            }
            Self::InvertRegions(restore) => {
                // Flip the CSV positions, including empty slots and regions
                // outside this world. Partial masks are self-inverse. Only a
                // full mask disappears, so remember its key for the reverse edit.
                let selected = Arc::make_mut(selection);
                let missing = std::mem::take(restore);
                selected.regions.retain(|&r, mask| {
                    let inverted = mask.inverted();
                    if inverted.is_empty() {
                        restore.push(r);
                        return false;
                    }
                    mask.replace(inverted);
                    true
                });
                selected
                    .regions
                    .extend(missing.into_iter().map(|r| (r, Mask::FULL.into())));
                *count = world.map_or(0, |w| w.count_selected(selected));
            }
            Self::Toggle(changes)
                // A single ordered pass pays off only for broad strokes.
                if changes.len() >= 256 && changes.len() >= selection.regions.len().div_ceil(3) =>
            {
                if changes.prefer_patch() {
                    changes.patch_masks(Arc::make_mut(selection));
                } else {
                    *selection = Arc::new(changes.merged(selection));
                }
                changes.swap_count(world, selection, count);
            }
            Self::Toggle(changes) => {
                changes.forget_count();
                // Keep job snapshots immutable and invalidate weak overview
                // and field preview caches even with a single strong owner.
                let selected = Arc::make_mut(selection);
                for (r, bits) in changes.iter() {
                    let before = selected.mask(r);
                    let after = runs::xor(&before, bits);
                    if let Some(present) = world.and_then(|w| w.regions.get(&r)) {
                        *count -= u64::from(before.intersect(*present).len());
                        *count += u64::from(after.intersect(*present).len());
                    }
                    selected.set_mask(r, after);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "selection_history_tests.rs"]
mod history_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Rect;

    impl Rect {
        // Previous drag implementation as an independent scalar reference.
        pub(super) fn scalar(self, selection: &mut Selection, world: &World) {
            let (x0, z0, x1, z1) = self.bounds();
            for (&r, present) in world
                .regions
                .range(Region(x0 >> 5, i32::MIN)..=Region(x1 >> 5, i32::MAX))
            {
                if r.1 < z0 >> 5 || r.1 > z1 >> 5 {
                    continue;
                }
                if self.whole {
                    selection.set_mask(
                        r,
                        if self.add {
                            Mask::FULL
                        } else {
                            Mask::default()
                        },
                    );
                    continue;
                }
                let mut mask = selection.mask(r);
                for i in present.indices() {
                    let (x, z) = r.chunk(i);
                    if x >= x0 && x <= x1 && z >= z0 && z <= z1 {
                        mask.set(i, self.add);
                    }
                }
                selection.set_mask(r, mask);
            }
        }
    }
    pub(super) fn world(side: i32) -> World {
        World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: (side as u64 * 2).pow(2) * 1024,
            regions: (-side..side)
                .flat_map(|x| (-side..side).map(move |z| (Region(x, z), Mask::FULL)))
                .collect(),
        }
    }
    #[test]
    fn drag_and_undo_agree_with_slots_across_edges_and_gaps() {
        let mut w = world(2);
        w.regions.remove(&Region(-1, 0));
        w.regions
            .insert(Region(0, 0), Mask([0x5288_466a_ee0f_f032; 16]));
        w.count = w.regions.values().map(|m| u64::from(m.len())).sum();
        let w = Arc::new(w);
        for inverted in [false, true] {
            let mut selected = Arc::new(Selection {
                inverted,
                regions: [
                    (Region(0, 0), Mask([0xaaaa_5555; 16]).into()),
                    (Region(-2, 1), Mask::FULL.into()),
                ]
                .into(),
            });
            let mut count = w.count_selected(&selected);
            for whole in [false, true] {
                for add in [true, false] {
                    for (start, end) in [
                        ((0, 0), (0, 0)),
                        ((31, 31), (31, 31)),
                        ((-1, -1), (1, 1)),
                        ((32, -33), (-33, 32)),
                        ((-50, 6), (61, 6)),
                        ((15, -48), (15, 40)),
                        ((-32, -32), (31, 31)),
                        ((-3, 2), (-8, 6)),
                        ((i32::MAX, i32::MIN), (i32::MIN, i32::MAX)),
                    ] {
                        let rect = Rect {
                            start,
                            end,
                            add,
                            whole,
                        };
                        let old = selected.clone();
                        let mut expected = (*old).clone();
                        rect.scalar(&mut expected, &w);
                        let Some(mut edit) = rect.finish(&selected, &w) else {
                            assert_eq!(*selected, expected);
                            continue;
                        };
                        assert_ne!(*old, expected);
                        edit.swap(&mut selected, &mut count, Some(&w));
                        assert_eq!(*selected, expected);
                        assert_eq!(count, w.count_selected(&expected));
                        assert!(rect.finish(&selected, &w).is_none());
                        edit.swap(&mut selected, &mut count, Some(&w));
                        assert_eq!(selected, old);
                        assert_eq!(count, w.count_selected(&old));
                        edit.swap(&mut selected, &mut count, Some(&w));
                    }
                }
            }
        }
    }

    #[test]
    fn region_sweep_preserves_off_world_csv_and_clipped_chunks() {
        let mut w = world(4);
        w.regions.remove(&Region(-2, 0));
        w.count -= 1024;
        let w = Arc::new(w);
        for inverted in [false, true] {
            let mut original = Selection {
                inverted,
                ..Default::default()
            };
            for x in -5..6 {
                for z in -5..6 {
                    original
                        .regions
                        .insert(Region(x, z), Mask([0x8181_8181_8181_8181; 16]).into());
                }
            }
            let drag = Rect {
                start: (-91, -95),
                end: (150, 150),
                whole: true,
                add: inverted,
            };
            let mut expected = original.clone();
            drag.scalar(&mut expected, &w);
            let mut selected = Arc::new(original.clone());
            let mut count = w.count_selected(&original);
            let mut edit = drag.finish(&original, &w).unwrap();
            assert!(matches!(edit, SelectionEdit::Toggle(_)));
            edit.swap(&mut selected, &mut count, Some(&w));
            assert_eq!(*selected, expected);
            assert_eq!(count, w.count_selected(&selected));
            assert!(drag.finish(&selected, &w).is_none());
            edit.swap(&mut selected, &mut count, Some(&w));
            assert_eq!(*selected, original);
            assert_eq!(count, w.count_selected(&original));
        }
    }

    #[test]
    fn mixed_chunk_sweeps_keep_empty_slots_and_recount_after_reload() {
        let mut world = self::world(12);
        world.regions.retain(|&Region(x, z), mask| {
            if (x + z) % 5 != 0 {
                *mask = Mask([0x8888_5555_3333_ffffu64.rotate_left((x * 13 + z) as u32); 16]);
            }
            (x - z) % 17 != 0
        });
        world.count = world.regions.values().map(|m| u64::from(m.len())).sum();
        let world = Arc::new(world);
        let reloaded = Arc::new(self::world(13));
        for inverted in [false, true] {
            let full = Selection {
                inverted,
                regions: reloaded
                    .regions
                    .iter()
                    .map(|(&r, &m)| (r, m.into()))
                    .collect(),
            };
            let drag = Rect {
                start: (374, 368),
                end: (-370, -379),
                whole: false,
                add: inverted,
            };
            let mut cleared = full.clone();
            drag.scalar(&mut cleared, &world);
            assert!(cleared.regions.len() < full.regions.len());
            // Apply in either direction. Keep a strong background job snapshot
            // on the first pass and only a weak preview cache on the second.
            for (original, expected, add) in
                [(&full, &cleared, inverted), (&cleared, &full, !inverted)]
            {
                let rect = Rect { add, ..drag };
                let mut edit = rect.finish(original, &world).unwrap();
                assert!(matches!(&edit, SelectionEdit::Toggle(changes)
                if changes.len() > 256 && changes.prefer_patch()));
                let mut selected = Arc::new(original.clone());
                let job = selected.clone();
                let mut count = world.count_selected(original);
                edit.swap(&mut selected, &mut count, Some(&world));
                assert_eq!(selected.as_ref(), expected);
                assert_eq!(job.as_ref(), original);
                assert_eq!(count, world.count_selected(expected));
                assert!(rect.finish(&selected, &world).is_none());

                let preview = Arc::downgrade(&selected);
                count = reloaded.count_selected(&selected);
                edit.swap(&mut selected, &mut count, Some(&reloaded));
                assert!(preview.upgrade().is_none());
                assert_eq!(selected.as_ref(), original);
                assert_eq!(count, reloaded.count_selected(original));
                edit.swap(&mut selected, &mut count, None);
                assert_eq!(selected.as_ref(), expected);
                assert_eq!(count, 0);
            }
        }
    }

    #[test]
    fn undo_uses_reloaded_masks_and_preserves_job_snapshots() {
        let mut w = Arc::new(world(2));
        let mut selected = Arc::<Selection>::default();
        let mut count = 0;
        let drag = Rect {
            start: (-1, -2),
            end: (3, 3),
            add: true,
            whole: false,
        };
        let mut paint = drag.finish(&selected, &w).unwrap();
        let mut invert = SelectionEdit::Invert;
        let mut replace = SelectionEdit::Replace(Arc::default());
        let cache = Arc::downgrade(&selected);
        paint.swap(&mut selected, &mut count, Some(&w));
        assert!(cache.upgrade().is_none());
        assert_eq!(count, 30);
        let snapshot = selected.clone();
        invert.swap(&mut selected, &mut count, Some(&w));
        assert_eq!(count, w.count - 30);
        replace.swap(&mut selected, &mut count, Some(&w));
        assert_eq!(count, 0);
        let changed = Arc::get_mut(&mut w).unwrap();
        changed.regions.remove(&Region(0, 0));
        changed.count -= 1024;
        replace.swap(&mut selected, &mut count, Some(&w));
        assert_eq!(count, w.count - 14);
        invert.swap(&mut selected, &mut count, Some(&w));
        assert_eq!(count, 14);
        assert_eq!(selected, snapshot);
        paint.swap(&mut selected, &mut count, Some(&w));
        assert_eq!(count, 0);
        assert_eq!(*selected, Selection::default());
        assert_eq!(w.count_selected(&snapshot), 14);
        assert!(snapshot.contains(3, 3));
    }

    #[test]
    #[ignore = "manual timing of pointer edits over a 4M chunk world"]
    fn time_selection_edits() {
        use std::{hint::black_box, time::Instant};
        let w = Arc::new(world(32));
        for add in [false, true] {
            let base = Selection {
                regions: if add {
                    Default::default()
                } else {
                    w.regions.iter().map(|(&r, &m)| (r, m.into())).collect()
                },
                inverted: false,
            };
            let initial = w.count_selected(&base);
            for (width, height, whole) in [
                (1, 1, false),
                (400, 200, false),
                (960, 540, false),
                (1024, 1024, true),
                (1536, 1536, true),
                (2048, 2048, true),
            ] {
                let start = (-width / 2, -height / 2);
                let rect = Rect {
                    start,
                    end: (start.0 + width - 1, start.1 + height - 1),
                    add,
                    whole,
                };
                let mut selected = Arc::new(base.clone());
                let mut n = initial;
                let mut scalar = Vec::new();
                let mut delta = Vec::new();
                for _ in 0..41 {
                    let t = Instant::now();
                    let mut expected = black_box(&base).clone();
                    rect.scalar(&mut expected, &w);
                    assert_ne!(expected, base);
                    let count: u64 = expected
                        .regions
                        .iter()
                        .map(|(r, m)| {
                            w.regions
                                .get(r)
                                .map_or(0, |a| u64::from(a.intersect(**m).len()))
                        })
                        .sum();
                    scalar.push(t.elapsed());
                    let t = Instant::now();
                    let mut edit = rect.finish(black_box(&selected), &w).unwrap();
                    edit.swap(&mut selected, &mut n, Some(&w));
                    delta.push(t.elapsed());
                    assert_eq!(*selected, expected);
                    assert_eq!(n, count);
                    edit.swap(&mut selected, &mut n, Some(&w));
                    assert_eq!(n, initial);
                    assert_eq!(*selected, base);
                }
                scalar.sort_unstable();
                delta.sort_unstable();
                eprintln!(
                    "{width}x{height} add={add} whole={whole} previous={:?} changed_masks={:?}",
                    scalar[20], delta[20]
                );
            }
        }
    }
}
