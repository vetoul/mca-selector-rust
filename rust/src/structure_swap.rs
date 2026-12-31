//! Keep stationary references at their original coordinates. Translate the
//! recorded footprint of each moved start from one immutable snapshot so
//! overlapping neighborhoods cannot move the same reference twice.
use super::{LinkScope, WriteProgress, maybe_open, structure_delete::RADIUS, structure_import};
use crate::{
    nbt_wire::{ReferenceTable, References},
    region::LIMIT,
    relocate::Transfer,
    selection::{Mask, Region, Selection},
    structures::{canonical, packed, start_keys},
    world::World,
};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Mutex,
};

type Coord = (i32, i32);

struct Movement {
    from: Coord,
    to: Coord,
    keys: HashSet<String>,
}

impl Movement {
    fn matches(&self, scope: LinkScope, at: Coord, key: &str) -> bool {
        scope.includes(at, self.from) && self.keys.contains(key)
    }
}

/// Only the two swapped slots lose their original reference tables when
/// terrain moves. Resolve every other slot from its original bytes at write
/// time so unrelated references never accumulate during a dimension scan.
pub(super) struct Plan {
    scope: LinkScope,
    moves: Vec<Movement>,
    originals: BTreeMap<Coord, References>,
    changes: Changes,
}

struct Addition {
    source: (Region, u32),
    name: String,
    id: i64,
}

struct Changes {
    touched: Selection,
    additions: BTreeMap<Coord, Vec<Addition>>,
    remaining: usize,
}

impl Changes {
    fn record(
        &mut self,
        transfer: &Transfer,
        at: Coord,
        sector: u32,
        name: &str,
        movement: &Movement,
    ) -> Result<()> {
        // Allow for a donor and receiver mask, two map nodes and an ID.
        self.remaining = self
            .remaining
            .checked_sub(768 + name.len())
            .context("structure reference changes exceed memory budget")?;
        self.touched.set(at.0, at.1, true);
        let to = (
            at.0 + (movement.to.0 - movement.from.0),
            at.1 + (movement.to.1 - movement.from.1),
        );
        // Resolve occupancy after the move from the immutable input mask.
        if transfer.source.has_chunk(transfer.origin(to)) {
            self.additions.entry(to).or_default().push(Addition {
                source: (Region::at(at.0, at.1).0, sector),
                name: name.to_owned(),
                id: packed(movement.to),
            });
            self.touched.set(to.0, to.1, true);
        }
        Ok(())
    }
}

fn scan(
    world: &World,
    r: Region,
    mask: Mask,
    progress: &WriteProgress,
    mut visit: impl FnMut(Coord, u32, &[u8]) -> Result<()>,
) -> Result<()> {
    progress.check()?;
    if mask.is_empty() {
        return Ok(());
    }
    let (mut raw, mut data) = (Vec::new(), Vec::new());
    let mut reader = maybe_open(world, "region", r)?.context("missing terrain region")?;
    for slot in reader.scan_order(mask) {
        progress.check()?;
        let at = r.chunk(slot);
        let sector = reader.slots[slot].sector;
        let (_, bytes) = reader.decode_view(slot, &mut raw, &mut data)?;
        visit(at, sector, bytes).with_context(|| format!("Reading structure links in {at:?}"))?;
    }
    Ok(())
}

impl Plan {
    pub(super) fn prepare(
        transfer: &Transfer,
        scope: LinkScope,
        progress: &WriteProgress,
    ) -> Result<Self> {
        let world = transfer.source;
        let mut moves = Vec::new();
        let mut originals = BTreeMap::new();
        let mut remaining = LIMIT;
        for (r, mask) in world.selection_masks(&transfer.targets) {
            scan(world, r, mask, progress, |at, sector, bytes| {
                let keys = start_keys(bytes)?;
                if !keys.is_empty() {
                    moves.push(Movement {
                        from: at,
                        to: transfer.origin(at),
                        keys,
                    });
                }
                originals.insert(
                    at,
                    (sector, ReferenceTable::read(bytes, &mut remaining)?.arrays),
                );
                Ok(())
            })?;
        }

        let changes = Mutex::new(Changes {
            touched: transfer.targets.clone(),
            additions: BTreeMap::new(),
            remaining,
        });
        let record = |at: Coord, sector: u32, arrays: &References| -> Result<()> {
            for (name, ids) in arrays {
                let key = canonical(name);
                for movement in &moves {
                    if movement.matches(scope, at, &key) && ids.contains(&packed(movement.from)) {
                        changes
                            .lock()
                            .unwrap()
                            .record(transfer, at, sector, name, movement)?;
                    }
                }
            }
            Ok(())
        };
        for (&at, (sector, arrays)) in &originals {
            record(at, *sector, arrays)?;
        }
        if !moves.is_empty() {
            let mut candidates = Selection::default();
            if scope == LinkScope::Dimension {
                candidates.inverted = true;
            } else {
                for &(x, z) in originals.keys() {
                    for dz in -RADIUS..=RADIUS {
                        for dx in -RADIUS..=RADIUS {
                            candidates.set(x + dx, z + dz, true);
                        }
                    }
                }
            }
            world
                .selection_masks(&candidates)
                .par_bridge()
                .try_for_each(|(r, mask)| {
                    let others = mask.intersect(transfer.targets.mask(r).inverted());
                    scan(world, r, others, progress, |at, sector, bytes| {
                        let mut budget = LIMIT;
                        record(
                            at,
                            sector,
                            &ReferenceTable::read(bytes, &mut budget)?.arrays,
                        )
                    })
                })?;
        }
        // Only the scan needs sector numbers. A vacant receiver has no
        // stationary references, so it must not inherit the donor's links.
        let mut originals: BTreeMap<_, _> = originals
            .into_iter()
            .map(|(at, (_, arrays))| (at, arrays))
            .collect();
        if let Some([_, to]) = transfer.moved_chunk() {
            originals.entry(to).or_default();
        }
        let mut changes = changes.into_inner().unwrap();
        // Preserve the original region and sector traversal order even when
        // overlapping footprints arrived from different scan workers.
        for entries in changes.additions.values_mut() {
            entries.sort_by_key(|entry| entry.source);
        }
        Ok(Self {
            scope,
            moves,
            originals,
            changes,
        })
    }

    pub(super) fn touches(&self, r: Region) -> bool {
        self.changes.touched.regions.contains_key(&r)
    }

    pub(super) fn contains(&self, (x, z): Coord) -> bool {
        self.changes.touched.contains(x, z)
    }

    pub(super) fn apply(&self, at: Coord, data: &mut Vec<u8>) -> Result<bool> {
        let mut budget = LIMIT;
        let slot = ReferenceTable::read(data, &mut budget)?;
        let mut next = self.originals.get(&at).unwrap_or(&slot.arrays).clone();
        for (name, ids) in &mut next {
            let key = canonical(name);
            for movement in &self.moves {
                if movement.matches(self.scope, at, &key) {
                    ids.retain(|&id| id != packed(movement.from));
                }
            }
        }
        if let Some(entries) = self.changes.additions.get(&at) {
            let mut incoming = References::new();
            for entry in entries {
                incoming
                    .entry(entry.name.clone())
                    .or_default()
                    .push(entry.id);
            }
            structure_import::merge(&mut next, incoming, |_, id| Ok(Some(id)))?;
        }
        slot.replace(data, &next)
    }
}
