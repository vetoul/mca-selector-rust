//! Copy-on-write operations on a closed, offline world. The original is never opened for writing.
use crate::{
    region::{LAYERS, Reader, Writer, encode},
    selection::{Mask, Region, Selection},
    world::{World, positions},
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use rayon::prelude::*;
use std::{collections::BTreeSet, fs, path::Path};

pub enum Edit<'a> {
    Export,
    Delete,
    Compact,
    Import { source: &'a World, overwrite: bool },
    Change(&'a Changes),
}

pub struct Changes(Vec<(&'static str, Value)>, bool);
impl Changes {
    pub fn parse(s: &str, force: bool) -> Result<Self> {
        let mut changes = Vec::new();
        for clause in s.split(',') {
            let (field, value) = clause.split_once('=').context("expected field=value")?;
            let v = value.trim().trim_matches('"');
            let pair = match field.trim().to_ascii_lowercase().as_str() {
                "inhabitedtime" => ("InhabitedTime", Value::Long(v.parse()?)),
                "lastupdate" => ("LastUpdate", Value::Long(v.parse()?)),
                "lightpopulated" => ("LightPopulated", Value::Byte(v.parse()?)),
                "terrainpopulated" => ("TerrainPopulated", Value::Byte(v.parse()?)),
                "islighton" => ("isLightOn", Value::Byte(v.parse()?)),
                "dataversion" => ("DataVersion", Value::Int(v.parse()?)),
                "status" if !v.is_empty() => ("Status", Value::String(v.to_owned())),
                name => bail!("unsupported field or value for {name}"),
            };
            changes.push(pair);
        }
        Ok(Self(changes, force))
    }
    fn apply(&self, nbt: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut root: Value = fastnbt::from_bytes(nbt)?;
        let Value::Compound(ref mut map) = root else {
            bail!("expected a compound")
        };
        let mut changed = false;
        for (name, value) in &self.0 {
            let tags = if *name == "DataVersion" {
                &mut *map
            } else if let Some(Value::Compound(level)) = map.get_mut("Level") {
                level
            } else {
                &mut *map
            };
            if tags.contains_key(*name) || self.1 {
                tags.insert(name.to_string(), value.clone());
                changed = true;
            }
        }
        if !changed {
            return Ok(None);
        }
        let encoded = fastnbt::to_bytes(&root)?;
        let decoded: Value = fastnbt::from_bytes(&encoded)?;
        ensure!(decoded == root, "edited chunk failed NBT round trip");
        Ok(Some(encode(&encoded)?))
    }
}

fn copy_auxiliary(src: &Path, dst: &Path, root: bool) -> Result<()> {
    for item in fs::read_dir(src)? {
        let item = item?;
        let name = item.file_name();
        if root && (name == "session.lock" || LAYERS.iter().any(|&layer| name == layer)) {
            continue;
        }
        let target = dst.join(name);
        let ty = item.file_type()?;
        if ty.is_dir() {
            ensure!(!item.path().is_symlink(), "linked directory in source");
            fs::create_dir(&target)?;
            copy_auxiliary(&item.path(), &target, false)?;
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
        let mut method;
        if let Edit::Change(changes) = edit
            && layer == "region"
            && selected.contains(i)
        {
            method = reader.decode(i, &mut buf, &mut nbt)?;
            if let Some(raw) = changes.apply(&nbt)? {
                method = 2;
                buf = raw;
            }
        } else {
            method = reader.raw(i, &mut buf)?;
        }
        if method & 128 != 0 {
            let ext = reader.external(i);
            fs::copy(&ext, dst.join(ext.file_name().unwrap()))?;
        }
        writer.push(i, reader.slots[i].timestamp, &buf)?;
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
        !parent.starts_with(world.root.canonicalize()?),
        "destination inside source world"
    );
    let mut roots = vec![world.root.as_path()];
    if let Edit::Import { source, .. } = &edit {
        ensure!(
            !parent.starts_with(source.root.canonicalize()?),
            "destination inside import world"
        );
        roots.push(&source.root);
    }
    let stage = tempfile::Builder::new()
        .prefix(".mca-stage-")
        .tempdir_in(&parent)?;
    if !matches!(edit, Edit::Export) {
        copy_auxiliary(&world.root, stage.path(), true)?;
    }
    for layer in LAYERS {
        let dst = stage.path().join(layer);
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
