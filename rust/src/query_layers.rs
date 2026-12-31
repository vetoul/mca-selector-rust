//! A Java selection CSV can include coordinates without terrain. Load the
//! other Anvil layers lazily and share each reader with the terrain scan.
use super::{EntityLists, Mask, Op, Phase, Reader, Record, Region, ScanWorld, Test};
use anyhow::{Context, Result};
use std::{collections::BTreeSet, fmt, path::PathBuf};

/// A failed search read. Chunk coordinates come from the location table,
/// even when the payload is missing or its NBT coordinates are wrong.
#[derive(Debug)]
pub struct ChunkReadError {
    pub chunk: (i32, i32),
    slot: usize,
    region: PathBuf,
    external: Option<PathBuf>,
}

impl fmt::Display for ChunkReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (x, z) = self.chunk;
        write!(
            f,
            "chunk {x},{z} in {} (slot {})",
            self.region.display(),
            self.slot
        )?;
        if let Some(path) = &self.external {
            write!(f, ", external payload {}", path.display())?;
        }
        Ok(())
    }
}

impl Reader {
    // Build paths only on the error branch. The region reader reports its
    // own external file errors before a method byte is available here.
    #[cold]
    pub(super) fn chunk_error(&self, slot: usize, method: u8) -> ChunkReadError {
        ChunkReadError {
            chunk: self.pos.chunk(slot),
            slot,
            region: self.path.clone(),
            external: (method & 128 != 0).then(|| self.external(slot)),
        }
    }

    pub(super) fn filter_method(&mut self, slot: usize) -> Result<u8> {
        self.compression(slot)
            .with_context(|| self.chunk_error(slot, 0))
    }

    pub(super) fn filter_data<'a>(
        &mut self,
        slot: usize,
        buf: &mut Vec<u8>,
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        self.decode_into(slot, buf, out)
            .with_context(|| self.chunk_error(slot, 0))
    }

    #[inline]
    pub(super) fn filter_fields(
        &mut self,
        slot: usize,
        buf: &mut Vec<u8>,
        out: &mut Vec<u8>,
        fields: &mut super::Fields,
    ) -> Result<u8> {
        let (method, ()) = self.project(slot, buf, out, |bytes| fields.read_into(bytes))?;
        Ok(method)
    }

    #[inline]
    fn project<T>(
        &mut self,
        slot: usize,
        buf: &mut Vec<u8>,
        out: &mut Vec<u8>,
        read: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<(u8, T)> {
        let (method, fields) = self
            .decode_view(slot, buf, out)
            .map(|(method, data)| (method, read(data)))
            .with_context(|| self.chunk_error(slot, 0))?;
        Ok((
            method,
            fields.with_context(|| self.chunk_error(slot, method))?,
        ))
    }
}

pub(super) fn extra_regions(world: ScanWorld<'_>) -> BTreeSet<Region> {
    world
        .revision
        .sidecar_regions()
        .filter(|r| !world.revision.has_region("region", *r))
        .collect()
}

enum Visits<'a> {
    Slots(&'a Mask),
    Terrain(&'a [u16]),
}

pub(super) struct Sidecar<'a> {
    world: ScanWorld<'a>,
    region: Region,
    name: &'static str,
    visits: Visits<'a>,
    file: Option<Option<Reader>>,
}

impl<'a> Sidecar<'a> {
    pub(super) fn new(
        world: ScanWorld<'a>,
        region: Region,
        name: &'static str,
        within: &'a Mask,
    ) -> Self {
        Self {
            world,
            region,
            name,
            visits: Visits::Slots(within),
            file: None,
        }
    }

