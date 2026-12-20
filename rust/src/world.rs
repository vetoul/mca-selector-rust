use crate::{
    region::Reader,
    selection::{Mask, Region, Selection},
};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct World {
    /// Directory containing level.dat, or the chosen standalone map.
    pub base: PathBuf,
    /// Directory containing region, entities and poi for the current dimension.
    pub root: PathBuf,
    pub dimensions: Vec<(String, PathBuf)>,
    pub dimension: usize,
    pub regions: BTreeMap<Region, Mask>,
    pub count: u64,
}
pub fn positions(dir: &Path) -> Result<Vec<Region>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(r) = entry.file_name().to_str().and_then(Region::parse) {
            out.push(r);
        }
    }
    out.sort_unstable();
    Ok(out)
}
fn collect_dimensions(
    dir: &Path,
    ns: &str,
    prefix: &str,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<()> {
    ensure!(prefix.len() < 512, "dimension path too long");
    for item in fs::read_dir(dir)? {
        let item = item?;
        if !item.file_type()?.is_dir() || item.path().is_symlink() {
            continue;
        }
        let name = format!("{prefix}{}", item.file_name().to_string_lossy());
        if item.path().join("region").is_dir() {
            out.push((format!("{ns}:{name}"), item.path()));
        } else {
            collect_dimensions(&item.path(), ns, &format!("{name}/"), out)?;
        }
    }
    Ok(())
}
impl World {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_dimension(path, None)
    }
    pub fn open_dimension(path: &Path, requested: Option<&str>) -> Result<Self> {
        let path = path.canonicalize()?;
        let base =
            if path.file_name().is_some_and(|n| n == "region") && !path.join("region").is_dir() {
                path.parent().unwrap_or(&path).to_owned()
            } else {
                path
            };
        let mut dimensions = Vec::new();
        for (id, dir) in [
            ("minecraft:overworld", ""),
            ("minecraft:the_nether", "DIM-1"),
            ("minecraft:the_end", "DIM1"),
        ] {
            let dim = base.join(dir);
            if dim.join("region").is_dir() {
                dimensions.push((id.to_string(), dim));
            }
        }
        let custom = base.join("dimensions");
        if custom.is_dir() {
            for ns in fs::read_dir(&custom)? {
                let ns = ns?;
                if ns.file_type()?.is_dir() {
                    collect_dimensions(
                        &ns.path(),
                        &ns.file_name().to_string_lossy(),
                        "",
                        &mut dimensions,
                    )?;
                }
            }
        }
        dimensions.sort_by_key(|(id, _)| (id != "minecraft:overworld", id.clone()));
        dimensions.dedup_by(|a, b| a.0 == b.0);
        ensure!(
            !dimensions.is_empty(),
            "No Java region data found in {}",
            base.display()
        );
        let dimension = if let Some(id) = requested {
            dimensions
                .iter()
                .position(|(name, _)| name == id || name.strip_prefix("minecraft:") == Some(id))
                .ok_or_else(|| anyhow::anyhow!("unknown dimension {id}"))?
        } else {
            0
        };
        let root = dimensions[dimension].1.clone();
        let dir = root.join("region");
        ensure!(dir.is_dir(), "No region folder in {}", root.display());
        let positions = positions(&dir)?;
        let regions = positions
            .par_iter()
            .map(|&r| Ok((r, Reader::open(&dir, r)?.mask)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let count = regions.values().map(|m| m.len() as u64).sum();
        Ok(Self {
            base,
            dimension,
            dimensions,
            root,
            regions,
            count,
        })
    }
    pub fn selected(&self, selection: &Selection) -> Selection {
        let mut out = Selection::default();
        for (&r, &mask) in &self.regions {
            out.set_mask(r, mask.intersect(selection.mask(r)));
        }
        out
    }
    pub fn count_selected(&self, selection: &Selection) -> u64 {
        let n: u64 = selection
            .regions
            .iter()
            .map(|(r, m)| {
                self.regions
                    .get(r)
                    .map_or(0, |a| a.intersect(*m).len() as u64)
            })
            .sum();
        if selection.inverted {
            self.count - n
        } else {
            n
        }
    }
    /// Inclusive chunk bounds, excluding unused space in the outer regions.
    pub fn chunk_bounds(&self) -> Option<((i32, i32), (i32, i32))> {
        let mut lo = (i32::MAX, i32::MAX);
        let mut hi = (i32::MIN, i32::MIN);
        for (&region, mask) in &self.regions {
            if let Some((first, last)) = mask.bounds() {
                let a = region.chunk(first);
                let b = region.chunk(last);
                lo = (lo.0.min(a.0), lo.1.min(a.1));
                hi = (hi.0.max(b.0), hi.1.max(b.1));
            }
        }
        (lo.0 <= hi.0).then_some((lo, hi))
    }
    pub fn bounds(&self) -> Option<(Region, Region)> {
        let mut min = *self.regions.keys().next()?;
        let mut max = min;
        for r in self.regions.keys() {
            min.0 = min.0.min(r.0);
            min.1 = min.1.min(r.1);
            max.0 = max.0.max(r.0);
            max.1 = max.1.max(r.1);
        }
        Some((min, max))
    }
}
