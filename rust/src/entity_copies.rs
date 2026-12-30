//! Give incoming entities fresh identities, except when a move removes
//! the original entity from the same data file.
//! Index before starting parallel region writes so that links to passengers
//! and to entities in later regions can be resolved in a single write pass.
use super::{Mapping, Tags, Transfer, entities};
use crate::{
    entity_lists::Entries,
    nbt_wire::{ACTOR_REFERENCES, patch_identities, skip_terrain_actors, uuid},
    operations::{WriteProgress, maybe_open},
    sections::{self, Sections},
    selection::{Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use rayon::prelude::*;
use serde::Deserialize;
use std::{collections::HashMap, sync::Mutex};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Plan {
    replacements: HashMap<Uuid, Uuid>,
    // At zero offset, keep the original compressed bytes for every slot
    // without actors or links to copied actors.
    embedded: Selection,
    standalone: Selection,
}

// Skip terrain palettes and other unrelated payloads in the planning pass.
#[derive(Deserialize)]
struct Actors {
    #[serde(rename = "Entities")]
    embedded: Option<Entries<Value>>,
    entities: Option<Vec<Value>>,
}

impl Actors {
    fn into_list(self, layer: &str) -> Result<Vec<Value>> {
        match (self.embedded, self.entities) {
            (Some(_), Some(_)) => bail!("ambiguous entity lists in Level"),
            (Some(Entries::List(items)), _) | (None, Some(items)) => Ok(items),
            (None, None) => Ok(Vec::new()),
            (Some(Entries::Placeholder), None) => {
                ensure!(layer == "region", "invalid entity layer placeholder");
                Ok(Vec::new())
            }
        }
    }
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(rename = "Level")]
    level: Option<Actors>,
    #[serde(default, rename = "Entities", alias = "entities")]
    entities: Vec<Value>,
}

impl Transfer<'_> {
    pub(crate) fn prepare_entity_copies(
        &mut self,
        dst: &World,
        sections: Option<&Sections>,
        progress: &WriteProgress,
    ) -> Result<()> {
        let Mapping::Translate(offset) = self.mapping else {
            return Ok(());
        };
        let src = self.source;
        let same_files =
            src.layers.region == dst.layers.region && src.layers.entities == dst.layers.entities;
        if same_files && offset == (0, 0) && sections.is_none_or(|s| s.shift == 0) {
            return Ok(());
        }
        let identity_only = sections.is_none() && self.same_location();
        let from = self.origins(progress)?;
        progress.layer("entity IDs", from.regions.len())?;
        // Fold results into the final index a region at a time. The total
        // scratch storage depends on the worker count, not the world size.
        let targets = &self.targets;
        let structures = &self.structures;
        let output = Mutex::new(&mut self.copies);
        from.regions
            .par_iter()
            .try_for_each(|(&r, mask)| -> Result<()> {
                progress.check()?;
                let mut ids = Vec::new();
                let mut raw = Vec::new();
                let mut data = Vec::new();
                let overwritten = targets.mask(r);
                let mut embedded = Mask::default();
                let mut standalone = Mask::default();
                for layer in ["region", "entities"] {
                    let retained = src.layers.dir(layer) != dst.layers.dir(layer);
                    let mut eligible = **mask;
                    if !retained && sections.is_none_or(Sections::all) {
                        eligible = eligible.intersect(overwritten.inverted());
                    }
                    if eligible.is_empty() {
                        continue;
                    }
                    let Some(mut reader) = maybe_open(src, layer, r)? else {
                        continue;
                    };
                    for i in reader.scan_order(eligible) {
                        progress.check()?;
                        let (_, bytes) = reader.decode_view(i, &mut raw, &mut data)?;
                        if layer == "region" && skip_terrain_actors(bytes, identity_only)? {
                            continue;
                        }
                        let chunk: Chunk = fastnbt::from_bytes(bytes)?;
                        let entities = match chunk.level {
                            Some(level) => level.into_list(layer)?,
                            None => chunk.entities,
                        };
                        if identity_only {
                            if layer == "region" {
                                embedded.set(i, true);
                            } else if !entities.is_empty() {
                                standalone.set(i, true);
                            }
                        }
                        if entities.is_empty() {
                            continue;
                        }
                        // When the paste overlaps its own source, two chunks can
                        // contribute different height limits to the same position.
                        let slices = sections.map(|slice| {
                            let coord = r.chunk(i);
                            let at = |source| {
                                structures
                                    .as_ref()
                                    .map_or(slice, |plan| plan.for_source(source, slice))
                            };
                            let incoming = (!retained && overwritten.contains(i))
                                .then(|| at((coord.0 - offset.0, coord.1 - offset.1)));
                            (at(coord), incoming)
                        });
                        for actor in &entities {
                            if let Some((source, incoming)) = slices {
                                let y = sections::index(actor, "Entities")?;
                                if !source.contains(y)
                                    || incoming.is_some_and(|slice| {
                                        slice.contains(y.saturating_sub(slice.shift))
                                    })
                                {
                                    continue;
                                }
                            }
                            collect(actor, &mut ids, 0)?;
                        }
                    }
                }
                if !ids.is_empty() || !embedded.is_empty() || !standalone.is_empty() {
                    progress.check()?;
                    let pairs = ids
                        .into_iter()
                        .map(|id| (id, Uuid::new_v4()))
                        .collect::<Vec<_>>();
                    let mut plan = output
                        .lock()
                        .map_err(|_| anyhow::anyhow!("entity index interrupted"))?;
                    if !embedded.is_empty() {
                        plan.embedded.set_mask(r, embedded);
                    }
                    if !standalone.is_empty() {
                        plan.standalone.set_mask(r, standalone);
                    }
                    plan.replacements.try_reserve(pairs.len())?;
                    for (id, new) in pairs {
                        ensure!(
                            plan.replacements.insert(id, new).is_none(),
                            "Ambiguous duplicate entity UUID in paste source: {id}"
                        );
                    }
                }
                progress.prepared();
                Ok(())
            })
    }

    pub(crate) fn identity_edits(&self, layer: &str, r: Region) -> Mask {
        if self.copies.replacements.is_empty() {
            return Mask::default();
        }
        match layer {
            "region" => self.copies.embedded.mask(r),
            "entities" => self.copies.standalone.mask(r),
            _ => Mask::default(),
        }
    }

    pub(crate) fn remap_identities(&self, payload: &mut Vec<u8>) -> Result<bool> {
        if let Some(changed) = patch_identities(payload, &self.copies.replacements)? {
            return Ok(changed);
        }
        let mut root: Value = fastnbt::from_bytes(payload)?;
        if !self.copies.update(sections::body(&mut root)?)? {
            return Ok(false);
        }
        *payload = crate::nbt_wire::encode(&root, payload)?;
        Ok(true)
    }
}

