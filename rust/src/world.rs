use crate::{
    query::Progress,
    region::Reader,
    selection::{Mask, Region, Selection, StoredMask},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[path = "revision.rs"]
mod revision;
pub use revision::Revision;
pub(crate) use revision::{external_coords, fingerprint};

#[path = "loose_terrain.rs"]
mod loose_terrain;

#[path = "paste_index.rs"]
mod paste_index;
pub use paste_index::PasteIndex;

/// Keep validation failures distinct from paths and arbitrary I/O messages.
/// The desktop can give recovery advice while retaining the CLI diagnostic.
#[derive(Debug)]
pub enum WorldPathError {
    Inaccessible(PathBuf),
    NotDirectory(PathBuf),
    InvalidLayer(&'static str, PathBuf),
    NoRegions(PathBuf),
    MissingRegionFolder(PathBuf),
    DestinationExists(PathBuf),
    InsideWorld(PathBuf),
    InsideImport(PathBuf),
    Changed(PathBuf),
}

impl std::fmt::Display for WorldPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (message, path) = match self {
            Self::Inaccessible(path) => ("Cannot access world folder", path),
            Self::NotDirectory(path) => ("world must be a directory", path),
            Self::InvalidLayer(name, path) => {
                return write!(f, "invalid {name} directory: {}", path.display());
            }
            Self::NoRegions(path) => {
                return write!(f, "No Java region data found in {}", path.display());
            }
            Self::MissingRegionFolder(path) => {
                return write!(f, "No region folder in {}", path.display());
            }
            Self::DestinationExists(path) => ("destination must be a new directory", path),
            Self::InsideWorld(path) => ("destination inside source world", path),
            Self::InsideImport(path) => ("destination inside import world", path),
            Self::Changed(path) => {
                return write!(
                    f,
                    "{} changed. Reload the world before continuing.",
                    path.display()
                );
            }
        };
        write!(f, "{message}: {}", path.display())
    }
}

impl std::error::Error for WorldPathError {}

/// Minecraft normally keeps all three layers below the dimension folder.
/// A split save can point each layer at its own directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layers {
    pub region: PathBuf,
    pub poi: PathBuf,
    pub entities: PathBuf,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Overrides<'a> {
    pub region: Option<&'a Path>,
    pub poi: Option<&'a Path>,
    pub entities: Option<&'a Path>,
}

impl<'a> Overrides<'a> {
    pub fn get(self, layer: &str) -> Option<&'a Path> {
        match layer {
            "region" => self.region,
            "entities" => self.entities,
            "poi" => self.poi,
            _ => None,
        }
    }
    pub fn any(self) -> bool {
        self.region.is_some() || self.poi.is_some() || self.entities.is_some()
    }
}

impl Layers {
    pub fn standard(root: &Path) -> Self {
        Self {
            region: root.join("region"),
            poi: root.join("poi"),
            entities: root.join("entities"),
        }
    }

