//! Sparse XOR masks shared by drag and brush history. Inverting both sides
//! leaves their XOR unchanged, so these also apply to raw CSV exceptions.
use super::{Mask, Region, Selection, World};
use mca_selector::selection::StoredMask;
use std::collections::BTreeMap;
use std::hash::BuildHasher;
use std::sync::{Arc, Weak};

struct Run {
    x: i32,
    first: i32,
    last: i32,
}

// A long drag can cross thousands of regions with the same clipped edge
// or the same gaps. Try sharing masks once, before the first large growth
// of the plain vector. Short strokes and irregular terrain stay inline.
const SAMPLE: usize = 512;

enum Partials {
    Plain(Vec<(Region, Mask)>),
    Shared(Box<Shared>),
}

impl Default for Partials {
    fn default() -> Self {
        Self::Plain(Vec::new())
    }
}

struct Shared {
    rows: Vec<(Region, usize)>,
    masks: Vec<Mask>,
    // Only used while recording. Bound the lookup even if a drag goes
    // from a straight edge into highly irregular terrain.
    lookup: hashbrown::HashTable<usize>,
    hasher: hashbrown::DefaultHashBuilder,
}

impl Shared {
    fn sample(entries: &[(Region, Mask)]) -> Option<Box<Self>> {
        let mut shared = Self {
            rows: Vec::with_capacity(SAMPLE),
            masks: Vec::new(),
            lookup: hashbrown::HashTable::with_capacity(SAMPLE),
            hasher: Default::default(),
        };
        for &(r, mask) in entries {
            shared.push(r, mask);
            if shared.masks.len() > SAMPLE * 3 / 4 {
                return None;
            }
        }
        Some(Box::new(shared))
    }

    fn push(&mut self, region: Region, mask: Mask) {
        // Long straight edges often have a single mask for the entire drag.
        if self.masks.first() == Some(&mask) {
            self.rows.push((region, 0));
            return;
        }
        let hash = self.hasher.hash_one(mask);
        let slot = if let Some(&slot) = self.lookup.find(hash, |&i| self.masks[i] == mask) {
            slot
        } else {
            let slot = self.masks.len();
            self.masks.push(mask);
            if slot < SAMPLE {
                self.lookup
                    .insert_unique(hash, slot, |&i| self.hasher.hash_one(self.masks[i]));
            }
            slot
        };
        self.rows.push((region, slot));
    }
}

impl Partials {
    #[inline]
    fn push(&mut self, region: Region, mask: Mask) {
        match self {
            Self::Shared(shared) => shared.push(region, mask),
            Self::Plain(entries) => {
                entries.push((region, mask));
                if entries.len() == SAMPLE
                    && let Some(shared) = Shared::sample(entries)
                {
                    *self = Self::Shared(shared);
                }
            }
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Plain(entries) => entries.len(),
            Self::Shared(shared) => shared.rows.len(),
        }
    }

    fn trim(&mut self) {
        match self {
            Self::Plain(entries) if entries.len() >= 256 => entries.shrink_to_fit(),
            Self::Plain(_) => (),
            Self::Shared(shared) => {
                shared.lookup = hashbrown::HashTable::new();
                shared.rows.shrink_to_fit();
                shared.masks.shrink_to_fit();
            }
        }
    }

    fn changed_chunks(&self) -> u64 {
        // Count each repeated mask once. Keep scratch space bounded even
        // when the end of the stroke contains mostly unique masks.
        if let Self::Shared(shared) = self
            && shared.masks.len() <= SAMPLE
        {
            let mut lengths = [0u16; SAMPLE];
            for (size, mask) in lengths.iter_mut().zip(&shared.masks) {
                *size = mask.len() as u16;
            }
            return shared
                .rows
                .iter()
                .map(|&(_, slot)| u64::from(lengths[slot]))
                .sum();
        }
        self.iter().map(|(_, mask)| u64::from(mask.len())).sum()
    }

