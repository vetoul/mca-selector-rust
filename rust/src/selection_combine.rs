//! Combine region masks without expanding inverted selections or cloning
//! the map that is still displayed and may be needed for undo.
use super::{Combine, Mask, Region, Selection, StoredMask};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

type Regions = BTreeMap<Region, StoredMask>;

impl Selection {
    pub fn combine(&self, incoming: Self, mode: Combine) -> Self {
        self.combine_while(incoming, mode, || true)
            .expect("unconditional selection merge")
    }

    /// Cancelling a filter or CSV import discards the unpublished result.
    pub fn combine_while(
        &self,
        mut incoming: Self,
        mode: Combine,
        active: impl Fn() -> bool,
    ) -> Result<Self> {
        ensure!(active(), "Selection merge cancelled");
        if mode == Combine::Replace {
            return Ok(incoming);
        }

        // Express subtraction as A & !B, addition as !(!A & !B).
        // In the inner intersection, an inverted input has all bits set
        // outside its map, so keys unique to the *other* map survive.
        let add = mode == Combine::Add;
        let left = self.inverted ^ add;
        let right = incoming.inverted ^ (add || mode == Combine::Subtract);
        incoming.inverted = (left && right) ^ add;

        let base = &self.regions;
        let other = &mut incoming.regions;
        match (left, right) {
            (false, false) if base.len() <= other.len() / 8 => {
                let mut common = Vec::new();
                for (&key, value) in base {
                    ensure!(active(), "Selection merge cancelled");
                    if let Some(found) = other.get(&key) {
                        let bits = value.intersect(**found);
                        if !bits.is_empty() {
                            common.push((key, StoredMask::from(bits)));
                        }
                    }
                }
                *other = common.into_iter().collect();
            }
            (true, _) if base.len() <= other.len() / 8 => {
                // A few additions or exclusions in a much larger import.
                for (&key, value) in base {
                    ensure!(active(), "Selection merge cancelled");
                    if right {
                        incoming.union_raw(key, **value);
                    } else if let Some(found) = incoming.regions.get_mut(&key) {
                        let bits = found.intersect(value.inverted());
                        if !store(found, bits) {
                            incoming.regions.remove(&key);
                        }
                    }
                }
            }
            (_, false) => restrict(other, base, left, &active)?,
            (_, true) => {
                *other = merge(base, std::mem::take(other), left, &active)?;
            }
        }
        ensure!(active(), "Selection merge cancelled");
        Ok(incoming)
    }

    pub fn clip(&mut self, limit: &Selection) {
        *self = limit.combine(std::mem::take(self), Combine::Intersect);
    }
}

/// Keep existing partial-mask storage, but release it when a result
/// becomes a whole region. Empty results never enter the returned map.
fn store(slot: &mut StoredMask, bits: Mask) -> bool {
    if bits.is_empty() {
        return false;
    }
    if bits == Mask::FULL {
        *slot = StoredMask::FULL;
    } else {
        slot.replace(bits);
    }
    true
}

// Only incoming keys can survive. Restrict them in place, using point
// lookups for sparse inputs and a single ordered scan for similar sizes.
fn restrict(
    other: &mut Regions,
    base: &Regions,
    exclude: bool,
    active: impl Fn() -> bool,
) -> Result<()> {
    let sparse = other.len() <= base.len() / 8;
    let mut keys = base.iter().peekable();
    let mut cancelled = false;
    other.retain(|key, slot| {
        if cancelled || !active() {
            cancelled = true;
            return true;
        }
        let found = if sparse {
            base.get(key)
        } else {
            while keys.next_if(|(r, _)| *r < key).is_some() {
                if !active() {
                    cancelled = true;
                    return true;
                }
            }
            keys.next_if(|(r, _)| *r == key).map(|(_, value)| value)
        };
        let Some(found) = found else {
            return exclude;
        };
        let bits = if exclude { found.inverted() } else { **found };
        let result = slot.intersect(bits);
        store(slot, result)
    });
    ensure!(!cancelled, "Selection merge cancelled");
    Ok(())
}

// All keys unique to the base must be included. Merge in order so a
// subtraction can discard entire regions before allocating their masks.
fn merge(
    base: &Regions,
    other: Regions,
    union: bool,
    active: impl Fn() -> bool,
) -> Result<Regions> {
    let mut rows = Vec::with_capacity(base.len().saturating_sub(other.len()));
    let mut keys = base.iter().peekable();
    for (key, mut slot) in other {
        ensure!(active(), "Selection merge cancelled");
        while let Some((&r, value)) = keys.next_if(|(r, _)| **r < key) {
            ensure!(active(), "Selection merge cancelled");
            rows.push((r, value.clone()));
        }
        if let Some((_, value)) = keys.next_if(|(r, _)| **r == key) {
            let bits = if union {
                value.union(*slot)
            } else {
                value.intersect(slot.inverted())
            };
            if store(&mut slot, bits) {
                rows.push((key, slot));
            }
        } else if union {
            rows.push((key, slot));
        }
    }
    for (&r, value) in keys {
        ensure!(active(), "Selection merge cancelled");
        rows.push((r, value.clone()));
    }
    Ok(rows.into_iter().collect())
}
