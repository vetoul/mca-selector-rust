//! Detect stale offline edits without hashing or decoding the whole world.
//! This is a guard against accidental changes, not a filesystem snapshot.
use super::{Layers, Region, World, WorldPathError};
use crate::{region::LAYERS, write_progress::WriteProgress};
use anyhow::{Context, Result, ensure};
use std::{fs, io::ErrorKind, path::Path};

#[cfg(windows)]
#[path = "windows_inventory.rs"]
mod windows;

#[cfg(windows)]
use windows::Stamp;

#[cfg(not(windows))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    written: std::time::SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

#[cfg(not(windows))]
impl Stamp {
    fn new(meta: fs::Metadata) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.is_file(), "Expected a regular file");
        Ok(Self {
            bytes: meta.len(),
            written: meta.modified()?,
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    fn read(path: &Path) -> Result<Self> {
        Self::new(fs::symlink_metadata(path)?)
    }

    fn key(&self) -> String {
        let written = match self.written.duration_since(std::time::UNIX_EPOCH) {
            Ok(t) => t.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        };
        #[cfg(unix)]
        return format!(
            "{}:{written}:{}:{}",
            self.bytes, self.changed.0, self.changed.1
        );
        #[cfg(not(unix))]
        format!("{}:{written}", self.bytes)
    }
}

impl Stamp {
    fn level(base: &Path) -> Result<Option<Self>> {
        let path = base.join("level.dat");
        match Self::read(&path) {
            Ok(stamp) => Ok(Some(stamp)),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(e) => Err(e).with_context(|| format!("Checking {}", path.display())),
        }
    }
}

/// Include metadata changes in both detail and overview cache keys. The extra
/// field also invalidates entries written with the old length/mtime keys.
pub(crate) fn fingerprint(path: &Path) -> Result<String> {
    Ok(Stamp::read(path)?.key())
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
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
    /// key was added or removed. Equal keys have different metadata.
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

    fn insert(&mut self, name: &str, stamp: impl FnOnce() -> Result<Stamp>) -> Result<()> {
        let load = || stamp().with_context(|| format!("Checking {name}"));
        if let Some(r) = Region::parse(name) {
            self.regions.push((r, load()?));
        } else if let Some(c) = external_coords(name) {
            self.external.push((c, load()?));
        }
        Ok(())
    }

    fn read(path: &Path, check: &impl Fn() -> Result<()>) -> Result<Self> {
        #[cfg(windows)]
        let mut files = match windows::inventory(path, check)? {
            Some(files) => files,
            None => Self::portable(path, check)?,
        };
        #[cfg(not(windows))]
        let mut files = Self::portable(path, check)?;
        files.regions.sort_unstable_by_key(|(r, _)| *r);
        files.external.sort_unstable_by_key(|(c, _)| *c);
        Ok(files)
    }

    fn portable(path: &Path, check: &impl Fn() -> Result<()>) -> Result<Self> {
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
            files.insert(name, || Stamp::new(entry.metadata()?))?;
        }
        Ok(files)
    }
}

/// The metadata corresponding to the loaded dimension and its three Anvil layers.
#[derive(Clone, Default, Debug)]
pub struct Revision {
    level: Option<Stamp>,
    layers: [Files; 3],
}

/// The directory key can rule out a cache hit. On NTFS it cannot confirm
/// one on its own because changes through another link can be missing.
pub(crate) struct TerrainStamp<'a> {
    pub(crate) region: Region,
    stamp: &'a Stamp,
}

