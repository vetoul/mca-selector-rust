//! Repair links across an import boundary without moving neighboring terrain.
//! Work on the effective destination mask (after clipping and overwrite
//! protection). All lookups refer to the two immutable input worlds.
use super::{maybe_open, structure_delete};
use crate::{
    nbt_wire::{ReferenceTable, References},
    region::{LIMIT, Reader},
    relocate::Transfer,
    selection::{Mask, Region},
    structures::{canonical, packed, start_keys},
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::Entry};

type Coord = (i32, i32);

/// Each writer handles one destination region at a time. Even when the
/// selection spans millions of chunks, a lookup can reach only eight chunks
/// past that region's edges. Don't retain decoded terrain or a world-wide map.
pub(super) struct Links<'a> {
    transfer: &'a Transfer<'a>,
    pub affected: Mask,
    files: HashMap<Region, Option<Reader>>,
    starts: HashMap<Coord, HashSet<String>>,
    remaining: usize,
    raw: Vec<u8>,
    data: Vec<u8>,
}

fn nearby(at: Coord, id: i64) -> Option<Coord> {
    let p = (id as i32, (id >> 32) as i32);
    let radius = structure_delete::RADIUS as u32;
    (at.0.abs_diff(p.0) <= radius && at.1.abs_diff(p.1) <= radius).then_some(p)
}

impl<'a> Links<'a> {
    pub fn new(transfer: &'a Transfer<'a>, region: Region, terrain: Mask) -> Self {
        let targets = &transfer.targets;
        let incoming = targets.mask(region);
        let kept = terrain.intersect(incoming.inverted());
        let neighbors = structure_delete::boundary(&targets.regions, targets, region, kept);
        // Partial merges already reconcile both sets of links inside the
        // selection using the surviving structure pieces.
        let affected = if transfer.structures.is_some() {
            neighbors
        } else {
            neighbors.union(incoming)
        };
        Self {
            transfer,
            affected,
            files: HashMap::new(),
            starts: HashMap::new(),
            remaining: 2 * 1024 * 1024,
            raw: Vec::new(),
            data: Vec::new(),
        }
    }

    fn source(&mut self, (x, z): Coord) -> Result<Option<&[u8]>> {
        let (r, slot) = Region::at(x, z);
        let reader = match self.files.entry(r) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(maybe_open(self.transfer.source, "region", r)?),
        };
        let Some(file) = reader.as_mut().filter(|f| f.mask.contains(slot)) else {
            return Ok(None);
        };
        let (_, bytes) = file.decode_view(slot, &mut self.raw, &mut self.data)?;
        Ok(Some(bytes))
    }

    fn imported(&mut self, at: Coord, key: &str) -> Result<bool> {
        if !self.transfer.targets.contains(at.0, at.1) {
            return Ok(false);
        }
        let source = self.transfer.origin(at);
        if let Some(plan) = &self.transfer.structures {
            return Ok(plan.imports(packed(source), key));
        }
        if let Some(keys) = self.starts.get(&source) {
            return Ok(keys.contains(key));
        }
        let keys = start_keys(
            self.source(source)?
                .context("missing imported start chunk")?,
        )?;
        let active = keys.contains(key);
        let cost = 128 + keys.iter().map(|name| name.len() + 64).sum::<usize>();
        if let Some(left) = self.remaining.checked_sub(cost) {
            self.remaining = left;
            self.starts.insert(source, keys);
        }
        Ok(active)
    }

    /// A full paste has already translated the source arrays. Retain links
    /// to starts that came along, then restore links from the old destination
    /// to stationary starts. Long-range modded links follow normal paste rules.
    pub fn target(&mut self, at: Coord, data: &mut Vec<u8>, old: Option<&[u8]>) -> Result<bool> {
        let mut budget = LIMIT;
        let table = ReferenceTable::read(data, &mut budget)?;
        let mut next = References::new();
        for (name, ids) in &table.arrays {
            let key = canonical(name);
            let mut kept = Vec::with_capacity(ids.len());
            for &id in ids {
                if let Some(start) = nearby(at, id)
                    && !self.imported(start, &key)?
                {
                    continue;
                }
                kept.push(id);
            }
            next.insert(name.clone(), kept);
        }
        if let Some(bytes) = old {
            let existing = ReferenceTable::read(bytes, &mut budget)?;
            merge(&mut next, existing.arrays, |_, id| {
                Ok(nearby(at, id)
                    .filter(|&(x, z)| !self.transfer.targets.contains(x, z))
                    .map(|_| id))
            })?;
        }
        table.replace(data, &next)
    }

    /// No source terrain is copied here. Match an existing neighbor to its
    /// source counterpart by relative position and copy only verified links.
    pub fn neighbor(&mut self, at: Coord, data: &mut Vec<u8>) -> Result<bool> {
        let mut budget = LIMIT;
        let table = ReferenceTable::read(data, &mut budget)?;
        let mut next = table.arrays.clone();
        for (name, ids) in &mut next {
            let key = canonical(name);
            ids.retain(|&id| {
                let Some((x, z)) = nearby(at, id) else {
                    return true;
                };
                if let Some(plan) = &self.transfer.structures {
                    !plan.removes(id, &key)
                } else {
                    !self.transfer.targets.contains(x, z)
                }
            });
        }
        let from = self.transfer.origin(at);
        if let Some(bytes) = self.source(from)? {
            let source = ReferenceTable::read(bytes, &mut budget)?;
            merge(&mut next, source.arrays, |key, id| {
                let Some((x, z)) = nearby(from, id) else {
                    return Ok(None);
                };
                let start = (at.0 + (x - from.0), at.1 + (z - from.1));
                Ok(self.imported(start, key)?.then(|| packed(start)))
            })?;
        }
        table.replace(data, &next)
    }
}

fn merge(
    out: &mut References,
    incoming: References,
    mut map: impl FnMut(&str, i64) -> Result<Option<i64>>,
) -> Result<()> {
    let mut names: BTreeMap<_, _> = out.keys().map(|s| (canonical(s), s.clone())).collect();
    for (name, ids) in incoming {
        let key = canonical(&name);
        let name = names.entry(key.clone()).or_insert(name);
        for id in ids {
            if let Some(link) = map(&key, id)? {
                let entries = out.entry(name.clone()).or_default();
                if !entries.contains(&link) {
                    entries.push(link);
                }
            }
        }
    }
    Ok(())
}
