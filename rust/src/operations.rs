//! Copy-on-write operations on a closed, offline world. The original is never opened for writing.
pub use crate::changes::Changes;
use crate::{
    region::{LAYERS, Reader, SECTOR, Writer, encode_as},
    selection::{Mask, Region, Selection},
    world::{World, positions},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{collections::BTreeSet, fs, path::Path};

pub enum Edit<'a> {
    Export,
    Delete,
    Compact,
    Import { source: &'a World, overwrite: bool },
    Change(&'a Changes),
}

fn copy_auxiliary(src: &Path, dst: &Path, dimension: &Path) -> Result<()> {
    for item in fs::read_dir(src)? {
        let item = item?;
        let name = item.file_name();
        if name == "session.lock" || (src == dimension && LAYERS.iter().any(|&layer| name == layer))
        {
            continue;
        }
        let target = dst.join(name);
        let ty = item.file_type()?;
        if ty.is_dir() {
            ensure!(!item.path().is_symlink(), "linked directory in source");
            fs::create_dir(&target)?;
            copy_auxiliary(&item.path(), &target, dimension)?;
        } else {
            ensure!(ty.is_file(), "link or special file in source");
            fs::copy(item.path(), target)?;
        }
    }
    Ok(())
}

fn maybe_open(root: &Path, layer: &str, r: Region) -> Result<Option<Reader>> {
    let dir = root.join(layer);
    if dir.join(r.name()).try_exists()? {
        Ok(Some(Reader::open(&dir, r)?))
    } else {
        Ok(None)
    }
}
fn mask(reader: &Option<Reader>) -> Mask {
    reader.as_ref().map_or(Mask::default(), |r| r.mask)
}

fn rewrite(
    world: &World,
    r: Region,
    layer: &str,
    dst: &Path,
    selection: &Selection,
    edit: &Edit,
) -> Result<()> {
    let mut base = maybe_open(&world.root, layer, r)?;
    let mut incoming = None;
    let selected = selection.mask(r);
    let mut keep = mask(&base);
    let mut add = Mask::default();
    match edit {
        Edit::Export => keep = keep.intersect(selected),
        Edit::Delete => keep = keep.intersect(selected.inverted()),
        Edit::Import { source, overwrite } => {
            let existing = world.regions.get(&r).copied().unwrap_or_default();
            let source_mask = source.regions.get(&r).copied().unwrap_or_default();
            let mut replace = selected.intersect(source_mask);
            if !overwrite {
                replace = replace.intersect(existing.inverted());
            }
            incoming = maybe_open(&source.root, layer, r)?;
            add = replace.intersect(mask(&incoming));
            // A replaced terrain chunk must never retain stale entities or POIs.
            keep = keep.intersect(replace.inverted());
        }
        _ => {}
    }
    if keep.is_empty() && add.is_empty() {
        return Ok(());
    }
    let mut writer = Writer::create(&dst.join(r.name()))?;
    let (mut buf, mut nbt) = (Vec::new(), Vec::new());
    for i in 0..1024 {
        let reader = if add.contains(i) {
            incoming.as_mut()
        } else if keep.contains(i) {
            base.as_mut()
        } else {
            continue;
        }
        .context("missing selected region")?;
        let change = match edit {
            Edit::Change(c) if selected.contains(i) => Some(*c),
            _ => None,
        };
        let stamp = change
            .and_then(|c| c.timestamp)
            .unwrap_or(reader.slots[i].timestamp);
        let mut new_record = false;
        if let Some(changes) = change.filter(|c| c.needs_nbt(layer)) {
            let old = reader.decode(i, &mut buf, &mut nbt)?;
            let edited = changes.apply(&nbt, layer)?;
            let codec = changes.codec.unwrap_or(old);
            if edited.is_some() || codec != old {
                buf = encode_as(edited.as_deref().unwrap_or(&nbt), codec)?;
                new_record = true;
            }
        } else {
            reader.raw(i, &mut buf)?;
        }
        if buf[4] & 128 != 0 || buf.len() > 255 * SECTOR {
            let ext = reader.external(i);
            let target = dst.join(ext.file_name().unwrap());
            if new_record {
                fs::write(target, &buf[5..])?;
                buf = vec![0, 0, 0, 1, buf[4] | 128];
            } else {
                fs::copy(&ext, target)?;
            }
        }
        writer.push(i, stamp, &buf)?;
    }
    writer.finish()?;
    let check = Reader::open(dst, r)?;
    ensure!(
        check.mask.len() == keep.len() + add.len()
            && check.mask.intersect(keep) == keep
            && check.mask.intersect(add) == add,
        "region output failed verification"
    );
    Ok(())
}

pub fn apply(world: &World, selection: &Selection, edit: Edit, output: &Path) -> Result<()> {
    ensure!(!output.try_exists()?, "destination must be a new directory");
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(world.base.canonicalize()?),
        "destination inside source world"
    );
    let mut roots = vec![world.root.as_path()];
    if let Edit::Import { source, .. } = &edit {
        ensure!(
            !parent.starts_with(source.base.canonicalize()?),
            "destination inside import world"
        );
        roots.push(&source.root);
    }
    let stage = tempfile::Builder::new()
        .prefix(".mca-stage-")
        .tempdir_in(&parent)?;
    let data = if matches!(edit, Edit::Export) {
        stage.path().to_owned()
    } else {
        copy_auxiliary(&world.base, stage.path(), &world.root)?;
        stage.path().join(world.root.strip_prefix(&world.base)?)
    };
    for layer in LAYERS {
        let dst = data.join(layer);
        let mut regions = BTreeSet::new();
        for root in &roots {
            let dir = root.join(layer);
            if dir.is_dir() {
                regions.extend(positions(&dir)?);
            }
        }
        if regions.is_empty() && layer != "region" {
            continue;
        }
        fs::create_dir(&dst)?;
        regions.par_iter().try_for_each(|&r| {
            rewrite(world, r, layer, &dst, selection, &edit)
                .with_context(|| format!("{layer}/{}", r.name()))
        })?;
    }
    ensure!(
        !output.try_exists()?,
        "destination appeared during operation"
    );
    fs::rename(stage.path(), output)?;
    Ok(())
}