fn halves(t: &Tags, high: &str, low: &str) -> Option<Uuid> {
    let (Value::Long(a), Value::Long(b)) = (t.get(high)?, t.get(low)?) else {
        return None;
    };
    Some(Uuid::from_u64_pair(*a as u64, *b as u64))
}

fn collect(value: &Value, ids: &mut Vec<Uuid>, depth: usize) -> Result<()> {
    ensure!(
        depth < super::entities::MAX_DEPTH,
        "passenger nesting too deep"
    );
    let Value::Compound(t) = value else {
        bail!("expected a compound in the entity list")
    };
    let mut found = None;
    if let Some(value) = t.get("UUID") {
        found = Some(uuid(value).context("Malformed entity UUID")?);
    }
    if t.contains_key("UUIDMost") || t.contains_key("UUIDLeast") {
        let old = halves(t, "UUIDMost", "UUIDLeast").context("Incomplete legacy entity UUID")?;
        ensure!(
            found.is_none_or(|id| id == old),
            "Conflicting entity UUID fields"
        );
        found = Some(old);
    }
    if let Some(id) = found {
        ids.push(id);
    }
    // A passenger belongs to its vehicle even when their Y levels differ.
    if let Some(Value::List(children)) = t.get("Passengers") {
        for child in children {
            collect(child, ids, depth + 1)?;
        }
    }
    if let Some(child) = t.get("Riding") {
        collect(child, ids, depth + 1)?;
    }
    Ok(())
}

impl Plan {
    pub(super) fn update(&self, t: &mut Tags) -> Result<bool> {
        let mut remap = Remap {
            ids: &self.replacements,
            changed: false,
        };
        if !self.replacements.is_empty() {
            for key in ["Entities", "entities"] {
                super::each(t, key, |entity| remap.actor(entity, 0))?;
            }
            for key in ["TileEntities", "block_entities"] {
                super::each(t, key, |block| remap.block_entity(block))?;
            }
        }
        Ok(remap.changed)
    }
}

struct Remap<'a> {
    ids: &'a HashMap<Uuid, Uuid>,
    changed: bool,
}