    /// Keep only the slots that need a separate live list. A region may
    /// contain both embedded and separate storage, and the two files can
    /// have unrelated physical orders. No terrain payload survives the pass.
    pub(super) fn scan_live(
        mut self,
        mut terrain: Reader,
        pending: &'a Mask,
        names: bool,
        check: impl Fn() -> Result<()>,
        mut visit: impl FnMut(usize, i32, EntityLists) -> Result<()>,
    ) -> Result<()> {
        let (mut buf, mut nbt) = (Vec::new(), Vec::new());
        let mut deferred = Mask::default();
        // Size a newly opened reader for the slots left after header filters.
        self.visits = Visits::Slots(pending);
        for i in terrain.scan_order(*pending) {
            check()?;
            let (_, lists) = terrain.project(i, &mut buf, &mut nbt, |data| {
                EntityLists::terrain(data, names)
            })?;
            // Unversioned chunks prefer a separate record if present.
            // Keep the original empty-list and placeholder rules otherwise.
            if lists.accepts_sidecar() && self.get(i)?.is_some() {
                deferred.set(i, true);
            } else {
                visit(i, terrain.slots[i].epoch_seconds(), lists)?;
            }
        }
        if let Some(Some(mut reader)) = self.file
            && !deferred.is_empty()
        {
            let order = reader.selected_slots(deferred);
            reader.plan_layer_reads(&order);
            for i in order.into_iter().map(usize::from) {
                check()?;
                let (_, lists) = reader.project(i, &mut buf, &mut nbt, |data| {
                    EntityLists::sidecar(data, names)
                })?;
                visit(i, terrain.slots[i].epoch_seconds(), lists)?;
            }
        }
        Ok(())
    }

    // Keep the reader lazy. A vacant-slot query may already have opened it
    // for an orphan record, in which case reuse that handle and buffer.
    pub(super) fn follow_terrain(&mut self, order: &'a [u16]) {
        self.visits = Visits::Terrain(order);
        if let Some(Some(reader)) = &mut self.file {
            reader.plan_layer_reads(order);
        }
    }

    fn open(&mut self) -> Result<Option<&mut Reader>> {
        if self.file.is_none() {
            let reader = if self.world.revision.has_region(self.name, self.region) {
                let file = crate::region::ScanFile::open(
                    self.world.layers.dir(self.name),
                    self.region,
                    false,
                )?;
                Some(match self.visits {
                    Visits::Slots(within) => file.reader(within),
                    Visits::Terrain(order) => file.reader_in_order(order),
                })
            } else {
                None
            };
            self.file = Some(reader);
        }
        Ok(self.file.as_mut().and_then(Option::as_mut))
    }

    pub(super) fn get(&mut self, i: usize) -> Result<Option<&mut Reader>> {
        Ok(self.open()?.filter(|file| file.mask.contains(i)))
    }

    pub(super) fn add_method(&mut self, i: usize, rec: &mut Record<'_>) -> Result<()> {
        if let Some(file) = self.get(i)? {
            let method = file.filter_method(i)?;
            if rec.method == 0 {
                rec.method = method;
            } else if rec.method != method {
                rec.mixed = true;
            }
        }
        Ok(())
    }
}

impl super::Expr {
    /// Without terrain, Java treats some missing numbers as zero and others
    /// (including xPos) as absent even for !=. An entity or POI record may
    /// still decide the answer at this coordinate.
    pub(super) fn vacant(
        &self,
        x: i32,
        z: i32,
        available: Phase,
        extra: Option<&Record>,
        limited: bool,
    ) -> Result<Option<bool>> {
        self.resolve(&|_, test| {
            Ok(match test {
                Test::Entities(op, _) => (available == Phase::Full)
                    .then(|| extra.map_or(matches!(op, Op::Ne | Op::None), |r| test.matches(r))),
                Test::Number(field, op, value) if field == "#entities" => (available
                    == Phase::Full)
                    .then(|| extra.map_or_else(|| op.compare(0, *value), |r| test.matches(r))),
                Test::Number(field, op @ (Op::Eq | Op::Ne), _) if field == "compression" => {
                    (available >= Phase::Compression)
                        .then(|| extra.map_or(*op == Op::Ne, |r| test.matches(r)))
                }
                Test::Custom { equal, program, .. } => (available == Phase::Full).then(|| {
                    *equal
                        == program.test_vacant(
                            extra.and_then(|r| r.entities.as_ref()),
                            extra.and_then(|r| r.poi.as_ref()),
                            (x, z),
                            limited,
                        )
                }),
                // Java tests player membership only for a present terrain record.
                Test::Player(on, _) => Some(!on),
                Test::Stages(stages) => Some(stages.matches(0)),
                Test::ExactStatus(equal, _) => Some(!equal),
                Test::Names(_, op, _) | Test::Biomes(op, _) | Test::Blocks(op, _) => {
                    Some(matches!(op, Op::Ne | Op::None))
                }
                Test::Number(field, op, value) => Some(match field.as_str() {
                    "border" => op.compare(9, *value),
                    "inhabitedtime" | "lastupdate" | "lightpopulated" | "#tileentities"
                    | "#protoentities" => op.compare(0, *value),
                    _ => false,
                }),
                Test::Circle(..) | Test::Rectangle(..) | Test::Selection(..) => {
                    Some(test.position(x, z))
                }
            })
        })
    }
}

