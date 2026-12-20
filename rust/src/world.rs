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
    pub root: PathBuf,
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
impl World {
    pub fn open(path: &Path) -> Result<Self> {
        let root =
            if path.file_name().is_some_and(|n| n == "region") && !path.join("region").is_dir() {
                path.parent().unwrap_or(path)
            } else {
                path
            }
            .to_owned();
        let dir = root.join("region");
        ensure!(dir.is_dir(), "No region folder in {}", root.display());
        let positions = positions(&dir)?;
        let regions = positions
            .par_iter()
            .map(|&r| Ok((r, Reader::open(&dir, r)?.mask)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let count = regions.values().map(|m| m.len() as u64).sum();
        Ok(Self {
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