impl Remap<'_> {
    // New nested references must also trigger fallback in identity_patch.
    fn actor(&mut self, t: &mut Tags, depth: usize) -> Result<()> {
        ensure!(
            depth < super::entities::MAX_DEPTH,
            "passenger nesting too deep"
        );
        self.listener(t)?;
        self.combat_targets(t);
        self.pair(t, "UUIDMost", "UUIDLeast");
        for key in ACTOR_REFERENCES {
            if let Some(value) = t.get_mut(key) {
                self.reference(value);
            }
        }
        for key in ["Trusted", "trusted"] {
            if let Some(Value::List(ids)) = t.get_mut(key) {
                for value in ids {
                    self.reference(value);
                }
            }
        }
        super::each(t, "Passengers", |child| self.actor(child, depth + 1))?;
        if let Some(Value::Compound(rider)) = t.get_mut("Riding") {
            self.actor(rider, depth + 1)?;
        }
        Ok(())
    }

    fn combat_targets(&mut self, t: &mut Tags) {
        // Keep the elapsed ticks, player relationships and suspect scores.
        if !entities::id(t).contains(':') {
            self.saved_target(t, "last_hurt_by_mob");
        }
        if let Some(memories) = entities::brain_memories(t) {
            for (key, memory) in memories {
                if crate::resource_id::vanilla_path(key) == "angry_at"
                    && let Value::Compound(memory) = memory
                    && let Some(target) = memory.get_mut("value")
                {
                    self.replace(target);
                }
            }
        }
        if entities::id(t) == "warden"
            && let Some(Value::List(suspects)) =
                entities::child(t, "anger").and_then(|anger| anger.get_mut("suspects"))
        {
            for suspect in suspects {
                if let Value::Compound(entry) = suspect
                    && let Some(id) = entry.get_mut("uuid")
                {
                    self.replace(id);
                }
            }
        }
    }

    fn listener(&mut self, t: &mut Tags) -> Result<()> {
        entities::vibrations(t, |event| {
            for key in ["source", "projectile_owner"] {
                if let Some(value) = event.get_mut(key) {
                    self.replace(value);
                }
            }
            Ok(())
        })
    }

    fn block_entity(&mut self, t: &mut Tags) -> Result<()> {
        // Keep terrain_actors and identity_patch in sync with these keys.
        match entities::id(t) {
            "creaking_heart" => self.saved_target(t, "creaking"),
            "conduit" => {
                self.saved_target(t, "Target");
                // Before the UUID array conversion, conduits stored two longs.
                if let Some(target) = entities::child(t, "target_uuid") {
                    self.pair(target, "M", "L");
                }
            }
            "trial_spawner" => {
                if let Some(Value::List(mobs)) = t.get_mut("current_mobs") {
                    for value in mobs {
                        self.replace(value);
                    }
                }
            }
            _ => return self.listener(t),
        }
        Ok(())
    }

    fn saved_target(&mut self, t: &mut Tags, name: &str) {
        if let Some(value @ Value::IntArray(_)) = t.get_mut(name) {
            self.replace(value);
        }
    }

    fn pair(&mut self, t: &mut Tags, high: &str, low: &str) {
        if let Some(id) = halves(t, high, low)
            && let Some(new) = self.ids.get(&id)
        {
            self.changed = true;
            let (a, b) = new.as_u64_pair();
            t.insert(high.into(), Value::Long(a as i64));
            t.insert(low.into(), Value::Long(b as i64));
        }
    }

    fn reference(&mut self, value: &mut Value) {
        if let Value::Compound(tag) = value {
            self.pair(tag, "UUIDMost", "UUIDLeast");
            self.pair(tag, "M", "L");
            if let Some(id) = tag.get_mut("UUID") {
                self.replace(id);
            }
        } else {
            self.replace(value);
        }
    }

    fn replace(&mut self, value: &mut Value) {
        let Some(new) = uuid(value).and_then(|id| self.ids.get(&id)) else {
            return;
        };
        self.changed = true;
        match value {
            Value::IntArray(words) => {
                for (word, bytes) in words.iter_mut().zip(new.as_bytes().as_chunks::<4>().0) {
                    *word = i32::from_be_bytes(*bytes);
                }
            }
            Value::String(text) => *text = new.to_string(),
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn direct_patches_match_the_full_remapper() -> Result<()> {
        let old = nbt!([I;-7,2,-3,4]);
        let new = nbt!([I;32,-1,78,-97]);
        let mut plan = Plan::default();
        plan.replacements
            .insert(uuid(&old).unwrap(), uuid(&new).unwrap());
        for kind in [
            "",
            "minecraft:drowned",
            "creaking",
            ":creaking",
            "mod:creaking",
        ] {
            let mut actor = nbt!({
                "id": kind,
                "last_hurt_by_mob": old.clone(),
                "last_hurt_by_player": old.clone(),
                "ticks_since_last_hurt_by_mob": 17,
                "Items": [{"UUID":old.clone()}]
            });
            for (i, name) in ACTOR_REFERENCES.iter().enumerate() {
                sections::body(&mut actor)?.insert(
                    (*name).into(),
                    if i % 3 == 1 {
                        nbt!([I;0,0,0,1])
                    } else {
                        old.clone()
                    },
                );
            }
            let blocks = nbt!([
                {"id":"minecraft:conduit","Target":old.clone()},
                {"id":":conduit","Target":old.clone()},
                {"id":"creaking_heart","creaking":old.clone()},
                {"id":"mod:conduit","Target":old.clone()},
                {"id":"other","creaking":old.clone()},
                {"id":"minecraft:chest","Items":[{"Target":old.clone()}]}
            ]);
            for mut doc in [
                nbt!({"Entities":[actor.clone()], "block_entities":blocks.clone()}),
                nbt!({"entities":[actor], "TileEntities":blocks}),
                nbt!({"block_entities":[{"id":"mod:creaking_heart","creaking":old.clone()}]}),
            ] {
                let mut input = fastnbt::to_bytes(&doc)?;
                let changed = plan.update(sections::body(&mut doc)?)?;
                assert_eq!(
                    patch_identities(&mut input, &plan.replacements)?,
                    Some(changed)
                );
                assert_eq!(fastnbt::from_bytes::<Value>(&input)?, doc);
            }
        }
        Ok(())
    }
}