    fn iter(&self) -> impl Iterator<Item = (Region, &Mask)> {
        let (plain, rows, masks) = match self {
            Self::Plain(entries) => (entries.as_slice(), &[][..], &[][..]),
            Self::Shared(shared) => (&[][..], shared.rows.as_slice(), shared.masks.as_slice()),
        };
        plain
            .iter()
            .map(|(r, mask)| (*r, mask))
            .chain(rows.iter().map(move |&(r, slot)| (r, &masks[slot])))
    }
}

enum NextCount {
    LiveDrag { add: bool },
    Restore(u64),
}

#[derive(Default)]
pub struct Changes {
    runs: Vec<Run>,
    partial: Partials,
    len: usize,
    partial_key_changes: usize,
    next_count: Option<(Weak<World>, NextCount)>,
}

impl Changes {
    /// Record raw CSV exceptions in increasing (x, z) order. A delta
    /// equal to the old mask removes its key, and undo recreates it.
    #[inline]
    pub(super) fn push(&mut self, region: Region, before: Option<&Mask>, bits: Mask) {
        if bits == Mask::FULL {
            self.push_full(region);
        } else if !bits.is_empty() {
            self.partial_key_changes += usize::from(before.is_none_or(|mask| *mask == bits));
            self.len += 1;
            self.partial.push(region, bits);
        }
    }

