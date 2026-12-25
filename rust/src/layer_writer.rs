//! Edit related records at one coordinate together. Standalone scripts can
//! inspect all three layers. Block replacements pass only the affected
//! positions from terrain to POI, avoiding a second decode of the terrain.
//! Process regions in parallel, keeping only the current chunk's decoded
//! documents per worker. All output stays in the existing world staging area.
use super::{WriteProgress, copy_auxiliary, maybe_open, store_external, write_regions};
use crate::{
    changes::{Changes, Standalone},
    groovy::{Groovy, Header, Hook},
    region::{Reader, Timestamps, Writer},
    script::LAYERS,
    selection::{Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

enum Runner<'a> {
    Native(&'a crate::script::Program),
    Trusted { program: Groovy, selected: bool },
}

pub(super) fn apply(
    world: &World,
    selection: &Selection,
    changes: &Changes,
    dst: &Path,
    workers: usize,
    progress: &WriteProgress,
) -> Result<()> {
    let mut regions = BTreeSet::new();
    for name in LAYERS {
        let src = world.layers.dir(name);
        if src.is_dir() {
            regions.extend(world.revision.regions(name));
            fs::create_dir(dst.join(name))?;
        }
    }
    let program = match changes.standalone.as_ref() {
        Some(Standalone::Native(p)) => Some(Runner::Native(p)),
        Some(Standalone::Trusted(script)) => {
            progress.check()?;
            Some(Runner::Trusted {
                program: Groovy::start(
                    &script.jar,
                    &script.source,
                    // Include coordinates with only entities or POI.
                    Hook::change(regions.len(), selection, script.config.clone()),
                    &world.layers,
                    &world.dimensions,
                    Some(&progress.groovy),
                )?,
                selected: script.selected,
            })
        }
        None => None,
    };
    let label = if program.is_some() {
        "script"
    } else {
        "region"
    };
    progress.layer(label, regions.len())?;
    let prepare = |r: Region| {
        rewrite(
            world,
            r,
            selection.mask(r),
            changes,
            program.as_ref(),
            dst,
            progress,
        )
        .with_context(|| format!("Changes in {}", r.name()))
    };
    if let Some(Runner::Trusted { program, .. }) = &program {
        // A stateful script observes a deterministic region and slot order.
        for &r in &regions {
            progress.check()?;
            for file in prepare(r)? {
                file.sync_all()?;
            }
            progress.prepared();
        }
        program.finish()?;
    } else {
        write_regions(&regions, workers, progress, prepare)?;
    }
    for name in LAYERS {
        let src = world.layers.dir(name);
        if src.is_dir() {
            copy_auxiliary(src, &dst.join(name), world, progress)?;
        }
    }
    Ok(())
}

struct Layer {
    dir: PathBuf,
    reader: Reader,
    writer: Writer,
    raw: Vec<u8>,
    original: Vec<u8>,
}

impl Layer {
    fn load(&mut self, slot: usize) -> Result<Value> {
        self.reader
            .decode(slot, &mut self.raw, &mut self.original)?;
        let doc = fastnbt::from_bytes(&self.original)?;
        ensure!(matches!(doc, Value::Compound(_)), "Expected a compound");
        Ok(doc)
    }

    fn write(
        &mut self,
        slot: usize,
        document: Option<(Value, bool)>,
        header: Header,
        progress: &WriteProgress,
    ) -> Result<()> {
        let changed = match document {
            Some((value, true)) => {
                self.writer.encode(
                    &mut self.raw,
                    &crate::nbt_wire::encode(&value, &self.original)?,
                    header.codec,
                )?;
                true
            }
            // The decoder retained the original compressed record.
            Some((_, false)) => false,
            None => {
                self.reader.raw(slot, &mut self.raw)?;
                false
            }
        };
        self.push(slot, header.timestamp, changed, progress)
    }

    fn push(
        &mut self,
        slot: usize,
        timestamp: u32,
        changed: bool,
        progress: &WriteProgress,
    ) -> Result<()> {
        store_external(
            &self.reader,
            slot,
            &self.dir,
            self.reader.pos.chunk(slot),
            &mut self.raw,
            changed,
            progress,
        )?;
        self.writer.push(slot, timestamp, &self.raw)
    }

    fn finish(self) -> Result<File> {
        let mut file = self.writer.seal()?;
        ensure!(
            Reader::verify_staged(&mut file)? == self.reader.mask,
            "Edit changed the chunk mask"
        );
        Ok(file)
    }
}

fn rewrite(
    world: &World,
    r: Region,
    selected: Mask,
    changes: &Changes,
    program: Option<&Runner>,
    dst: &Path,
    progress: &WriteProgress,
) -> Result<Vec<File>> {
    let mut outputs = Vec::with_capacity(3);
    let mut layers = [None, None, None];
    let trusted = matches!(program, Some(Runner::Trusted { .. }));
    let mut enabled = None;
    // The native parser knows which layers the script can touch. Trusted
    // Groovy is dynamic and can inspect all three even without a literal name.
    let active = match program {
        Some(Runner::Native(p)) => p.edit_layers(),
        Some(Runner::Trusted { .. }) => [true; 3],
        None => LAYERS.map(|name| changes.applies_to(name)),
    };
    for ((layer, name), active) in layers.iter_mut().zip(LAYERS).zip(active) {
        let Some(reader) = maybe_open(world, name, r)? else {
            continue;
        };
        let dir = dst.join(name);
        // Neither operation adds records. Copy disjoint and inactive layers verbatim.
        if selected.is_empty()
            || (!trusted && reader.mask.intersect(selected).is_empty())
            || !active
        {
            outputs.push(reader.copy_intact(&dir, progress)?);
            continue;
        }
        if enabled.is_none() {
            enabled = Some(match program {
                Some(Runner::Native(p)) => p.matches_region(r)?,
                Some(Runner::Trusted { program, .. }) => program.matches_region(r)?,
                None => true,
            });
        }
        if enabled == Some(false) || reader.mask.intersect(selected).is_empty() {
            outputs.push(reader.copy_intact(&dir, progress)?);
            continue;
        }
        if program.is_none()
            && !changes.needs_nbt(name)
            && let Some(stamp) = changes.timestamp
        {
            outputs.push(reader.copy_preserving_layout(
                &dir,
                progress,
                Timestamps::Set(&selected, stamp),
            )?);
            continue;
        }
        let writer = Writer::create(&dir.join(r.name()))?;
        *layer = Some(Layer {
            dir,
            reader,
            writer,
            raw: Vec::new(),
            original: Vec::new(),
        });
    }
    let order = if trusted && enabled == Some(true) {
        // Java calls apply even for selected vacant coordinates, x first.
        (0..1024).map(|i| (i % 32) * 32 + i / 32).collect()
    } else {
        // Stay sequential on the most populated layer. The others may have
        // additional slots, including entities with no matching terrain.
        let Some(primary) = layers.iter().flatten().max_by_key(|l| l.reader.mask.len()) else {
            return Ok(outputs);
        };
        let mut additional = Mask::default();
        for layer in layers.iter().flatten() {
            for (word, bits) in additional.0.iter_mut().zip(layer.reader.mask.0) {
                *word |= bits;
            }
        }
        additional = additional.intersect(primary.reader.mask.inverted());
        primary.reader.layer_order(additional)
    };
    for layer in layers.iter_mut().flatten() {
        layer.reader.plan_layer_reads(&order);
    }
    for i in order.into_iter().map(usize::from) {
        progress.check()?;
        let Some(program) = program else {
            replace_slot(&mut layers, i, selected.contains(i), changes, progress, r)?;
            continue;
        };
        let mut inputs = [None, None, None];
        let mut headers = layers.each_ref().map(|layer| Header {
            timestamp: layer.as_ref().map_or(0, |l| l.reader.slots[i].timestamp),
            codec: 0,
        });
        if selected.contains(i) {
            for ((layer, value), header) in layers.iter_mut().zip(&mut inputs).zip(&mut headers) {
                if let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(i)) {
                    *value = Some(file.load(i)?);
                    header.codec = file.raw[4];
                }
            }
        }
        let results = match program {
            Runner::Native(p) if inputs.iter().any(Option::is_some) => {
                p.change_layers(inputs, r.chunk(i))?
            }
            Runner::Trusted {
                program,
                selected: has_selection,
            } if selected.contains(i) => {
                program.change(inputs, r.chunk(i), &mut headers, *has_selection)?
            }
            _ => [None, None, None],
        };
        for ((layer, value), header) in layers.iter_mut().zip(results).zip(headers) {
            if let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(i)) {
                file.write(i, value, header, progress)?;
            }
        }
    }
    for layer in layers.into_iter().flatten() {
        outputs.push(layer.finish()?);
    }
    Ok(outputs)
}

