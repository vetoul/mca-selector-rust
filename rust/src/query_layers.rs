//! A Java selection CSV can include coordinates without terrain. Load the
//! other Anvil layers lazily and share each reader with the terrain scan.
use super::{Mask, Reader, Record, Region, World};
use anyhow::Result;
use std::collections::BTreeSet;

pub(super) fn extra_regions(world: &World) -> BTreeSet<Region> {
    world
        .revision
        .sidecar_regions()
        .filter(|r| !world.regions.contains_key(r))
        .collect()
}

pub(super) struct Sidecar<'a> {
    world: &'a World,
    region: Region,
    name: &'static str,
    file: Option<Option<Reader>>,
}

impl<'a> Sidecar<'a> {
    pub(super) fn new(world: &'a World, region: Region, name: &'static str) -> Self {
        Self {
            world,
            region,
            name,
            file: None,
        }
    }

    fn open(&mut self) -> Result<Option<&mut Reader>> {
        if self.file.is_none() {
            let reader = if self.world.revision.has_region(self.name, self.region) {
                Some(Reader::open(self.world.layers.dir(self.name), self.region)?)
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
            let method = file.compression(i)?;
            if rec.method == 0 {
                rec.method = method;
            } else if rec.method != method {
                rec.mixed = true;
            }
        }
        Ok(())
    }
}

impl super::Query {
    /// Fill ungenerated slots for CLI interchange only. Avoid walking all
    /// 1,024 slots in sparse regions when the result is known from the query.
    pub(super) fn vacant_slots(
        &self,
        mask: Mask,
        entities: &mut Sidecar<'_>,
        poi: &mut Sidecar<'_>,
        check: impl Fn() -> Result<()>,
    ) -> Result<Mask> {
        let mut result = Mask::default();
        if mask.is_empty() {
            return Ok(result);
        }
        let pos = entities.region;
        if self.needs.positions {
            for i in mask.indices() {
                let (x, z) = pos.chunk(i);
                result.set(i, self.expr.vacant(x, z, None));
            }
        } else if self.expr.vacant(0, 0, None) {
            result = mask;
        }
        let methods = self.needs.layer_methods;
        let counts = self.needs.entities && (self.needs.counts || self.needs.entity_names);
        let mut occupied = Mask::default();
        if (counts || methods)
            && let Some(file) = entities.open()?
        {
            occupied = file.mask;
        }
        if methods && let Some(file) = poi.open()? {
            for (word, extra) in occupied.0.iter_mut().zip(file.mask.0) {
                *word |= extra;
            }
        }
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        for i in mask.intersect(occupied).indices() {
            check()?;
            let (x, z) = pos.chunk(i);
            let mut rec = Record::empty(entities.world, x, z);
            if methods {
                entities.add_method(i, &mut rec)?;
                poi.add_method(i, &mut rec)?;
            }
            if counts && let Some(reader) = entities.get(i)? {
                let (_, bytes) = reader.decode_view(i, &mut buf, &mut data)?;
                rec.lists = Some(crate::entity_lists::EntityLists::sidecar(
                    bytes,
                    self.needs.entity_names,
                )?);
            }
            result.set(i, self.expr.vacant(x, z, Some(&rec)));
        }
        Ok(result)
    }
}
