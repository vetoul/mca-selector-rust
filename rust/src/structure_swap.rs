//! Keep stationary references at their original coordinates. Translate the
//! recorded footprint of each moved start from one immutable snapshot so
//! overlapping neighborhoods cannot move the same reference twice.
use super::{WriteProgress, maybe_open};
use crate::{
    nbt_wire::{ReferenceTable, References},
    region::LIMIT,
    relocate::Transfer,
    selection::{Region, Selection},
    structures::{canonical, packed, start_keys},
    world::World,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashSet};

type Coord = (i32, i32);
const RADIUS: i32 = 8;

struct Movement {
    from: Coord,
    to: Coord,
    keys: HashSet<String>,
}

impl Movement {
    fn destination(&self, at: Coord, key: &str) -> Option<Coord> {
        let (dx, dz) = (at.0 - self.from.0, at.1 - self.from.1);
        (dx.abs() <= RADIUS && dz.abs() <= RADIUS && self.keys.contains(key))
            .then_some((self.to.0 + dx, self.to.1 + dz))
    }
}

pub(super) struct Plan {
    updates: BTreeMap<Coord, References>,
    touched: Selection,
}

fn scan(
    world: &World,
    selection: &Selection,
    progress: &WriteProgress,
    mut visit: impl FnMut(Coord, &[u8]) -> Result<()>,
) -> Result<()> {
    let (mut raw, mut data) = (Vec::new(), Vec::new());
    for (r, mask) in world.selection_masks(selection) {
        progress.check()?;
        if mask.is_empty() {
            continue;
        }
        let mut reader = maybe_open(world, "region", r)?.context("missing terrain region")?;
        for slot in reader.scan_order(mask) {
            progress.check()?;
            let at = r.chunk(slot);
            let (_, bytes) = reader.decode_view(slot, &mut raw, &mut data)?;
            visit(at, bytes).with_context(|| format!("Reading structure links in {at:?}"))?;
        }
    }
    Ok(())
}

impl Plan {
    pub(super) fn prepare(transfer: &Transfer, progress: &WriteProgress) -> Result<Self> {
        let world = transfer.source;
        let mut moves = Vec::new();
        let mut candidates = transfer.targets.clone();
        scan(world, &transfer.targets, progress, |at, bytes| {
            let keys = start_keys(bytes)?;
            if !keys.is_empty() {
                let to = transfer.origin(at);
                for (x, z) in [at, to] {
                    for dz in -RADIUS..=RADIUS {
                        for dx in -RADIUS..=RADIUS {
                            candidates.set(x + dx, z + dz, true);
                        }
                    }
                }
                moves.push(Movement { from: at, to, keys });
            }
            Ok(())
        })?;

        let mut touched = transfer.targets.clone();
        let mut updates = BTreeMap::new();
        let mut additions = BTreeMap::<Coord, References>::new();
        // At most two 17x17 neighborhoods, with a separate aggregate limit
        // for unusually large reference arrays or structure names.
        let mut budget = LIMIT;
        scan(world, &candidates, progress, |at, bytes| {
            let mut arrays = ReferenceTable::read(bytes, &mut budget)?.arrays;
            for (name, ids) in &mut arrays {
                let key = canonical(name);
                for movement in &moves {
                    let Some(to) = movement.destination(at, &key) else {
                        continue;
                    };
                    let start = packed(movement.from);
                    let before = ids.len();
                    ids.retain(|&id| id != start);
                    if before == ids.len() {
                        continue;
                    }
                    touched.set(at.0, at.1, true);
                    let (region, slot) = Region::at(to.0, to.1);
                    if world.regions.get(&region).is_some_and(|m| m.contains(slot)) {
                        additions
                            .entry(to)
                            .or_default()
                            .entry(name.clone())
                            .or_default()
                            .push(packed(movement.to));
                        touched.set(to.0, to.1, true);
                    }
                }
            }
            if !arrays.is_empty() {
                updates.insert(at, arrays);
            }
            Ok(())
        })?;
        for (at, incoming) in additions {
            progress.check()?;
            let arrays = updates.entry(at).or_default();
            let mut names: BTreeMap<_, _> =
                arrays.keys().map(|s| (canonical(s), s.clone())).collect();
            for (name, ids) in incoming {
                let key = names.entry(canonical(&name)).or_insert(name);
                let existing = arrays.entry(key.clone()).or_default();
                for id in ids {
                    if !existing.contains(&id) {
                        existing.push(id);
                    }
                }
            }
        }
        updates.retain(|&(x, z), _| touched.contains(x, z));
        Ok(Self { updates, touched })
    }

    pub(super) fn touches(&self, r: Region) -> bool {
        self.touched.regions.contains_key(&r)
    }

    pub(super) fn contains(&self, (x, z): Coord) -> bool {
        self.touched.contains(x, z)
    }

    pub(super) fn apply(&self, at: Coord, data: &mut Vec<u8>) -> Result<bool> {
        let mut budget = LIMIT;
        let slot = ReferenceTable::read(data, &mut budget)?;
        slot.replace(data, self.updates.get(&at).unwrap_or(&References::new()))
    }
}
