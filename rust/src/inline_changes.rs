//! Coordinate one native Custom field across the existing records in a slot.
//! Keep NBT in memory between batches. Empty-list metadata follows each
//! document from its original bytes through both batches to the final encode.
use super::{Batch, Changes};
use crate::{
    blocks::Affected,
    nbt_wire::Records,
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
    fn fields(&mut self, batch: &Batch, pos: (i32, i32)) -> Result<()> {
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
    pub(crate) fn apply_slot(
        &self,
        inputs: [Option<&[u8]>; 3],
        pos: (i32, i32),
    ) -> Result<[Option<Vec<u8>>; 3]> {
        let mut results = [None, None, None];
        let Some(inline) = &self.inline else {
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
        };

        let mut slot = Slot::default();
        for (i, layer) in LAYERS.into_iter().enumerate() {
            if let Some(bytes) = inputs[i]
                && (inline.layers[i]
                    || inline.before.needs_nbt(layer)
                    || self.batch.needs_nbt(layer))
            {
                slot.values[i] =
                    Some(fastnbt::from_bytes(bytes).with_context(|| format!("Reading {layer}"))?);
            }
        }
        slot.fields(&inline.before, pos)?;
        slot.script(inline, pos)?;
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
