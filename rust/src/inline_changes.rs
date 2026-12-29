//! Coordinate cross-layer edits and native Custom fields within one slot.
//! Keep NBT in memory between batches. Empty-list metadata follows each
//! document from its original bytes through both batches to the final encode.
use super::{Batch, Changes, Standalone};
use crate::{
    blocks::Affected,
    entity_lists::LiveSource,
    nbt_wire::Records,
    query::get,
    script::{LAYERS, Program},
};
use anyhow::{Context, Result};
use fastnbt::Value;

pub(super) struct Inline {
    pub(super) before: Batch,
    program: Program,
    layers: [bool; 3],
}

impl Inline {
    pub(super) fn new(before: Batch, program: Program) -> Self {
        let mut layers = LAYERS.map(|name| program.mentions(name));
        if !layers.contains(&true) {
            layers[0] = true;
        }
        Self {
            before,
            program,
            layers,
        }
    }

    pub(super) fn uses(&self, layer: &str) -> bool {
        LAYERS
            .into_iter()
            .zip(self.layers)
            .any(|(name, used)| used && layer == name)
    }
}

#[derive(Default)]
struct Slot {
    values: [Option<Value>; 3],
    changed: [bool; 3],
    records: [Records; 3],
}

impl Slot {
    // Terrain decides whether a sidecar is live, regardless of the
    // sidecar's own version. Read this before changing any scalar fields.
    fn live_source(&self) -> LiveSource {
        let version = self.values[0].as_ref().and_then(|root| {
            get(root, "DataVersion").or_else(|| get(get(root, "Level")?, "DataVersion"))
        });
        LiveSource::for_version(version.and_then(Value::as_i64).unwrap_or_default())
    }

    fn clear_entities(&mut self, source: LiveSource) -> Result<()> {
        // Level.Entities holds live mobs before 20w45a, then proto-entities
        // until 21w43a moves the latter to the lowercase terrain root tag.
        if let Some(terrain) = self.values[0].as_mut() {
            let legacy = get(terrain, "Level").is_some();
            let body = crate::sections::body(terrain)?;
            let key = if legacy
                || source == LiveSource::Embedded
                || (source == LiveSource::Unversioned && !body.contains_key("entities"))
            {
                "Entities"
            } else {
                "entities"
            };
            if let Some(Value::List(items)) = body.get_mut(key)
                && !items.is_empty()
            {
                items.clear();
                self.records[0].clear(key);
                self.changed[0] = true;
            }
        }
        if source != LiveSource::Embedded
            && let Some(Value::Compound(side)) = self.values[1].as_mut()
            && let Some(Value::List(items)) = side.get_mut("Entities")
            && !items.is_empty()
        {
            items.clear();
            self.records[1].clear("Entities");
            self.changed[1] = true;
        }
        Ok(())
    }

    fn fields(&mut self, batch: &Batch, pos: (i32, i32)) -> Result<()> {
        let source = batch.entities.then(|| self.live_source());
        // Terrain supplies the POI mask. A later batch must never reuse it.
        let mut sites =
            (batch.replacements.is_some() && self.values[2].is_some()).then(Affected::default);
        for (i, layer) in LAYERS.into_iter().enumerate() {
            if !batch.needs_nbt(layer) {
                continue;
            }
            if let Some(root) = self.values[i].take() {
                let (root, changed) = batch
                    .edit(root, layer, pos, sites.as_mut(), &mut self.records[i])
                    .with_context(|| format!("Editing {layer}"))?;
                self.values[i] = Some(root);
                self.changed[i] |= changed;
            }
        }
        if let Some(source) = source {
            self.clear_entities(source)?;
        }
        Ok(())
    }

    fn script(&mut self, inline: &Inline, pos: (i32, i32)) -> Result<()> {
        let inputs = std::array::from_fn(|i| {
            if inline.layers[i] {
                self.values[i].take()
            } else {
                None
            }
        });
        if inputs.iter().all(Option::is_none) {
            return Ok(());
        }
        for (i, result) in inline
            .program
            .change_layers(inputs, pos)?
            .into_iter()
            .enumerate()
        {
            if let Some((root, edited)) = result {
                self.changed[i] |= edited;
                self.values[i] = Some(root);
            }
        }
        Ok(())
    }
}

impl Changes {
    /// A full selection and an unrestricted edit can cover the same chunks.
    /// Preserve the distinction for ChunkData.selected() before running workers.
    pub fn with_script_selection(mut self, selected: bool) -> Self {
        match &mut self.standalone {
            Some(Standalone::Native(program)) => program.edit_selected = selected,
            Some(Standalone::Trusted(program)) => program.selected = selected,
            None => {}
        }
        if let Some(inline) = self.inline.as_mut() {
            inline.program.edit_selected = selected;
            for program in inline.before.scripts.values_mut() {
                program.edit_selected = selected;
            }
        }
        for program in self.batch.scripts.values_mut() {
            program.edit_selected = selected;
        }
        self
    }

    pub(crate) fn apply_slot(
        &self,
        inputs: [Option<&[u8]>; 3],
        pos: (i32, i32),
    ) -> Result<[Option<Vec<u8>>; 3]> {
        let mut results = [None, None, None];
        if self.inline.is_none() && !self.batch.entities {
            // Ordinary block replacements keep the single-layer fast paths.
            let mut sites = (inputs[0].is_some() && inputs[2].is_some()).then(Affected::default);
            for (i, layer) in LAYERS.into_iter().enumerate() {
                if let Some(bytes) = inputs[i] {
                    results[i] = self
                        .batch
                        .apply(bytes, layer, pos, sites.as_mut())
                        .with_context(|| format!("Editing {layer}"))?;
                }
            }
            return Ok(results);
        }

        // Most terrain chunks contain no actors. With no separate record
        // to resolve, the bounded import scan can prove this is a no-op.
        if inputs[1].is_none()
            && self.only_clear_entities()
            && let Some(terrain) = inputs[0]
            && crate::nbt_wire::skip_terrain_actors(terrain, false)?
        {
            return Ok(results);
        }

        let mut slot = Slot::default();
        for (i, layer) in LAYERS.into_iter().enumerate() {
            if let Some(bytes) = inputs[i]
                && (self.batch.needs_nbt(layer)
                    || self
                        .inline
                        .as_ref()
                        .is_some_and(|inline| inline.layers[i] || inline.before.needs_nbt(layer)))
            {
                slot.values[i] = Some(
                    crate::nbt_wire::editable(bytes).with_context(|| format!("Reading {layer}"))?,
                );
            }
        }
        if let Some(inline) = &self.inline {
            slot.fields(&inline.before, pos)?;
            slot.script(inline, pos)?;
        }
        slot.fields(&self.batch, pos)?;
        for (i, value) in slot.values.into_iter().enumerate() {
            if slot.changed[i] {
                let bytes = inputs[i].context("Missing input record")?;
                let root = value.context("Missing output record")?;
                results[i] = Some(slot.records[i].encode(&root, bytes)?);
            }
        }
        Ok(results)
    }
}
