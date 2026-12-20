//! A standalone change script sees all three records at one coordinate.
//! Process regions in parallel, keeping only the current chunk's decoded
//! documents per worker. All output stays in the existing world staging area.
use super::{WriteProgress, copy_auxiliary, maybe_open, store_external, write_regions};
use crate::{
    changes::Standalone,
    groovy::Header,
    region::{Reader, Writer},
    script::LAYERS,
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
    program: &Standalone,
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
    let prepare = |r: Region| {
        rewrite(world, r, selection.mask(r), program, dst, progress)
            .with_context(|| format!("Script changes in {}", r.name()))
    };
    if let Standalone::Trusted { program, .. } = program {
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
        store_external(
            &self.reader,
            slot,
            &self.dir,
            self.reader.pos.chunk(slot),
            &mut self.raw,
            changed,
            progress,
        )?;
        self.writer.push(slot, header.timestamp, &self.raw)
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
    program: &Standalone,
    dst: &Path,
    progress: &WriteProgress,
) -> Result<Vec<File>> {
    let mut outputs = Vec::with_capacity(3);
    let mut layers = [None, None, None];
    let trusted = matches!(program, Standalone::Trusted { .. });
    let mut enabled = None;
    for (layer, name) in layers.iter_mut().zip(LAYERS) {
        let Some(reader) = maybe_open(world, name, r)? else {
            continue;
        };
        let dir = dst.join(name);
        // A script never creates records. A disjoint or skipped region is
        // copied verbatim without reading any compressed NBT.
        if selected.is_empty() || (!trusted && reader.mask.intersect(selected).is_empty()) {
            outputs.push(reader.copy_intact(&dir, progress)?);
            continue;
        }
        if enabled.is_none() {
            enabled = Some(match program {
                Standalone::Native(p) => p.matches_region(r)?,
                Standalone::Trusted { program, .. } => program.matches_region(r)?,
            });
        }
        if enabled == Some(false) || reader.mask.intersect(selected).is_empty() {
            outputs.push(reader.copy_intact(&dir, progress)?);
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
    let order: Box<dyn Iterator<Item = usize>> = if trusted && enabled == Some(true) {
        // Java calls apply even for selected vacant coordinates, x first.
        Box::new((0..1024).map(|i| (i % 32) * 32 + i / 32))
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
        Box::new(
            primary
                .reader
                .scan_order(Mask::FULL)
                .chain(additional.indices()),
        )
    };
    for i in order {
        progress.check()?;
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
            Standalone::Native(p) if inputs.iter().any(Option::is_some) => {
                p.change_layers(inputs, r.chunk(i))?
            }
            Standalone::Trusted {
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