    fn resolve(root: &Path, paths: Overrides) -> Result<Self> {
        let dir = |layer: &'static str| -> Result<PathBuf> {
            if let Some(value) = paths.get(layer) {
                ensure!(
                    value.is_dir(),
                    WorldPathError::InvalidLayer(layer, value.to_owned())
                );
                value
                    .canonicalize()
                    .with_context(|| WorldPathError::InvalidLayer(layer, value.to_owned()))
            } else {
                Ok(root.join(layer))
            }
        };
        Ok(Self {
            region: dir("region")?,
            poi: dir("poi")?,
            entities: dir("entities")?,
        })
    }

    /// A staged copy moves custom input layers into the standard folders.
    /// Never consume another dimension or an enclosing directory as a layer.
    fn validate(&self, base: &Path, root: &Path, dimensions: &[(String, PathBuf)]) -> Result<()> {
        use crate::region::LAYERS;
        let overlaps = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
        for (i, name) in LAYERS.iter().enumerate() {
            let dir = self.dir(name);
            for other in &LAYERS[..i] {
                ensure!(
                    !overlaps(dir, self.dir(other)),
                    "Overlapping {name} and {other} directories"
                );
            }
            if dir == root.join(name) {
                continue;
            }
            ensure!(
                !base.starts_with(dir),
                "The {name} directory contains the world"
            );
            for (_, dim) in dimensions {
                ensure!(
                    !dim.starts_with(dir)
                        && !LAYERS.iter().any(|layer| overlaps(dir, &dim.join(layer))),
                    "The {name} directory overlaps a standard world layer or dimension"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn dir(&self, name: &str) -> &Path {
        match name {
            "region" => &self.region,
            "poi" => &self.poi,
            "entities" => &self.entities,
            _ => unreachable!("layer name validated at input"),
        }
    }
}

#[derive(Debug)]
pub struct World {
    /// Directory containing level.dat, or the chosen standalone map.
    pub base: PathBuf,
    /// Directory containing region, entities and poi for the current dimension.
    pub root: PathBuf,
    pub layers: Layers,
    pub revision: Revision,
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
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    ensure!(prefix.len() < 512, "dimension path too long");
    // A dimension can also be a prefix of another ID (sky and sky/moon).
    // Only the dimension's storage layers are leaves. Never walk their
    // potentially large Anvil inventories just to populate the picker.
    let dimension = !prefix.is_empty() && dir.join("region").is_dir();
    if dimension {
        out.push((format!("{ns}:{prefix}"), dir.to_owned()));
    }
    for item in fs::read_dir(dir)? {
        check()?;
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let name = item.file_name();
        if dimension && crate::region::LAYERS.iter().any(|&layer| name == layer) {
            continue;
        }
        let path = item.path();
        if path.is_symlink() {
            continue;
        }
        let child = if prefix.is_empty() {
            name.to_string_lossy()
        } else {
            format!("{prefix}/{}", name.to_string_lossy()).into()
        };
        collect_dimensions(&path, ns, &child, out, check)?;
    }
    Ok(())
}

// A partially migrated save can contain both layouts. The picker and
// history need distinct keys, but NBT always uses the logical registry ID.
const VANILLA_FOLDERS: [(&str, &str); 3] = [
    ("minecraft:overworld", "dimensions/minecraft/overworld"),
    ("minecraft:the_nether", "dimensions/minecraft/the_nether"),
    ("minecraft:the_end", "dimensions/minecraft/the_end"),
];

/// Return the Minecraft dimension ID for a picker key, including keys
/// that disambiguate two physical folders for the same dimension.
pub fn dimension_id(key: &str) -> &str {
    VANILLA_FOLDERS
        .iter()
        .find_map(|&(id, path)| (path == key).then_some(id))
        .unwrap_or(key)
}

/// Pre-datapack mod dimensions have signed decimal folder names. Keep the
/// spelling as the picker ID so e.g. DIM07 and DIM7 never alias on disk.
pub(crate) fn legacy_number(name: &str) -> Option<&str> {
    let number = name.strip_prefix("DIM")?;
    let digits = number.strip_prefix('-').unwrap_or(number);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(number)
}

fn legacy_id(name: &str) -> Option<&str> {
    match name {
        "DIM-1" => Some("minecraft:the_nether"),
        "DIM1" => Some("minecraft:the_end"),
        _ => legacy_number(name).map(|_| name),
    }
}

/// A dimension opened by itself is still the root of the requested copy.
/// Infer its ID only from an enclosing save, without indexing any siblings.
/// This matters when relocating dimension-qualified positions during paste.
fn standalone_id(root: &Path) -> Option<String> {
    if root.join("level.dat").try_exists().ok()? {
        return None;
    }
    let parent = root.parent()?;
    if let Some(id) = legacy_id(root.file_name()?.to_str()?)
        && parent.join("level.dat").is_file()
    {
        return Some(id.into());
    }
    for folder in parent.ancestors().skip(1) {
        if folder.file_name().is_some_and(|n| n == "dimensions")
            && folder.parent()?.join("level.dat").is_file()
        {
            let mut parts = root.strip_prefix(folder).ok()?.iter();
            let namespace = parts.next()?.to_str()?;
            let path = parts
                .map(|p| p.to_str())
                .collect::<Option<Vec<_>>>()?
                .join("/");
            return Some(format!("{namespace}:{path}"));
        }
    }
    None
}

/// Resolved paths and the Anvil file inventory, before reading region headers.
#[derive(Clone)]
pub(crate) struct WorldFiles {
    pub(crate) base: PathBuf,
    dimension: usize,
    dimensions: Vec<(String, PathBuf)>,
    pub(crate) root: PathBuf,
    pub(crate) layers: Layers,
    pub(crate) revision: Revision,
}

impl World {
    /// Level.isInSpawnableBounds includes block −30,000,000 and excludes
    /// +30,000,000 on X and Z. This limits placement, not reading region files.
    pub const HORIZONTAL_CHUNKS: std::ops::Range<i32> = -1_875_000..1_875_000;

    pub fn open(path: &Path) -> Result<Self> {
        Self::open_dimension(path, None)
    }
    pub fn open_dimension(path: &Path, requested: Option<&str>) -> Result<Self> {
        Self::open_layers(path, requested, Overrides::default())
    }

    pub fn open_layers(path: &Path, requested: Option<&str>, paths: Overrides) -> Result<Self> {
        let files = WorldFiles::resolve(path, requested, paths, &|| Ok(()))?;
        files.index(|| Ok(()), || {})
    }

    /// A newly discovered legacy sibling can change a modern dimension's
    /// picker key. Keep its storage key stable across either layout.
    pub fn stored_dimension(&self) -> &str {
        if self.is_terrain_only() {
            return Self::TERRAIN_ONLY;
        }
        let name = &self.dimensions[self.dimension].0;
        VANILLA_FOLDERS
            .iter()
            .find_map(|&(id, key)| {
                (id == name && self.root.strip_prefix(&self.base).ok() == Some(Path::new(key)))
                    .then_some(key)
            })
            .unwrap_or(name)
    }

    /// Reopen a previously indexed dimension. Resolve only against freshly
    /// discovered entries, before reading headers or applying layer overrides.
    /// Older records without a folder must identify exactly one candidate.
    pub fn reopen_layers(
        base: &Path,
        key: &str,
        folder: Option<&Path>,
        paths: Overrides,
        progress: &Progress,
    ) -> Result<Self> {
        Self::saved_files(base, key, folder, paths, progress)?.index_tracked(progress)
    }

    fn saved_files(
        base: &Path,
        key: &str,
        folder: Option<&Path>,
        paths: Overrides,
        progress: &Progress,
    ) -> Result<WorldFiles> {
        let check = || check_open(progress);
        check()?;
        if key == Self::TERRAIN_ONLY {
            ensure!(
                folder == Some(base)
                    && paths.region == Some(base)
                    && paths.poi.is_none()
                    && paths.entities.is_none()
                    && base.canonicalize()? == base,
                "The world paths changed. Reopen this world."
            );
            return WorldFiles::terrain(base.to_owned(), progress);
        }
        let list = DimensionList::read(base, paths.region.is_some(), &check)?;
        let id = dimension_id(key);
        let mut matches = list.entries.iter().filter(|(name, path)| {
            let found = dimension_id(name);
            (found == id || found.strip_prefix("minecraft:") == Some(id))
                && folder.is_none_or(|saved| path == saved)
                && (key == id || path.strip_prefix(&list.base).ok() == Some(Path::new(key)))
        });
        let (name, _) = matches
            .next()
            .context("The world paths changed. Reopen this world.")?;
        ensure!(
            matches.next().is_none(),
            "The world paths changed. Reopen this world."
        );
        let selected = name.clone();
        list.resolve(Some(&selected), paths, &check)
    }

    /// Read a complete dimension index or discard it. Check between directory
    /// entries and region reads so stopping does not require draining the queue.
    pub fn open_layers_tracked(
        path: &Path,
        requested: Option<&str>,
        paths: Overrides,
        progress: &Progress,
    ) -> Result<Self> {
        let list = DimensionList::read(path, paths.region.is_some(), &|| check_open(progress))?;
        list.open_layers(requested, paths, progress)
    }
}

fn check_open(progress: &Progress) -> Result<()> {
    ensure!(!progress.cancelled(), "World load cancelled");
    Ok(())
}

/// Dimension IDs and folders, before inventorying any region or sidecar files.
/// This allows choosing a dimension even if a different one is unreadable.
pub struct DimensionList {
    base: PathBuf,
    entries: Vec<(String, PathBuf)>,
}

impl DimensionList {
    pub fn discover(path: &Path, progress: &Progress) -> Result<Self> {
        Self::read(path, false, &|| check_open(progress))
    }

    pub fn open(self, requested: Option<&str>, progress: &Progress) -> Result<World> {
        self.open_layers(requested, Overrides::default(), progress)
    }

    fn open_layers(
        self,
        requested: Option<&str>,
        paths: Overrides,
        progress: &Progress,
    ) -> Result<World> {
        let check = || check_open(progress);
        check()?;
        self.resolve(requested, paths, &check)?
            .index_tracked(progress)
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    pub fn entries(&self) -> &[(String, PathBuf)] {
        &self.entries
    }
}

impl WorldFiles {
    fn index_tracked(self, progress: &Progress) -> Result<World> {
        progress.begin_regions(self.revision.terrain().len());
        self.index(|| check_open(progress), || progress.finish_region())
    }

    fn index(
        self,
        check: impl Fn() -> Result<()> + Sync,
        finish: impl Fn() + Sync,
    ) -> Result<World> {
        self.index_with(check, finish, |_| None)
    }

    pub(crate) fn index_with(
        self,
        check: impl Fn() -> Result<()> + Sync,
        finish: impl Fn() + Sync,
        verified: impl Fn(Region) -> Option<Mask> + Sync,
    ) -> Result<World> {
        check()?;
        let positions = self.revision.terrain().collect::<Vec<_>>();
        let regions = positions
            .par_iter()
            .map(|&r| {
                check()?;
                let mask = match verified(r) {
                    Some(mask) => mask,
                    None => Reader::occupancy(&self.layers.region, r)?,
                };
                finish();
                Ok((r, mask))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        check()?;
        Ok(self.with_index(regions))
    }

    /// Only finish a world once all terrain headers have been validated.
    pub(crate) fn with_index(self, regions: BTreeMap<Region, Mask>) -> World {
        debug_assert_eq!(regions.len(), self.revision.terrain().len());
        let count = regions.values().map(|m| m.len() as u64).sum();
        World {
            base: self.base,
            dimension: self.dimension,
            dimensions: self.dimensions,
            root: self.root,
            layers: self.layers,
            revision: self.revision,
            regions,
            count,
        }
    }

    pub(crate) fn resolve(
        path: &Path,
        requested: Option<&str>,
        paths: Overrides,
        check: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        let dimensions = DimensionList::read(path, paths.region.is_some(), check)?;
        dimensions.resolve(requested, paths, check)
    }
}

impl DimensionList {
    fn read(path: &Path, explicit: bool, check: &impl Fn() -> Result<()>) -> Result<Self> {
        check()?;
        let path = path
            .canonicalize()
            .with_context(|| WorldPathError::Inaccessible(path.to_owned()))?;
        ensure!(path.is_dir(), WorldPathError::NotDirectory(path));
        let base = if !explicit
            && path.file_name().is_some_and(|n| n == "region")
            && !path.join("region").is_dir()
        {
            path.parent().unwrap_or(&path).to_owned()
        } else {
            path
        };
        let mut dimensions = Vec::new();
        if explicit || base.join("region").is_dir() {
            let id = standalone_id(&base).unwrap_or_else(|| "minecraft:overworld".into());
            dimensions.push((id, base.clone()));
        }
        // Only inspect candidate folders. Inventory their Anvil files after
        // the user picks a dimension, even if another one is unreadable.
        for entry in fs::read_dir(&base)? {
            check()?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(legacy_id) else {
                continue;
            };
            if entry.file_type()?.is_dir() {
                let dir = entry.path();
                if fs::symlink_metadata(dir.join("region")).is_ok_and(|m| m.is_dir()) {
                    dimensions.push((id.to_owned(), dir));
                }
            }
        }
        let custom = base.join("dimensions");
        if custom.is_dir() {
            for ns in fs::read_dir(&custom)? {
                check()?;
                let ns = ns?;
                if ns.file_type()?.is_dir() {
                    collect_dimensions(
                        &ns.path(),
                        &ns.file_name().to_string_lossy(),
                        "",
                        &mut dimensions,
                        check,
                    )?;
                }
            }
        }
        // Preserve the previous default in saves with no Overworld.
        let group = |id: &str| match id {
            "minecraft:overworld" => 0,
            _ if legacy_number(id).is_some() => 2,
            _ => 1,
        };
        dimensions.sort_by(|(a, _), (b, _)| group(a).cmp(&group(b)).then_with(|| a.cmp(b)));
        // The stable sort keeps the old folder first, as in earlier builds.
        // Give its modern counterpart a distinct, portable selection key.
        for group in dimensions.chunk_by_mut(|a, b| a.0 == b.0) {
            if group.len() == 1 {
                continue;
            }
            let id = &group[0].0;
            let Some((_, key)) = VANILLA_FOLDERS.iter().find(|(name, _)| name == id) else {
                anyhow::bail!("Ambiguous dimension {id}");
            };
            ensure!(
                group.len() == 2 && group[1].1 == base.join(key),
                "Ambiguous dimension {id}"
            );
            group[1].0 = (*key).to_owned();
        }
        ensure!(!dimensions.is_empty(), WorldPathError::NoRegions(base));
        Ok(Self {
            base,
            entries: dimensions,
        })
    }

    fn resolve(
        self,
        requested: Option<&str>,
        paths: Overrides,
        check: &impl Fn() -> Result<()>,
    ) -> Result<WorldFiles> {
        let Self {
            base,
            entries: dimensions,
        } = self;
        let dimension = if let Some(id) = requested {
            // An explicit folder key stays bound to its own folder even if
            // the older copy disappears between opening and reloading.
            let folder = VANILLA_FOLDERS
                .iter()
                .find_map(|&(_, key)| (id == key).then(|| base.join(key)));
            dimensions
                .iter()
                .position(|(name, path)| match &folder {
                    Some(folder) => path == folder,
                    None => name == id || name.strip_prefix("minecraft:") == Some(id),
                })
                .ok_or_else(|| anyhow::anyhow!("unknown dimension {id}"))?
        } else {
            0
        };
        let root = dimensions[dimension].1.clone();
        let layers = Layers::resolve(&root, paths)?;
        if paths.any() {
            layers.validate(&base, &root, &dimensions)?;
        }
        let dir = &layers.region;
        ensure!(dir.is_dir(), WorldPathError::MissingRegionFolder(root));
        let revision = Revision::read(&base, &layers, check)?;
        Ok(WorldFiles {
            base,
            dimension,
            dimensions,
            root,
            layers,
            revision,
        })
    }
}

impl World {
    /// The caller supplies a canonical existing parent directory.
    pub(crate) fn contains(&self, parent: &Path) -> bool {
        parent.starts_with(&self.base)
            || crate::region::LAYERS
                .iter()
                .any(|layer| parent.starts_with(self.layers.dir(layer)))
    }
    /// Walk the smaller map where possible. Keep empty intersections visible
    /// to callers so long-running operations can check for cancellation.
    pub(crate) fn selection_masks<'a>(
        &'a self,
        selection: &'a Selection,
    ) -> impl Iterator<Item = (Region, Mask)> + 'a {
        if !selection.inverted && selection.regions.len() < self.regions.len() {
            rayon::iter::Either::Left(selection.regions.iter().map(|(&r, mask)| {
                let present = self.regions.get(&r).copied().unwrap_or_default();
                (r, present.intersect(**mask))
            }))
        } else {
            rayon::iter::Either::Right(
                self.regions
                    .iter()
                    .map(|(&r, present)| (r, present.intersect(selection.mask(r)))),
            )
        }
    }

    pub(crate) fn has_chunk(&self, (x, z): (i32, i32)) -> bool {
        let (region, slot) = Region::at(x, z);
        self.regions
            .get(&region)
            .is_some_and(|mask| mask.contains(slot))
    }

    /// Check the other layers only when a selection misses all terrain.
    /// A small brush stroke should not scan the entire dimension, and a
    /// large imported mask should not open files outside the selection.
    pub fn has_selected_sidecars(
        &self,
        selection: &Selection,
        progress: &crate::operations::WriteProgress,
    ) -> Result<bool> {
        progress.before_dialog(|| {
            for layer in ["entities", "poi"] {
                let files = self.revision.regions(layer);
                let sparse = !selection.inverted && selection.regions.len() < files.len();
                let candidates = if sparse {
                    rayon::iter::Either::Left(selection.regions.keys().copied())
                } else {
                    rayon::iter::Either::Right(files)
                };
                for r in candidates {
                    progress.check()?;
                    let selected = selection.mask(r);
                    if selected.is_empty() || (sparse && !self.revision.has_region(layer, r)) {
                        continue;
                    }
                    let present = Reader::occupancy(self.layers.dir(layer), r)?;
                    if !present.intersect(selected).is_empty() {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
    }

    pub fn selected(&self, selection: &Selection) -> Selection {
        let mut out = Selection::default();
        for (r, mask) in self.selection_masks(selection) {
            if !mask.is_empty() {
                out.regions.insert(r, mask.into());
            }
        }
        out
    }
    pub(crate) fn single_chunk(&self, selection: &Selection) -> Result<(Region, usize)> {
        ensure!(
            self.count_selected(selection) == 1,
            "Select exactly one existing chunk to inspect"
        );
        let selected = self.selected(selection);
        let (&r, mask) = selected
            .regions
            .first_key_value()
            .context("missing selection")?;
        let i = mask.indices().next().context("empty selection")?;
        Ok((r, i))
    }
    pub fn count_selected(&self, selection: &Selection) -> u64 {
        // CSVs can be much larger or smaller than the loaded dimension.
        // Use lookups for sparse intersections and merge comparable maps
        // in key order to avoid one tree search per region on a broad edit.
        let masks = &selection.regions;
        let live = &self.regions;
        // No region holds more than 1,024 chunks. Equality proves that
        // every indexed slot exists, but off-world CSV keys still don't.
        let all_generated = self.count == live.len() as u64 * 1024;
        let overlap =
            |m: &StoredMask, present: &Mask| u64::from(m.count_in(present, all_generated));
        let n: u64 = if masks.len() <= live.len() / 8 {
            masks
                .iter()
                .filter_map(|(r, m)| live.get(r).map(|p| overlap(m, p)))
                .sum()
        } else if live.len() <= masks.len() / 8 {
            live.iter()
                .filter_map(|(r, p)| masks.get(r).map(|m| overlap(m, p)))
                .sum()
        } else {
            let mut rest = live.iter().peekable();
            let mut count = 0;
            for (r, m) in masks {
                while rest.next_if(|(key, _)| *key < r).is_some() {}
                if let Some((_, p)) = rest.next_if(|(key, _)| *key == r) {
                    count += overlap(m, p);
                }
            }
            count
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn selection_counts_check_terrain_and_csv_keys_at_both_lookup_thresholds() {
        for dense in [false, true] {
            let mut world = World {
                base: Default::default(),
                root: Default::default(),
                layers: Default::default(),
                revision: Default::default(),
                dimensions: vec![],
                dimension: 0,
                regions: (0..32).map(|x| (Region(x * 2, -1), Mask::FULL)).collect(),
                count: 32 * 1024,
            };
            if !dense {
                world.regions.insert(Region(0, -1), Mask([1; 16]));
                world.count -= 1008;
            }
            for n in [0, 1, 4, 5, 32, 255, 256, 257] {
                let mut selection = Selection::default();
                for x in 0..n {
                    let bits = if x % 4 == 0 {
                        Mask([3; 16])
                    } else {
                        Mask::FULL
                    };
                    selection.set_mask(Region(x, -1), bits);
                }
                for inverted in [false, true] {
                    selection.inverted = inverted;
                    let expected = world
                        .regions
                        .iter()
                        .map(|(&r, m)| {
                            m.indices()
                                .filter(|&i| {
                                    let (x, z) = r.chunk(i);
                                    selection.contains(x, z)
                                })
                                .count() as u64
                        })
                        .sum::<u64>();
                    assert_eq!(
                        world.count_selected(&selection),
                        expected,
                        "{dense} {n} {inverted}"
                    );
                }
            }
        }
    }

    #[test]
    fn world_inventory_and_index_stop_without_returning_partial_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let region = temp.path().join("region");
        fs::create_dir(&region)?;
        for x in 0..12 {
            fs::write(region.join(format!("r.{x}.0.mca")), [0; 8192])?;
        }
        let checks = Cell::new(0);
        let result = WorldFiles::resolve(temp.path(), None, Overrides::default(), &|| {
            checks.set(checks.get() + 1);
            ensure!(checks.get() < 7, "stopped during inventory");
            Ok(())
        });
        assert_eq!(checks.get(), 7);
        assert_eq!(
            result.err().unwrap().root_cause().to_string(),
            "stopped during inventory"
        );

        // One worker makes cancellation between two reads deterministic.
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        for stop in [1, 5, 12] {
            let progress = Progress::default();
            let files = WorldFiles::resolve(temp.path(), None, Overrides::default(), &|| Ok(()))?;
            let result = pool.install(|| {
                files.index(
                    || {
                        ensure!(!progress.cancelled(), "stopped during index");
                        Ok(())
                    },
                    || {
                        progress.finish_region();
                        if progress.completed() == stop {
                            progress.cancel();
                        }
                    },
                )
            });
            assert_eq!(result.err().unwrap().to_string(), "stopped during index");
            assert_eq!(progress.completed(), stop);
            assert!(!progress.commit());
        }
        let progress = Progress::default();
        let loaded =
            World::open_layers_tracked(temp.path(), None, Overrides::default(), &progress)?;
        assert_eq!(loaded.regions, World::open(temp.path())?.regions);
        assert_eq!((progress.completed(), progress.total_regions()), (12, 12));
        assert!(progress.commit());
        progress.cancel();
        assert!(!progress.cancelled() && !progress.cancellable());
        Ok(())
    }
}
