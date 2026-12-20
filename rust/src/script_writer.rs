//! A standalone change script sees all three records at one coordinate.
//! Process regions in parallel, keeping only the current chunk's decoded
//! documents per worker. All output stays in the existing world staging area.
use super::{WriteProgress, copy_auxiliary, maybe_open, store_external, write_regions};
use crate::{
    region::{Reader, Writer, encode_as},
    relocate::verified,
    script::{LAYERS, Program},
    selection::{Mask, Region, Selection},
    world::{World, positions},
};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

pub(super) fn apply(
    world: &World,
    selection: &Selection,
    program: &Program,
    dst: &Path,
    workers: usize,
    progress: &WriteProgress,
) -> Result<()> {
    let mut regions = BTreeSet::new();
    for name in LAYERS {
        let src = world.layers.dir(name);
        if src.is_dir() {
            regions.extend(positions(src)?);
            fs::create_dir(dst.join(name))?;
        }
    }
    progress.layer("script", regions.len())?;
    write_regions(&regions, workers, progress, |r| {
        rewrite(world, r, selection.mask(r), program, dst, progress)
            .with_context(|| format!("Script changes in {}", r.name()))
    })?;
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
}

impl Layer {
    fn load(&mut self, slot: usize, scratch: &mut Vec<u8>) -> Result<Value> {
        self.reader.decode(slot, &mut self.raw, scratch)?;
        let doc = fastnbt::from_bytes(scratch)?;
        ensure!(matches!(doc, Value::Compound(_)), "Expected a compound");
        Ok(doc)
    }

    fn write(
        &mut self,
        slot: usize,
        document: Option<(Value, bool)>,
        progress: &WriteProgress,
    ) -> Result<()> {
        let changed = match document {
            Some((value, true)) => {
                self.raw = encode_as(&verified(value)?, self.raw[4])?;
                true
            }
            // The decoder retained the original compressed record.
            Some((_, false)) => false,
            None => {
                self.reader.raw(slot, &mut self.raw)?;
                false
            }
        };
        store_external(
            &self.reader,
            slot,
            &self.dir,
            self.reader.pos.chunk(slot),
            &mut self.raw,
            changed,
            progress,
        )?;
        self.writer
            .push(slot, self.reader.slots[slot].timestamp, &self.raw)
    }

    fn finish(self) -> Result<File> {
        let mut file = self.writer.seal()?;
        ensure!(
            Reader::verify_staged(&mut file)? == self.reader.mask,
            "Script changed the chunk mask"
        );
        Ok(file)
    }
}

fn rewrite(
    world: &World,
    r: Region,
    selected: Mask,
    program: &Program,
    dst: &Path,
    progress: &WriteProgress,
) -> Result<Vec<File>> {
    let mut outputs = Vec::with_capacity(3);
    let mut layers = [None, None, None];
    let mut enabled = None;
    for (layer, name) in layers.iter_mut().zip(LAYERS) {
        let Some(reader) = maybe_open(world, name, r)? else {
            continue;
        };
        let dir = dst.join(name);
        // A script never creates records. A disjoint or skipped region is
        // copied verbatim without reading any compressed NBT.
        if reader.mask.intersect(selected).is_empty() {
            outputs.push(reader.copy_intact(&dir, progress)?);
            continue;
        }
        let run = match enabled {
            Some(run) => run,
            None => *enabled.insert(program.matches_region(r)?),
        };
        if !run {
            outputs.push(reader.copy_intact(&dir, progress)?);
            continue;
        }
        let writer = Writer::create(&dir.join(r.name()))?;
        *layer = Some(Layer {
            dir,
            reader,
            writer,
            raw: Vec::new(),
        });
    }
    // Stay sequential on the most populated layer. Other layers may have
    // additional slots, including entity records with no matching terrain.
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
    let order = primary
        .reader
        .scan_order(Mask::FULL)
        .chain(additional.indices());
    let mut scratch = Vec::new();
    for i in order {
        progress.check()?;
        let mut inputs = [None, None, None];
        if selected.contains(i) {
            for (layer, value) in layers.iter_mut().zip(&mut inputs) {
                if let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(i)) {
                    *value = Some(file.load(i, &mut scratch)?);
                }
            }
        }
        let results = if inputs.iter().any(Option::is_some) {
            program.change_layers(inputs, r.chunk(i))?
        } else {
            [None, None, None]
        };
        for (layer, value) in layers.iter_mut().zip(results) {
            if let Some(file) = layer.as_mut().filter(|l| l.reader.mask.contains(i)) {
                file.write(i, value, progress)?;
            }
        }
    }
    for layer in layers.into_iter().flatten() {
        outputs.push(layer.finish()?);
    }
    Ok(outputs)
}