fn replace_slot(
    layers: &mut [Option<Layer>; 3],
    slot: usize,
    selected: bool,
    changes: &Changes,
    progress: &WriteProgress,
    region: Region,
) -> Result<()> {
    let mut codecs = [0; 3];
    let mut inputs: [Option<&[u8]>; 3] = [None; 3];
    for (i, layer) in layers.iter_mut().enumerate() {
        let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(slot)) else {
            continue;
        };
        if !selected {
            file.reader.raw(slot, &mut file.raw)?;
            file.push(slot, file.reader.slots[slot].timestamp, false, progress)?;
            continue;
        }
        // A stray entity record next to older terrain is not live. Keep
        // its compressed bytes even if the unused payload cannot decode.
        if LAYERS[i] == "entities"
            && changes.codec.is_none()
            && changes.only_clear_entities()
            && let Some(terrain) = inputs[0]
            && let Ok(fields) = crate::nbt_wire::Fields::read(terrain)
            && let Some(version) = fields.data_version()
            && crate::entity_lists::LiveSource::for_version(version.into())
                == crate::entity_lists::LiveSource::Embedded
        {
            codecs[i] = file.reader.raw(slot, &mut file.raw)?;
            continue;
        }
        codecs[i] = file
            .reader
            .decode(slot, &mut file.raw, &mut file.original)?;
        inputs[i] = Some(file.original.as_slice());
    }
    if !selected {
        return Ok(());
    }
    let pos = region.chunk(slot);
    let edits = changes
        .apply_slot(inputs, pos)
        .with_context(|| format!("Editing chunk {}, {}", pos.0, pos.1))?;
    for ((layer, edited), old) in layers.iter_mut().zip(edits).zip(codecs) {
        let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(slot)) else {
            continue;
        };
        let codec = changes.codec.unwrap_or(old);
        let changed = edited.is_some() || codec != old;
        if changed {
            file.writer.encode(
                &mut file.raw,
                edited.as_deref().unwrap_or(&file.original),
                codec,
            )?;
        }
        file.push(
            slot,
            changes
                .timestamp
                .unwrap_or(file.reader.slots[slot].timestamp),
            changed,
            progress,
        )?;
    }
    Ok(())
}
