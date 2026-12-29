//! Sparse XOR masks shared by drag and brush history. Inverting both sides
//! leaves their XOR unchanged, so these also apply to raw CSV exceptions.
use super::{Mask, Region, Selection};
use mca_selector::selection::StoredMask;
use std::collections::BTreeMap;

struct Run {
    x: i32,
    first: i32,
    last: i32,
}

#[derive(Default)]
pub struct Changes {
    runs: Vec<Run>,
    partial: Vec<(Region, Mask)>,
    len: usize,
    partial_key_changes: usize,
}

impl Changes {
    /// Record raw CSV exceptions in increasing (x, z) order. A delta
    /// equal to the old mask removes its key, and undo recreates it.
    pub(super) fn push(&mut self, region: Region, before: Option<&Mask>, bits: Mask) {
        if bits == Mask::FULL {
            self.push_full(region);
        } else if !bits.is_empty() {
            self.partial_key_changes += usize::from(before.is_none_or(|mask| *mask == bits));
            self.len += 1;
            self.partial.push((region, bits));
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
        if self.partial.len() >= 256 {
            self.partial.shrink_to_fit();
        }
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
            partial.next().map(|(key, mask)| (*key, mask))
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
        if self.partial.is_empty() {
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