impl super::Query {
    /// Resolve coordinates before opening sidecars. With no position filter
    /// a single evaluation can decide the entire mask at once.
    fn classify_vacant(
        &self,
        pos: Region,
        mask: Mask,
        result: &mut Mask,
        phase: Phase,
        limited: bool,
    ) -> Result<Mask> {
        if mask.is_empty() {
            return Ok(mask);
        }
        if !self.needs.positions {
            return match self.expr.vacant(0, 0, phase, None, limited)? {
                None => Ok(mask),
                Some(hit) => {
                    if hit {
                        *result = mask;
                    }
                    Ok(Mask::default())
                }
            };
        }
        let mut pending = mask;
        for i in mask.indices() {
            let (x, z) = pos.chunk(i);
            if let Some(hit) = self.expr.vacant(x, z, phase, None, limited)? {
                result.set(i, hit);
                pending.set(i, false);
            }
        }
        Ok(pending)
    }

    pub(super) fn vacant_slots(
        &self,
        mask: Mask,
        entities: &mut Sidecar<'_>,
        poi: &mut Sidecar<'_>,
        limited: bool,
        check: impl Fn() -> Result<()>,
    ) -> Result<Mask> {
        let pos = entities.region;
        let mut result = Mask::default();
        let pending = self.classify_vacant(pos, mask, &mut result, Phase::Position, limited)?;
        if pending.is_empty() {
            return Ok(result);
        }
        let methods = self.needs.layer_methods;
        let counts = self.needs.entities && (self.needs.counts || self.needs.entity_names);
        let lone_script = match &self.expr {
            super::Expr::Test(_, Test::Custom { program, .. }) => Some(program),
            _ => None,
        };
        // Most sparse slots have no records in any layer. A simple filter
        // without coordinate reads only needs to evaluate those once. Each
        // referenced sidecar record still needs a separate checked read.
        let per_slot = self.needs.script && !lone_script.is_some_and(|p| p.uniform_vacant());
        let sidecar_input = lone_script.map(|p| p.sidecar_input()).unwrap_or_default();
        let script_entities = self.needs.script && self.needs.entities;
        let mut individual = if per_slot { pending } else { Mask::default() };
        if !per_slot
            && (counts || methods || script_entities)
            && let Some(file) = entities.open()?
        {
            individual = file.mask;
        }
        if !per_slot
            && (methods || self.needs.poi)
            && let Some(file) = poi.open()?
        {
            individual = individual.union(file.mask);
        }
        self.classify_vacant(
            pos,
            pending.intersect(individual.inverted()),
            &mut result,
            Phase::Full,
            limited,
        )?;
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        for i in pending.intersect(individual).indices() {
            check()?;
            let (x, z) = pos.chunk(i);
            let mut rec = Record::empty(entities.world, x, z);
            if methods {
                entities.add_method(i, &mut rec)?;
                poi.add_method(i, &mut rec)?;
                if (counts || self.needs.script)
                    && let Some(hit) =
                        self.expr
                            .vacant(x, z, Phase::Compression, Some(&rec), limited)?
                {
                    result.set(i, hit);
                    continue;
                }
            }
            if (counts || script_entities)
                && let Some(reader) = entities.get(i)?
            {
                let (method, bytes) = reader.filter_data(i, &mut buf, &mut data)?;
                let location = || reader.chunk_error(i, method);
                if counts {
                    rec.lists = Some(
                        crate::entity_lists::EntityLists::sidecar(bytes, self.needs.entity_names)
                            .with_context(location)?,
                    );
                }
                if script_entities {
                    rec.entities = Some(sidecar_input.read(bytes).with_context(location)?);
                }
            }
            if self.needs.poi
                && let Some(reader) = poi.get(i)?
            {
                let (method, bytes) = reader.filter_data(i, &mut buf, &mut data)?;
                rec.poi = Some(
                    sidecar_input
                        .read(bytes)
                        .with_context(|| reader.chunk_error(i, method))?,
                );
            }
            result.set(
                i,
                self.expr
                    .vacant(x, z, Phase::Full, Some(&rec), limited)?
                    .context("missing sidecar filter data")?,
            );
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::{Writer, encode};
    use crate::world::World;
    use fastnbt::nbt;

    #[test]
    fn live_lists_visit_each_layer_in_disk_order_with_terrain_timestamps() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let pos = Region(-1, 0);
        for dir in ["region", "entities"] {
            std::fs::create_dir(tmp.path().join(dir))?;
        }
        let mut terrain = Writer::create(&tmp.path().join("region").join(pos.name()))?;
        for (i, version) in [(9, 3465), (7, 2680), (6, 2681), (4, 0), (3, 3465), (1, 0)] {
            let tag = nbt!({"DataVersion": version, "Entities": [{"id":"pig"}]});
            terrain.push(
                i,
                (i as i32 - 5) as u32,
                &encode(&fastnbt::to_bytes(&tag)?)?,
            )?;
        }
        terrain.finish()?;
        let mut side = Writer::create(&tmp.path().join("entities").join(pos.name()))?;
        // Slot 7 still uses the embedded list. Its stale sidecar and the
        // orphan in slot 5 must never reach the occupied record decoder.
        for i in [4, 5, 6, 7, 9] {
            let record = if i == 5 || i == 7 {
                encode(b"invalid NBT")?
            } else {
                encode(&fastnbt::to_bytes(&nbt!({"Entities":[{"id":"cow"}]}))?)?
            };
            side.push(i, 999, &record)?;
        }
        side.finish()?;
        let world = World::open(tmp.path())?;
        let view = super::super::ScanInput::Indexed(&world).view();
        let file = Reader::open(&view.layers.region, pos)?;
        let pending = file.mask;
        let mut seen = Vec::new();
        Sidecar::new(view, pos, "entities", &pending).scan_live(
            file,
            &pending,
            true,
            || Ok(()),
            |i, stamp, lists| {
                assert_eq!(stamp, i as i32 - 5);
                assert_eq!(lists.entities, Some(i64::from(i != 3)));
                assert_eq!(lists.names.contains("cow"), matches!(i, 4 | 6 | 9));
                assert_eq!(lists.names.contains("pig"), matches!(i, 7 | 1));
                seen.push(i);
                Ok(())
            },
        )?;
        assert_eq!(seen, [7, 3, 1, 4, 6, 9]);
        Ok(())
    }

    #[test]
    fn live_scan_checks_cancellation_before_decoding_each_deferred_record() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let pos = Region(1, -2);
        let tag = encode(&fastnbt::to_bytes(&nbt!({"DataVersion":3465}))?)?;
        for dir in ["region", "entities"] {
            let path = tmp.path().join(dir);
            std::fs::create_dir(&path)?;
            let mut file = Writer::create(&path.join(pos.name()))?;
            if dir == "region" {
                file.push(0, 0, &tag)?;
                file.push(1, 0, &tag)?;
            } else {
                file.push(1, 0, &tag)?;
                file.push(0, 0, &encode(b"invalid NBT")?)?;
            }
            file.finish()?;
        }
        let world = World::open(tmp.path())?;
        let view = super::super::ScanInput::Indexed(&world).view();
        for cancel in [true, false] {
            let file = Reader::open(&view.layers.region, pos)?;
            let pending = file.mask;
            let visited = std::cell::Cell::new(None);
            let err = Sidecar::new(view, pos, "entities", &pending)
                .scan_live(
                    file,
                    &pending,
                    false,
                    || {
                        anyhow::ensure!(!cancel || visited.get().is_none(), "cancelled");
                        Ok(())
                    },
                    |i, _, _| {
                        assert!(visited.replace(Some(i)).is_none());
                        Ok(())
                    },
                )
                .unwrap_err();
            assert_eq!(visited.get(), Some(1));
            if cancel {
                assert_eq!(err.to_string(), "cancelled");
            } else {
                let failed = err.downcast_ref::<ChunkReadError>().unwrap();
                assert_eq!(failed.chunk, pos.chunk(0));
                assert_eq!(failed.region, view.layers.dir("entities").join(pos.name()));
            }
        }
        Ok(())
    }
}
