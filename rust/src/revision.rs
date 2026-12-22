//! Detect stale offline edits without hashing or decoding the whole world.
//! Directory entries already contain length and write time on Windows.
//! This is a guard against accidental changes, not a filesystem snapshot.
use super::{Layers, Region, World, WorldPathError};
use crate::{region::LAYERS, write_progress::WriteProgress};
use anyhow::{Context, Result, ensure};
use std::{fs, io::ErrorKind, path::Path, time::SystemTime};

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    written: SystemTime,
}
impl Stamp {
    fn new(meta: fs::Metadata) -> Result<Self> {
        ensure!(meta.is_file(), "Expected a regular file");
        Ok(Self {
            bytes: meta.len(),
            written: meta.modified()?,
        })
    }
    fn level(base: &Path) -> Result<Option<Self>> {
        match fs::symlink_metadata(base.join("level.dat")) {
            Ok(meta) => Ok(Some(Self::new(meta)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Files {
    regions: Vec<(Region, Stamp)>,
    external: Vec<((i32, i32), Stamp)>,
}

pub(crate) fn external_coords(name: &str) -> Option<(i32, i32)> {
    let (x, z) = name
        .strip_prefix("c.")?
        .strip_suffix(".mcc")?
        .split_once('.')?;
    let (x, z) = (x.parse::<i32>().ok()?, z.parse::<i32>().ok()?);
    (format!("c.{x}.{z}.mcc") == name).then_some((x, z))
}

impl Files {
    /// Entries are sorted by coordinate. At the first mismatch, the smaller
    /// key was added or removed. Equal keys have different size or write time.
    /// Allocate a file name only on failure.
    fn changed_file(&self, current: &Self) -> Option<String> {
        fn first<K: Ord + Copy>(old: &[(K, Stamp)], new: &[(K, Stamp)]) -> Option<K> {
            for (a, b) in old.iter().zip(new) {
                if a != b {
                    return Some(a.0.min(b.0));
                }
            }
            old.get(new.len())
                .or_else(|| new.get(old.len()))
                .map(|v| v.0)
        }

        first(&self.regions, &current.regions)
            .map(Region::name)
            .or_else(|| {
                first(&self.external, &current.external).map(|(x, z)| format!("c.{x}.{z}.mcc"))
            })
    }

    fn read(path: &Path, check: &impl Fn() -> Result<()>) -> Result<Self> {
        let mut files = Self::default();
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(files),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            check()?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let stamp =
                || Stamp::new(entry.metadata()?).with_context(|| format!("Checking {name}"));
            if let Some(r) = Region::parse(name) {
                files.regions.push((r, stamp()?));
            } else if let Some(c) = external_coords(name) {
                files.external.push((c, stamp()?));
            }
        }
        files.regions.sort_unstable_by_key(|(r, _)| *r);
        files.external.sort_unstable_by_key(|(c, _)| *c);
        Ok(files)
    }
}

/// The metadata corresponding to the loaded dimension and its three Anvil layers.
#[derive(Default, Debug)]
pub struct Revision {
    level: Option<Stamp>,
    layers: [Files; 3],
}

impl Revision {
    pub(super) fn read(
        base: &Path,
        layers: &Layers,
        check: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        let mut result = Self {
            level: Stamp::level(base)?,
            ..Self::default()
        };
        for (files, name) in result.layers.iter_mut().zip(LAYERS) {
            check()?;
            *files =
                Files::read(layers.dir(name), check).with_context(|| format!("Indexing {name}"))?;
        }
        Ok(result)
    }

    pub(crate) fn sidecar_regions(&self) -> impl Iterator<Item = Region> + '_ {
        self.layers[1..]
            .iter()
            .flat_map(|files| files.regions.iter().map(|(r, _)| *r))
    }

    fn files(&self, layer: &str) -> &Files {
        let index = LAYERS
            .iter()
            .position(|&name| name == layer)
            .expect("unknown Anvil layer");
        &self.layers[index]
    }

    pub(crate) fn regions(&self, layer: &str) -> impl ExactSizeIterator<Item = Region> + '_ {
        self.files(layer).regions.iter().map(|(r, _)| *r)
    }

    pub(crate) fn has_region(&self, layer: &str, region: Region) -> bool {
        self.files(layer)
            .regions
            .binary_search_by_key(&region, |(r, _)| *r)
            .is_ok()
    }

    pub(super) fn terrain(&self) -> impl ExactSizeIterator<Item = Region> + '_ {
        self.regions("region")
    }
}

impl World {
    pub(crate) fn check_revision(&self, progress: &WriteProgress) -> Result<()> {
        self.check_revision_while(|| progress.check())
    }

    pub(crate) fn check_revision_while(&self, check: impl Fn() -> Result<()>) -> Result<()> {
        check()?;
        ensure!(
            self.revision.level == Stamp::level(&self.base)?,
            WorldPathError::Changed(self.base.join("level.dat"))
        );
        for (expected, name) in self.revision.layers.iter().zip(LAYERS) {
            let path = self.layers.dir(name);
            let current = Files::read(path, &check)
                .with_context(|| format!("Checking {}", path.display()))?;
            if let Some(name) = expected.changed_file(&current) {
                anyhow::bail!(WorldPathError::Changed(path.join(name)));
            }
        }
        Ok(())
    }
}