impl TerrainStamp<'_> {
    pub(crate) fn key(&self) -> String {
        self.stamp.key()
    }

    pub(crate) fn current(&self, _dir: &Path) -> bool {
        #[cfg(windows)]
        return self.stamp.current(&_dir.join(self.region.name()));
        #[cfg(not(windows))]
        true
    }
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

    /// Scope a persistent coordinate check to a filesystem that reports
    /// changes even when a program restores a region's modification time.
    pub(crate) fn volume(path: &Path) -> Option<u64> {
        #[cfg(windows)]
        return windows::ntfs_volume(path).map(u64::from);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(path.metadata().ok()?.dev())
        }
        #[cfg(not(any(windows, unix)))]
        None
    }

    pub(crate) fn terrain_stamp(&self, region: Region) -> Option<TerrainStamp<'_>> {
        let files = &self.layers[0].regions;
        let i = files.binary_search_by_key(&region, |(r, _)| *r).ok()?;
        let stamp = &files[i].1;
        #[cfg(windows)]
        if !stamp.persistent() {
            return None;
        }
        Some(TerrainStamp { region, stamp })
    }

    /// Cheap cross-window copy guard. Hash the sorted, already indexed
    /// metadata rather than reopening any source files. A region file is
    /// shared by all its chunks, while each external record is independent.
    pub fn selection_stamp(&self, selected: &crate::selection::Selection) -> [u8; 32] {
        use sha2::{Digest, Sha256};

        let mut digest = Sha256::new().chain_update(b"clipboard-selection-v1");
        for (layer, files) in self.layers.iter().enumerate() {
            let mut add = |kind: u8, x: i32, z: i32, stamp: &Stamp| {
                digest.update([layer as u8, kind]);
                digest.update(x.to_be_bytes());
                digest.update(z.to_be_bytes());
                digest.update(stamp.key());
                digest.update([0]);
            };
            for &(region, ref stamp) in &files.regions {
                if !selected.mask(region).is_empty() {
                    add(0, region.0, region.1, stamp);
                }
            }
            for &((x, z), ref stamp) in &files.external {
                if selected.contains(x, z) {
                    add(1, x, z, stamp);
                }
            }
        }
        digest.finalize().into()
    }

    /// Unique saved region positions, including those without terrain.
    /// Iterate small CSVs directly. Otherwise merge the three sorted file
    /// lists so shared coordinates receive a single filter callback.
    pub(crate) fn selected_regions(
        &self,
        limit: Option<&crate::selection::Selection>,
    ) -> Vec<Region> {
        if let Some(selection) = limit
            && !selection.inverted
            && selection.regions.len() <= self.layers[0].regions.len() / 4
        {
            return selection
                .regions
                .keys()
                .copied()
                .filter(|&r| LAYERS.iter().any(|layer| self.has_region(layer, r)))
                .collect();
        }
        let mut layers = self
            .layers
            .each_ref()
            .map(|files| files.regions.iter().map(|&(r, _)| r).peekable());
        let mut regions = Vec::with_capacity(self.layers[0].regions.len());
        while let Some(r) = layers
            .iter_mut()
            .filter_map(|files| files.peek().copied())
            .min()
        {
            for files in &mut layers {
                files.next_if_eq(&r);
            }
            if limit.is_none_or(|s| !s.mask(r).is_empty()) {
                regions.push(r);
            }
        }
        regions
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
        self.check_revision_while(|| progress.check())?;
        // An export or a partial import can skip whole regions. On Windows
        // the directory entry alone cannot vouch for a file we never open.
        #[cfg(windows)]
        for (files, layer) in self.revision.layers.iter().zip(LAYERS) {
            files.confirm_for_save(self.layers.dir(layer), progress)?;
        }
        Ok(())
    }

    pub(crate) fn check_revision_while(&self, check: impl Fn() -> Result<()>) -> Result<()> {
        if self.is_terrain_only() {
            super::loose_terrain::check_folder(&self.base)?;
        }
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

#[cfg(test)]
#[test]
fn selected_regions_merge_layers_and_obey_limits() -> Result<()> {
    use crate::{
        region::Writer,
        selection::{Mask, Selection},
    };
    let tmp = tempfile::tempdir()?;
    for (layer, positions) in [
        ("region", &[-5, -4, -3, -2, 0, 1, 2, 3][..]),
        ("entities", &[-7, -1, 0, 4][..]),
        ("poi", &[-6, -1, 0, 5][..]),
    ] {
        let dir = tmp.path().join(layer);
        fs::create_dir(&dir)?;
        for &x in positions {
            Writer::create(&dir.join(Region(x, 0).name()))?.finish()?;
        }
    }
    let world = World::open(tmp.path())?;
    let positions = |limit: Option<&Selection>| world.revision.selected_regions(limit);
    assert_eq!(
        positions(None),
        (-7..=5).map(|x| Region(x, 0)).collect::<Vec<_>>()
    );
    let mut within = Selection::default();
    assert!(positions(Some(&within)).is_empty());
    within.set(-32, 0, true);
    within.set(320, 0, true);
    assert_eq!(positions(Some(&within)), [Region(-1, 0)]);
    within.set(160, 0, true);
    assert_eq!(positions(Some(&within)), [Region(-1, 0), Region(5, 0)]);
    within.inverted = true;
    within.set_mask(Region(-1, 0), Mask::default());
    assert_eq!(
        positions(Some(&within)),
        (-7..=5)
            .filter(|&x| x != -1)
            .map(|x| Region(x, 0))
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires the generated 4,194,304-chunk fixture"]
fn time_revision_checks() -> Result<()> {
    use std::time::Instant;
    let source = std::env::var_os("MCA_SELECTOR_SCALE_FIXTURE").unwrap();
    let start = Instant::now();
    let world = World::open(source.as_ref())?;
    let opened = start.elapsed();
    assert_eq!(world.count, 4_194_304);
    assert_eq!(world.revision.terrain().len(), 4096);
    let progress = WriteProgress::default();
    let mut samples = [Vec::new(), Vec::new()];
    for trial in 0..=25 {
        for mode in [trial % 2, 1 - trial % 2] {
            let start = Instant::now();
            if mode == 0 {
                world.check_revision_while(|| Ok(()))?;
            } else {
                world.check_revision(&progress)?;
            }
            if trial > 0 {
                samples[mode].push(start.elapsed());
            }
        }
    }
    eprintln!("open {opened:?}");
    for (label, mut times) in ["directory", "save"].into_iter().zip(samples) {
        times.sort_unstable();
        eprintln!("{label} median {:?}, max {:?}", times[12], times[24]);
    }
    Ok(())
}
