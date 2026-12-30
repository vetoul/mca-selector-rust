//! Edit related records at one coordinate together. Standalone scripts can
//! inspect all three layers. Block replacements pass only the affected
//! positions from terrain to POI, avoiding a second decode of the terrain.
//! Process regions in parallel, keeping only the current chunk's decoded
//! documents per worker. All output stays in the existing world staging area.
use super::{
    RegionOrder, WriteProgress, copy_auxiliary, maybe_open, store_external, write_regions,
};
use crate::{
    changes::{Changes, Standalone},
    groovy::{Groovy, Header, Hook, RecordChange},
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
            // Only terrain occupancy is indexed. Budget every POI and
            // entity file as full without reopening either layer.
            let sidecars =
                world.revision.regions("poi").len() + world.revision.regions("entities").len();
            let record_limit = world.count + sidecars as u64 * 1024;
            Some(Runner::Trusted {
                program: Groovy::start(
                    &script.jar,
                    &script.source,
                    Hook::change(
                        regions.len(),
                        record_limit,
                        selection,
                        script.config.clone(),
                    ),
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
    // Script callbacks stay on one thread in region order. Only the final
    // flush of completed files may overlap the next region's processing.
    let order = if matches!(program, Some(Runner::Trusted { .. })) {
        RegionOrder::Sequential
    } else {
        RegionOrder::Parallel
    };
    write_regions(&regions, workers, progress, order, prepare)?;
    if let Some(Runner::Trusted { program, .. }) = &program {
        progress.check()?;
        program.finish()?;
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
    expected: Mask,
    writer: Writer,
    raw: Vec<u8>,
    original: Vec<u8>,
}

impl Layer {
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

    fn finish(self) -> Result<Option<File>> {
        let mut file = self.writer.seal()?;
        ensure!(
            Reader::verify_staged(&mut file)? == self.expected,
            "Edit changed the chunk mask"
        );
        if self.expected.is_empty() {
            // Only the new, verified staging file is empty. The source file
            // stays open and unchanged, even if a later callback fails.
            drop(file);
            fs::remove_file(self.dir.join(self.reader.pos.name()))?;
            return Ok(None);
        }
        Ok(Some(file))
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
            expected: reader.mask,
            reader,
            writer,
            raw: Vec::new(),
            original: Vec::new(),
        });
    }
    let occupied = layers
        .iter()
        .flatten()
        .fold(Mask::default(), |all, layer| all.union(layer.reader.mask));
    let order = if trusted && enabled == Some(true) {
        // Java calls apply even for selected vacant coordinates, x first.
        // Unselected records still have to be copied into the new files.
        let needed = occupied.union(selected);
        (0..1024)
            .map(|i| (i % 32) * 32 + i / 32)
            .filter(|&i| needed.contains(usize::from(i)))
            .collect()
    } else {
        // Stay sequential on the most populated layer. The others may have
        // additional slots, including entities with no matching terrain.
        let Some(primary) = layers.iter().flatten().max_by_key(|l| l.reader.mask.len()) else {
            return Ok(outputs);
        };
        let additional = occupied.intersect(primary.reader.mask.inverted());
        primary.reader.layer_order(additional)
    };
    for layer in layers.iter_mut().flatten() {
        layer.reader.plan_layer_reads(&order);
    }
    let mut remaining = order.as_slice();
    while let Some((&slot, tail)) = remaining.split_first() {
        progress.check()?;
        let i = usize::from(slot);
        // Never batch across a real record, including a lone POI or entity.
        // A stateful callback can use every preceding call to decide its edit.
        if let Some(Runner::Trusted { program, selected }) = program
            && !occupied.contains(i)
        {
            let count = remaining
                .iter()
                .take_while(|&&s| !occupied.contains(usize::from(s)))
                .count();
            program.change_vacant(r, &remaining[..count], *selected)?;
            remaining = &remaining[count..];
            continue;
        }
        edit_slot(
            &mut layers,
            i,
            selected.contains(i),
            changes,
            program,
            progress,
            r,
        )?;
        remaining = tail;
    }
    for layer in layers.into_iter().flatten() {
        outputs.extend(layer.finish()?);
    }
    Ok(outputs)
}

fn native_slot(
    program: &crate::script::Program,
    inputs: [Option<&[u8]>; 3],
    pos: (i32, i32),
) -> Result<[Option<Vec<u8>>; 3]> {
    let mut edits = [None, None, None];
    if inputs.iter().all(Option::is_none) {
        return Ok(edits);
    }
    let mut values = [None, None, None];
    for (value, bytes) in values.iter_mut().zip(inputs) {
        if let Some(bytes) = bytes {
            let doc = fastnbt::from_bytes(bytes)?;
            ensure!(matches!(doc, Value::Compound(_)), "Expected a compound");
            *value = Some(doc);
        }
    }
    for ((out, value), original) in edits
        .iter_mut()
        .zip(program.change_layers(values, pos)?)
        .zip(inputs)
    {
        if let (Some((new, true)), Some(bytes)) = (value, original) {
            *out = Some(crate::nbt_wire::encode(&new, bytes)?);
        }
    }
    Ok(edits)
}

fn edit_slot(
    layers: &mut [Option<Layer>; 3],
    slot: usize,
    selected: bool,
    changes: &Changes,
    program: Option<&Runner>,
    progress: &WriteProgress,
    region: Region,
) -> Result<()> {
    let mut headers = [Header::default(); 3];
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
        headers[i].timestamp = file.reader.slots[slot].timestamp;
        // A stray entity record next to older terrain is not live. Keep
        // its compressed bytes even if the unused payload cannot decode.
        if program.is_none()
            && LAYERS[i] == "entities"
            && changes.codec.is_none()
            && changes.only_clear_entities()
            && let Some(terrain) = inputs[0]
            && let Ok(fields) = crate::nbt_wire::Fields::read(terrain)
            && let Some(version) = fields.data_version()
            && crate::entity_lists::LiveSource::for_version(version.into())
                == crate::entity_lists::LiveSource::Embedded
        {
            headers[i].codec = file.reader.raw(slot, &mut file.raw)?;
            continue;
        }
        headers[i].codec = file
            .reader
            .decode(slot, &mut file.raw, &mut file.original)?;
        inputs[i] = Some(file.original.as_slice());
    }
    if !selected {
        return Ok(());
    }
    let pos = region.chunk(slot);
    let edits = match program {
        Some(Runner::Trusted { program, selected }) => {
            program.change(inputs, pos, &mut headers, *selected)?
        }
        Some(Runner::Native(program)) => native_slot(program, inputs, pos)?.map(RecordChange::from),
        None => changes
            .apply_slot(inputs, pos)
            .with_context(|| format!("Editing chunk {}, {}", pos.0, pos.1))?
            .map(RecordChange::from),
    };
    for ((layer, edited), header) in layers.iter_mut().zip(edits).zip(headers) {
        let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(slot)) else {
            continue;
        };
        let edited = match edited {
            RecordChange::Keep => None,
            RecordChange::Replace(bytes) => Some(bytes),
            RecordChange::Remove => {
                // This skips both the MCA slot and any external MCC payload.
                file.expected.set(slot, false);
                continue;
            }
        };
        let codec = changes.codec.unwrap_or(header.codec);
        let changed = edited.is_some() || codec != file.raw[4];
        if changed {
            file.writer.encode(
                &mut file.raw,
                edited.as_deref().unwrap_or(&file.original),
                codec,
            )?;
        }
        file.push(
            slot,
            changes.timestamp.unwrap_or(header.timestamp),
            changed,
            progress,
        )?;
    }
    Ok(())
}
