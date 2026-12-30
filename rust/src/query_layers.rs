//! A Java selection CSV can include coordinates without terrain. Load the
//! other Anvil layers lazily and share each reader with the terrain scan.
use super::{Mask, Op, Phase, Reader, Record, Region, ScanWorld, Test};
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
    ) -> Result<(u8, super::Fields)> {
        let (method, fields) = self
            .decode_view(slot, buf, out)
            .map(|(method, data)| (method, super::Fields::read(data)))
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
    Vacant(&'a Mask),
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
            visits: Visits::Vacant(within),
            file: None,
        }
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
                    Visits::Vacant(within) => file.reader(within),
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
        let scalar_reads = lone_script.is_some_and(|p| p.scalar_reads());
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
                    rec.entities =
                        Some(crate::script::read_root(bytes, scalar_reads).with_context(location)?);
                }
            }
            if self.needs.poi
                && let Some(reader) = poi.get(i)?
            {
                let (method, bytes) = reader.filter_data(i, &mut buf, &mut data)?;
                rec.poi = Some(
                    crate::script::read_root(bytes, scalar_reads)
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
