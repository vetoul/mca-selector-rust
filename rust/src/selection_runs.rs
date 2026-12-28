//! Sparse XOR masks shared by drag and brush history. Inverting both sides
//! leaves their XOR unchanged, so these also apply to raw CSV exceptions.
use super::{Mask, Region, Selection};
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
}

impl Changes {
    /// Call once per region in increasing (x, z) order.
    pub(super) fn push(&mut self, region: Region, bits: Mask) {
        if bits.is_empty() {
            return;
        }
        if bits == Mask::FULL {
            self.push_full(region);
        } else {
            self.len += 1;
            self.partial.push((region, bits));
        }
    }

    pub(super) fn push_full(&mut self, Region(x, z): Region) {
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
    fn merge_full(&self, base: &Selection) -> BTreeMap<Region, Mask> {
        let first = &self.runs[0];
        if base.regions.contains_key(&Region(first.x, first.first)) {
            if base.regions.len() == self.len {
                return Default::default();
            }
            let mut runs = self.runs.iter().peekable();
            let mut kept = Vec::with_capacity(base.regions.len() - self.len);
            for (&r, &m) in &base.regions {
                while runs.next_if(|run| Region(run.x, run.last) < r).is_some() {}
                if runs.peek().is_none_or(|run| Region(run.x, run.first) > r) {
                    kept.push((r, m));
                }
            }
            return kept.into_iter().collect();
        }
        let mut filled = Vec::with_capacity(base.regions.len() + self.len);
        let mut old = base.regions.iter().peekable();
        for run in &self.runs {
            let start = Region(run.x, run.first);
            while let Some((&r, &m)) = old.next_if(|(key, _)| **key < start) {
                filled.push((r, m));
            }
            for z in run.first..=run.last {
                filled.push((Region(run.x, z), Mask::FULL));
            }
        }
        filled.extend(old.map(|(&r, &m)| (r, m)));
        filled.into_iter().collect()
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
            while let Some((&key, &mask)) = old.next_if(|(key, _)| **key < r) {
                next.push((key, mask));
            }
            if let Some((_, before)) = old.next_if(|(key, _)| **key == r) {
                if before != bits {
                    next.push((r, xor(before, bits)));
                }
            } else {
                next.push((r, *bits));
            }
        }
        next.extend(old.map(|(&r, &m)| (r, m)));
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
            changes.push(r, mask);
        }
        assert_eq!(changes.runs.len(), 5);
        assert_eq!(changes.partial.len(), 1);
        assert_eq!(changes.len(), 80_006);
        assert!(changes.iter().map(|(r, &mask)| (r, mask)).eq(entries));
    }
}