    fn push_full(&mut self, Region(x, z): Region) {
        self.len += 1;
        if let Some(run) = self.runs.last_mut()
            && run.x == x
            && run.last.checked_add(1) == Some(z)
        {
            run.last = z;
        } else {
            self.runs.push(Run {
                x,
                first: z,
                last: z,
            });
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn trim(&mut self) {
        // A long drag can leave megabytes of spare capacity in each
        // of the 20 undo steps. Leave short strokes alone.
        self.partial.trim();
    }

    pub(super) fn mark_live_drag(&mut self, world: &Arc<World>, add: bool) {
        self.next_count = Some((Arc::downgrade(world), NextCount::LiveDrag { add }));
    }

    // A rectangle either adds or removes the entire XOR, including for
    // inverted CSVs. Count full regions without expanding their runs.
    fn changed_chunks(&self) -> u64 {
        let whole = (self.len - self.partial.len()) as u64 * 1024;
        whole + self.partial.changed_chunks()
    }

    // Undo and redo visit the two sides of this edit in strict alternation.
    // Reuse the count only for the very same immutable world index. A weak
    // reference lets the old region map drop immediately on reload.
    pub(super) fn swap_count(
        &mut self,
        world: Option<&Arc<World>>,
        selected: &Selection,
        count: &mut u64,
    ) {
        let Some(world) = world else {
            self.forget_count();
            *count = 0;
            return;
        };
        let key = Arc::downgrade(world);
        let cached = self
            .next_count
            .take()
            .filter(|(index, _)| index.ptr_eq(&key));
        self.next_count = Some((key, NextCount::Restore(*count)));
        *count = match cached {
            Some((_, NextCount::Restore(n))) => n,
            Some((_, NextCount::LiveDrag { add: true })) => *count + self.changed_chunks(),
            Some((_, NextCount::LiveDrag { add: false })) => *count - self.changed_chunks(),
            None => world.count_selected(selected),
        };
    }

    pub(super) fn forget_count(&mut self) {
        // A stroke can cross the bulk threshold when its key count changes.
        self.next_count = None;
    }

    pub(super) fn prefer_patch(&self) -> bool {
        // Inserting or removing many individual keys costs more than
        // rebuilding, especially when a job holds the previous snapshot.
        self.changed_keys() <= self.len / 3
    }

    fn changed_keys(&self) -> usize {
        // All full-region XORs either add a key or remove one.
        self.len - self.partial.len() + self.partial_key_changes
    }

    /// Stream through masks that exist on both sides. Defer the few tree
    /// insertions and removals until there are no outstanding borrows.
    pub(super) fn patch_masks(&self, base: &mut Selection) {
        let mut pending = Vec::with_capacity(self.changed_keys());
        let mut old = base.regions.iter_mut().peekable();
        for (r, bits) in self.iter() {
            while old.next_if(|(key, _)| **key < r).is_some() {}
            if let Some((_, mask)) = old.next_if(|(key, _)| **key == r) {
                if **mask == *bits {
                    pending.push((r, None));
                } else {
                    mask.replace(xor(mask, bits));
                }
            } else {
                pending.push((r, Some(bits)));
            }
        }
        debug_assert_eq!(pending.len(), self.changed_keys());
        for (r, value) in pending {
            if let Some(mask) = value {
                base.regions.insert(r, (*mask).into());
            } else {
                base.regions.remove(&r);
            }
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (Region, &Mask)> {
        let mut whole = self
            .runs
            .iter()
            .flat_map(|run| (run.first..=run.last).map(move |z| Region(run.x, z)))
            .peekable();
        let mut partial = self.partial.iter().peekable();
        std::iter::from_fn(move || {
            if let Some(r) = whole.peek()
                && partial.peek().is_none_or(|(key, _)| r < key)
            {
                return whole.next().map(|key| (key, &Mask::FULL));
            }
            partial.next()
        })
    }

    /// A single stroke only adds or only removes bits. For a full XOR, all
    /// the affected keys are absent on one side and full on the other.
    fn merge_full(&self, base: &Selection) -> BTreeMap<Region, StoredMask> {
        let first = &self.runs[0];
        let remove = base.regions.contains_key(&Region(first.x, first.first));
        let size = if remove {
            base.regions.len() - self.len
        } else {
            base.regions.len() + self.len
        };
        if size == 0 {
            return Default::default();
        }
        let mut next = Vec::with_capacity(size);
        let mut old = base.regions.iter().peekable();
        for run in &self.runs {
            let start = Region(run.x, run.first);
            while let Some((&r, m)) = old.next_if(|(key, _)| **key < start) {
                next.push((r, m.clone()));
            }
            if remove {
                // Every key in this inclusive run exists. Runs split at
                // gaps, so a CSV exception between runs is never skipped.
                let end = old.nth(run.last.abs_diff(run.first) as usize);
                debug_assert_eq!(end.map(|(&r, _)| r), Some(Region(run.x, run.last)));
            } else {
                for z in run.first..=run.last {
                    next.push((Region(run.x, z), StoredMask::FULL));
                }
            }
        }
        next.extend(old.map(|(&r, m)| (r, m.clone())));
        debug_assert_eq!(next.len(), size);
        next.into_iter().collect()
    }

    /// Bulk-load in order. Rebuilding is cheaper than separate tree searches
    /// and a potential copy-on-write clone for each broad sweep.
    pub(super) fn merged(&self, base: &Selection) -> Selection {
        if self.partial.len() == 0 {
            return Selection {
                inverted: base.inverted,
                regions: self.merge_full(base),
            };
        }
        let mut old = base.regions.iter().peekable();
        let mut next = Vec::with_capacity(base.regions.len().abs_diff(self.len));
        for (r, bits) in self.iter() {
            while let Some((&key, mask)) = old.next_if(|(key, _)| **key < r) {
                next.push((key, mask.clone()));
            }
            if let Some((_, before)) = old.next_if(|(key, _)| **key == r) {
                if **before != *bits {
                    next.push((r, xor(before, bits).into()));
                }
            } else {
                next.push((r, (*bits).into()));
            }
        }
        next.extend(old.map(|(&r, m)| (r, m.clone())));
        Selection {
            inverted: base.inverted,
            regions: next.into_iter().collect(),
        }
    }
}

pub(super) fn xor(before: &Mask, bits: &Mask) -> Mask {
    Mask(std::array::from_fn(|i| before.0[i] ^ bits.0[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_weights_repeated_masks_by_frequency_and_includes_whole_runs() {
        let mut changes = Changes::default();
        for z in 0..2048 {
            let mask = match z % 4 {
                0 => Mask::FULL,
                1 => Mask([1; 16]),
                _ => Mask([7; 16]),
            };
            changes.push(Region(0, z), None, mask);
        }
        changes.trim();
        assert!(matches!(&changes.partial, Partials::Shared(s) if s.masks.len() == 2));
        assert_eq!(changes.changed_chunks(), 512 * (1024 + 16 + 2 * 48));
    }

    #[test]
    fn short_and_irregular_strokes_keep_masks_inline() {
        let mut changes = Changes::default();
        for z in 0..SAMPLE as i32 - 1 {
            changes.push(Region(0, z), None, Mask([1; 16]));
        }
        changes.trim();
        assert!(matches!(changes.partial, Partials::Plain(_)));

        let mut changes = Changes::default();
        for z in 1..=2048 {
            changes.push(Region(0, z), None, Mask([z as u64; 16]));
        }
        changes.trim();
        assert!(matches!(changes.partial, Partials::Plain(_)));
        assert!(changes.iter().all(|(r, &m)| m == Mask([r.1 as u64; 16])));
    }

    #[test]
    fn repeated_masks_keep_order_and_key_changes_when_terrain_varies() {
        let mut changes = Changes::default();
        let entries = (-1024..1024).map(|z: i32| {
            let mut mask = Mask([z.rem_euclid(4) as u64 + 1; 16]);
            if z > 0 {
                mask.0[9] = z as u64;
            }
            if z % 7 == 0 {
                mask = Mask::FULL;
            }
            (Region(-2, z), mask)
        });
        let mut base = Selection::default();
        let mut expected = Selection::default();
        for (r, mask) in entries.clone() {
            let old = if r.1 % 2 == 0 { mask } else { Mask::FULL };
            base.set_mask(r, old);
            expected.set_mask(r, xor(&old, &mask));
            changes.push(r, Some(&old), mask);
        }
        changes.trim();
        let Partials::Shared(shared) = &changes.partial else {
            panic!("expected shared edge masks");
        };
        assert_eq!(shared.lookup.capacity(), 0);
        assert_eq!(
            shared.masks.len(),
            4 + (1..1024).filter(|z| z % 7 != 0).count()
        );
        assert_eq!(
            changes.changed_chunks(),
            entries
                .clone()
                .map(|(_, m)| u64::from(m.len()))
                .sum::<u64>()
        );
        assert!(changes.iter().map(|(r, &m)| (r, m)).eq(entries));
        assert_eq!(
            changes.changed_keys(),
            base.regions.len() - expected.regions.len()
        );
        assert_eq!(changes.merged(&base), expected);
        assert_eq!(changes.merged(&expected), base);
        let mut patched = base.clone();
        changes.patch_masks(&mut patched);
        assert_eq!(patched, expected);
        changes.patch_masks(&mut patched);
        assert_eq!(patched, base);
    }

    #[test]
    fn full_columns_use_one_run_each_and_split_at_gaps_and_partial_masks() {
        let mut changes = Changes::default();
        let start = -40_000;
        let entries = (start..=40_000)
            .map(|z| (Region(-1, z), Mask::FULL))
            .chain([
                (Region(-1, 40_002), Mask::FULL),
                (Region(-1, 40_003), Mask([1; 16])),
                (Region(-1, 40_004), Mask::FULL),
                (Region(0, 40_005), Mask::FULL),
                (Region(0, i32::MAX), Mask::FULL),
            ]);
        for (r, mask) in entries.clone() {
            changes.push(r, None, mask);
        }
        assert_eq!(changes.runs.len(), 5);
        assert_eq!(changes.partial.len(), 1);
        assert_eq!(changes.len(), 80_006);
        assert!(changes.iter().map(|(r, &mask)| (r, mask)).eq(entries));
    }
}
