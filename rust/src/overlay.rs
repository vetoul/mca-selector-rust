//! Numeric per-chunk overlays. Decode just the requested metadata and store raw
//! values for the status bar, independent of the chosen display range.
#[path = "overlay_preset.rs"]
mod preset;
pub use preset::{Preset, Presets};
#[path = "overlay_live.rs"]
pub(crate) mod live;
pub use live::MapSession;
#[path = "overlay_edges.rs"]
mod edges;
#[path = "smooth.rs"]
mod smooth;
pub(crate) use edges::Tile;

use crate::{
    entity_lists::EntityLists,
    groovy::{Groovy, Hook, Interrupt, Script, ScriptConfig},
    overlay_data::Data,
    query::{duration, timestamp},
    region::Reader,
    selection::{Mask, Region, Selection},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};

/// Exact raw overlay statistics. A signed 128-bit accumulator has room
/// for every possible i64 sample in an addressable Minecraft world.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Statistics {
    pub count: u64,
    pub sum: i128,
    pub min: i64,
    pub max: i64,
}
impl Statistics {
    fn add(&mut self, value: i64) {
        if self.count == 0 {
            self.min = value;
            self.max = value;
        }
        self.count += 1;
        self.sum += i128::from(value);
        self.min = self.min.min(value);
        self.max = self.max.max(value);
    }
    fn combine(self, other: Self) -> Self {
        if self.count == 0 {
            return other;
        }
        if other.count == 0 {
            return self;
        }
        Self {
            count: self.count + other.count,
            sum: self.sum + other.sum,
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

// For narrow selections, look up the selected region names directly. For
// large or inverted selections keep the terrain index borrowed and only
// materialize the additional names, deduplicated across both sidecars.
fn sum_regions<'a>(
    world: &'a crate::world::World,
    selection: &Selection,
    layers: [(&str, bool); 2],
    progress: Option<&crate::query::Progress>,
) -> impl ParallelIterator<Item = (Region, Mask)> + use<'a> {
    use rayon::iter::Either;
    let sidecars = || {
        layers
            .iter()
            .filter_map(|&(name, needed)| needed.then_some(name))
    };
    if !selection.inverted && selection.regions.len() <= world.regions.len() / 4 {
        let selected: Vec<_> = selection
            .regions
            .keys()
            .filter_map(|&r| {
                let mask = world.regions.get(&r).copied().or_else(|| {
                    sidecars()
                        .any(|name| world.revision.has_region(name, r))
                        .then(Mask::default)
                })?;
                Some((r, mask))
            })
            .collect();
        if let Some(progress) = progress {
            progress.begin_regions(selected.len());
        }
        return Either::Left(selected.into_par_iter());
    }
    let extra: std::collections::BTreeSet<_> = sidecars()
        .flat_map(|name| world.revision.regions(name))
        .filter(|r| !world.regions.contains_key(r) && !selection.mask(*r).is_empty())
        .collect();
    if let Some(progress) = progress {
        progress.begin_regions(world.regions.len() + extra.len());
    }
    Either::Right(
        world
            .regions
            .par_iter()
            .map(|(&r, &generated)| (r, generated))
            .chain(extra.into_par_iter().map(|r| (r, Mask::default()))),
    )
}

/// A viewport reads all generated chunks. A selection scan must never
/// decompress a record outside the selection, even in script overlays.
#[derive(Clone, Copy, Default)]
pub(crate) struct Scope<'a> {
    pub chunks: Option<&'a Mask>,
    pub progress: Option<&'a crate::query::Progress>,
    pub output: Option<&'a crate::write_progress::WriteProgress>,
    pub preview: bool,
}

impl Scope<'_> {
    pub(crate) fn reader(&self, dir: &Path, region: Region) -> Result<Reader> {
        Reader::open_for_scan(dir, region, self.chunks.unwrap_or(&Mask::FULL), false)
    }
    pub(crate) fn sidecar(
        &self,
        dir: &Path,
        region: Region,
        needed: bool,
    ) -> Result<Option<Reader>> {
        if needed && dir.join(region.name()).try_exists()? {
            Ok(Some(self.reader(dir, region)?))
        } else {
            Ok(None)
        }
    }
    pub fn mask(&self, generated: Mask) -> Mask {
        self.chunks.map_or(generated, |m| m.intersect(generated))
    }
    #[inline]
    pub fn check(&self) -> Result<()> {
        if let Some(p) = self.output {
            p.check()?;
        }
        ensure!(
            !self.progress.is_some_and(crate::query::Progress::cancelled),
            "Overlay scan cancelled"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metric {
    #[default]
    InhabitedTime,
    LastUpdate,
    Timestamp,
    DataVersion,
    Entities,
    BlockEntities,
    AverageHeight,
    Blocks,
    Path,
    Script,
}
impl Metric {
    pub const ALL: [Self; 10] = [
        Self::InhabitedTime,
        Self::LastUpdate,
        Self::Timestamp,
        Self::DataVersion,
        Self::Entities,
        Self::BlockEntities,
        Self::AverageHeight,
        Self::Blocks,
        Self::Path,
        Self::Script,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::InhabitedTime => "InhabitedTime",
            Self::LastUpdate => "LastUpdate",
            Self::Timestamp => "Timestamp",
            Self::DataVersion => "DataVersion",
            Self::Entities => "#Entities",
            Self::BlockEntities => "#TileEntities",
            Self::AverageHeight => "AverageHeight",
            Self::Blocks => "#Blocks",
            Self::Path => "Path",
            Self::Script => "Script",
        }
    }
    pub fn parse(name: &str) -> Result<Self> {
        if name.eq_ignore_ascii_case("Custom") {
            return Ok(Self::Path);
        }
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow::anyhow!("unsupported overlay {name}"))
    }
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn default_range(self) -> (i64, i64) {
        match self {
            Self::InhabitedTime => (0, 12000),
            Self::LastUpdate => (0, 2400000),
            Self::Timestamp => (1577836800, 1893456000),
            Self::DataVersion => (0, 5000),
            Self::Entities | Self::BlockEntities => (0, 64),
            Self::AverageHeight => (-64, 320),
            Self::Blocks => (0, 16384),
            Self::Path | Self::Script => (0, 24),
        }
    }
    pub fn default_data(self) -> Option<&'static str> {
        match self {
            Self::Blocks => Some("stone"),
            Self::Path => Some("region/sections.size"),
            Self::Script => Some(r#"region.getListTag("sections")?.size() ?? 0"#),
            _ => None,
        }
    }
    fn value(self, s: &str) -> Result<i64> {
        match self {
            Self::Timestamp => timestamp(s).map(i64::from),
            Self::InhabitedTime | Self::LastUpdate => duration(s),
            _ => Ok(s.parse()?),
        }
    }
    pub fn read(self, root: &Path, r: Region) -> Result<Box<[i64; 1024]>> {
        self.read_scoped(
            &crate::world::Layers::standard(root),
            r,
            Scope::default(),
            None,
        )
    }
    fn read_scoped(
        self,
        root: &crate::world::Layers,
        r: Region,
        scope: Scope<'_>,
        sampled: Option<&mut Mask>,
    ) -> Result<Box<[i64; 1024]>> {
        if let Some(text) = self.default_data() {
            return Data::parse(self, text)?.read(root, r, scope, sampled);
        }
        let mut entities = scope.sidecar(&root.entities, r, self == Self::Entities)?;
        let mut values = Box::new([0; 1024]);
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        if let Some(sampled) = sampled {
            // The terrain mask already includes every selected generated slot.
            // Read standalone entity lists only where there is no terrain to
            // decide between embedded and separate entities.
            let terrain = *sampled;
            if let Some(reader) = &mut entities {
                let extra = scope.mask(reader.mask).intersect(terrain.inverted());
                for i in reader.scan_order(extra) {
                    scope.check()?;
                    let (_, side) = reader.decode_view(i, &mut buf, &mut data)?;
                    values[i] = EntityLists::sidecar(side, false)?
                        .entities
                        .unwrap_or_default();
                }
                *sampled = terrain.union(extra);
            }
            if terrain.is_empty() {
                return Ok(values);
            }
        }
        let mut region = scope.reader(&root.region, r)?;
        for i in region.scan_order(scope.mask(region.mask)) {
            scope.check()?;
            if self == Self::Timestamp {
                values[i] = region.slots[i].epoch_seconds().into();
                continue;
            }
            let (_, bytes) = region.decode_view(i, &mut buf, &mut data)?;
            values[i] = match self {
                Self::Entities => {
                    let mut counts = EntityLists::terrain(bytes, false)?;
                    if counts.accepts_sidecar()
                        && let Some(reader) = entities.as_mut().filter(|r| r.mask.contains(i))
                    {
                        let (_, side) = reader.decode_view(i, &mut buf, &mut data)?;
                        counts.use_sidecar(side, false)?;
                    }
                    counts.entities.unwrap_or_default()
                }
                _ => self.terrain_value(bytes, None)?,
            }
        }
        Ok(values)
    }

    fn terrain_value(
        self,
        bytes: &[u8],
        projected: Option<&crate::nbt_wire::Fields>,
    ) -> Result<i64> {
        match self {
            Self::AverageHeight => crate::heights::average(bytes),
            Self::BlockEntities => Ok(EntityLists::terrain(bytes, false)?.blocks),
            _ => self.time(bytes, projected),
        }
    }

    fn time(self, bytes: &[u8], projected: Option<&crate::nbt_wire::Fields>) -> Result<i64> {
        if let Some(fields) = projected
            && let Some(version) = fields.overlay_version()
        {
            let body = fields.Level.as_deref().unwrap_or(fields);
            return Ok(match self {
                Self::InhabitedTime => body.InhabitedTime,
                Self::LastUpdate => body.LastUpdate,
                Self::DataVersion => version.into(),
                _ => unreachable!(),
            });
        }
        let fields: Times = fastnbt::from_bytes(bytes)?;
        let body = fields.level.as_deref().unwrap_or(&fields);
        Ok(match self {
            Self::InhabitedTime => body.ticks,
            Self::LastUpdate => body.updated,
            Self::DataVersion => fields.version.into(),
            _ => unreachable!(),
        })
    }
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Times {
    #[serde(rename = "InhabitedTime")]
    ticks: i64,
    #[serde(rename = "LastUpdate")]
    updated: i64,
    #[serde(rename = "DataVersion")]
    version: i32,
    #[serde(rename = "Level")]
    level: Option<Box<Times>>,
}

/// Identifies a value that failed to parse, separately from a valid
/// pair of numbers in the wrong order. Keep the parser's cause intact.
#[derive(Debug, PartialEq, Eq)]
pub enum InvalidBound {
    Minimum,
    Maximum,
}

impl std::fmt::Display for InvalidBound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Minimum => "Invalid overlay minimum",
            Self::Maximum => "Invalid overlay maximum",
        })
    }
}

/// Everything that determines the 1,024 raw values from a terrain file.
/// Compare compiled inputs by value even after the editor reparses a preset.
#[derive(PartialEq)]
pub(crate) struct TerrainMetric(Metric, Option<Arc<Data>>);

pub(crate) struct TerrainSampler<'a> {
    region: Region,
    metric: Metric,
    custom: Option<crate::overlay_data::Sampler<'a>>,
}

impl TerrainMetric {
    /// Only issued for reusable queries against the region layer. A request
    /// with implicit custom data still goes through the regular preset reader.
    pub(crate) fn sampler(&self, region: Region) -> Option<TerrainSampler<'_>> {
        let custom = match self.1.as_deref() {
            Some(data) => Some(data.sampler()?),
            None if self.0.default_data().is_some() => return None,
            None => None,
        };
        Some(TerrainSampler {
            region,
            metric: self.0,
            custom,
        })
    }
}

impl TerrainSampler<'_> {
    pub(crate) fn value(
        &mut self,
        i: usize,
        timestamp: i32,
        bytes: &[u8],
        fields: Option<&crate::nbt_wire::Fields>,
    ) -> Result<i64> {
        match &mut self.custom {
            Some(sampler) => sampler.value(bytes, self.region, i),
            None if self.metric == Metric::Timestamp => Ok(i64::from(timestamp)),
            None => self.metric.terrain_value(bytes, fields),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub metric: Metric,
    pub low: i64,
    pub high: i64,
    pub smooth: bool,
    continuous: bool,
    hues: Option<(f32, f32)>,
    data: Option<Arc<Data>>,
}
impl Overlay {
    pub fn preset(metric: Metric) -> Self {
        let (low, high) = metric.default_range();
        Self {
            metric,
            low,
            high,
            smooth: false,
            continuous: false,
            hues: None,
            data: metric
                .default_data()
                .map(|text| Arc::new(Data::parse(metric, text).expect("valid built-in overlay"))),
        }
    }
    pub fn parse(metric: Metric, min: &str, max: &str, hues: Option<(f32, f32)>) -> Result<Self> {
        let low = metric.value(min.trim()).context(InvalidBound::Minimum)?;
        let high = metric.value(max.trim()).context(InvalidBound::Maximum)?;
        ensure!(low < high, "overlay minimum must be below maximum");
        if let Some((a, b)) = hues {
            ensure!(
                (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b),
                "hues must range from 0 to 1"
            );
        }
        Ok(Self {
            metric,
            low,
            high,
            smooth: false,
            continuous: false,
            hues,
            data: None,
        })
    }
    pub(crate) fn terrain_metric(&self) -> Option<TerrainMetric> {
        // Only the terrain file and its external chunks have been checked.
        // Never retain a script, a live reader or data from another layer.
        match (self.metric, self.data.as_deref()) {
            (Metric::Blocks | Metric::Path, Some(data)) if data.reusable_terrain() => {}
            (
                Metric::InhabitedTime
                | Metric::LastUpdate
                | Metric::Timestamp
                | Metric::DataVersion
                | Metric::BlockEntities
                | Metric::AverageHeight
                | Metric::Blocks
                | Metric::Path,
                None,
            ) => {}
            _ => return None,
        }
        Some(TerrainMetric(self.metric, self.data.clone()))
    }
    pub fn hues(&self) -> Option<(f32, f32)> {
        self.hues
    }
    pub fn with_smoothing(mut self, smooth: bool) -> Self {
        self.smooth = smooth;
        self.continuous = false;
        self
    }

    /// Interpolate over neighbouring terrain when rendering whole tiles.
    /// Scripts retain their original execution scope at region boundaries.
    pub fn continuous(mut self) -> Self {
        self.smooth = true;
        self.continuous = self.metric != Metric::Script;
        self
    }

    pub(crate) fn export_samples(&self, mask: &Mask, stride: usize) -> Mask {
        if stride < 16 && self.smooth && self.metric != Metric::Script {
            smooth::neighbours(mask)
        } else {
            *mask
        }
    }

    pub fn with_trusted_groovy(
        mut self,
        jar: &Path,
        source: &str,
        layers: &crate::world::Layers,
        display: impl Into<crate::groovy::ScriptConfig>,
    ) -> Result<Self> {
        ensure!(self.metric == Metric::Script, "Expected a Script overlay");
        self.data = Some(Arc::new(Data::Trusted(Box::new(Groovy::start(
            jar,
            source,
            Hook::live_overlay(display.into()),
            layers,
            &[],
            None,
        )?))));
        Ok(self)
    }
    /// Bind a worker only for this sum or PNG. Live overlays have no
    /// bound on the number of times a region may be visited.
    pub(crate) fn with_job_script(
        mut self,
        script: Script<'_>,
        world: &crate::world::World,
        selection: &Selection,
        interrupt: &Interrupt,
    ) -> Result<Self> {
        ensure!(self.metric == Metric::Script, "Expected a Script overlay");
        let worker = Groovy::start(
            script.jar,
            script.source,
            Hook::overlay_job(world.regions.len(), selection, script.config),
            &world.layers,
            &world.dimensions,
            Some(interrupt),
        )?;
        self.data = Some(Arc::new(Data::Trusted(Box::new(worker))));
        Ok(self)
    }

    pub fn with_data(mut self, text: &str) -> Result<Self> {
        self.data = Some(Arc::new(Data::parse(self.metric, text)?));
        Ok(self)
    }
    pub fn read(&self, root: &Path, r: Region) -> Result<Box<[i64; 1024]>> {
        // Map sessions are bound to the resolved inventory, including
        // Windows verbatim prefixes. Match World::open for this convenience
        // entry point. Tile workers already have the resolved layer paths.
        let canonical;
        let root = if matches!(self.data.as_deref(), Some(Data::Map(_))) {
            canonical = root.canonicalize()?;
            canonical.as_path()
        } else {
            root
        };
        self.read_layers(&crate::world::Layers::standard(root), r)
    }
    pub(crate) fn read_layers(
        &self,
        root: &crate::world::Layers,
        r: Region,
    ) -> Result<Box<[i64; 1024]>> {
        self.read_scoped(root, r, Scope::default())
    }
    pub(crate) fn read_scoped(
        &self,
        root: &crate::world::Layers,
        r: Region,
        scope: Scope<'_>,
    ) -> Result<Box<[i64; 1024]>> {
        self.sample(root, r, scope, None)
    }

    // Sums may extend the selected terrain mask with records found in an
    // already-open sidecar. Map and PNG reads never extend their coverage.
    fn sample(
        &self,
        root: &crate::world::Layers,
        r: Region,
        scope: Scope<'_>,
        sampled: Option<&mut Mask>,
    ) -> Result<Box<[i64; 1024]>> {
        match &self.data {
            Some(data) => data.read(root, r, scope, sampled),
            None => self.metric.read_scoped(root, r, scope, sampled),
        }
    }
    /// Run a single trusted sum. No live script or program is returned to
    /// the view, tile cache, presets or subsequent exports.
    pub fn trusted_statistics(
        jar: &Path,
        source: &str,
        world: &crate::world::World,
        selection: &Selection,
        display: impl Into<crate::groovy::ScriptView>,
        progress: &crate::query::Progress,
    ) -> Result<Statistics> {
        Self::script_statistics(
            Script {
                jar,
                source,
                config: ScriptConfig::View(display.into()),
            },
            world,
            Some(selection),
            progress,
        )
    }

    /// A Java selection can include vacant slots. Without a selection the
    /// CLI runs a whole-world scan over generated terrain only.
    pub fn script_statistics(
        script: Script<'_>,
        world: &crate::world::World,
        selection: Option<&Selection>,
        progress: &crate::query::Progress,
    ) -> Result<Statistics> {
        let check = || {
            ensure!(!progress.cancelled(), "Overlay scan cancelled");
            Ok(())
        };
        check()?;
        world.check_revision_while(check)?;
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let overlay = Self::preset(Metric::Script).with_job_script(
            script,
            world,
            selection.unwrap_or(&all),
            &progress.groovy,
        )?;
        let result = overlay.statistics_for(
            world,
            selection.unwrap_or(&all),
            Some(progress),
            selection.is_some(),
        )?;
        drop(overlay);
        world.check_revision_while(check)?;
        Ok(result)
    }

    pub fn statistics(
        &self,
        world: &crate::world::World,
        selection: &Selection,
        progress: Option<&crate::query::Progress>,
    ) -> Result<Statistics> {
        self.statistics_for(world, selection, progress, true)
    }

    /// Without a CSV or query, script sums use the generated terrain as
    /// their domain. An explicit full selection also includes empty slots.
    pub fn whole_dimension_statistics(
        &self,
        world: &crate::world::World,
        progress: Option<&crate::query::Progress>,
    ) -> Result<Statistics> {
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        self.statistics_for(world, &all, progress, false)
    }

    fn statistics_for(
        &self,
        world: &crate::world::World,
        selection: &Selection,
        progress: Option<&crate::query::Progress>,
        explicit: bool,
    ) -> Result<Statistics> {
        Scope {
            progress,
            ..Default::default()
        }
        .check()?;
        let totals = match self.metric {
            Metric::InhabitedTime | Metric::DataVersion | Metric::LastUpdate
                if self.data.is_none() =>
            {
                crate::query::coordinates::Totals::open(world, selection, self.metric, progress)
            }
            _ => None,
        };
        let needs = |layer| {
            self.metric == Metric::Entities && layer == "entities"
                || self
                    .data
                    .as_deref()
                    .is_some_and(|data| data.sum_layer(layer, explicit))
        };
        let layers = ["entities", "poi"].map(|name| (name, needs(name)));
        let extend = layers.iter().any(|(_, needed)| *needed);
        let stats = sum_regions(world, selection, layers, progress)
            .map(|(r, generated)| -> Result<Statistics> {
                let selected = selection.mask(r);
                let mut sampled = selected.intersect(generated);
                let chunks = if extend { selected } else { sampled };
                let scope = Scope {
                    chunks: Some(&chunks),
                    progress,
                    ..Default::default()
                };
                scope.check()?;
                let mut stats = Statistics::default();
                if !chunks.is_empty() {
                    let data = match &totals {
                        Some(cache) => {
                            cache.read(r, chunks, |bytes, fields| self.metric.time(bytes, fields))
                        }
                        None => {
                            self.sample(&world.layers, r, scope, extend.then_some(&mut sampled))
                        }
                    }
                    .with_context(|| r.name())?;
                    for i in sampled.indices() {
                        stats.add(data[i]);
                    }
                }
                if let Some(progress) = progress {
                    progress.finish_region();
                }
                Ok(stats)
            })
            .try_reduce(Statistics::default, |a, b| Ok(a.combine(b)))?;
        ensure!(
            !progress.is_some_and(crate::query::Progress::cancelled),
            "Overlay scan cancelled"
        );
        if let Some(cache) = totals {
            cache.finish()?;
        }
        Ok(stats)
    }
    pub fn color(&self, value: i64) -> u32 {
        let span = i128::from(self.high) - i128::from(self.low);
        let fraction =
            ((i128::from(value) - i128::from(self.low)) as f32 / span as f32).clamp(0., 1.);
        let rgb = if let Some((a, b)) = self.hues.or(self.smooth.then_some((2. / 3., 0.))) {
            if self.smooth {
                let hue = if value <= self.low {
                    a
                } else if value >= self.high {
                    b
                } else {
                    a + (b - a) * fraction
                };
                let [r, g, b] = smooth::hue(hue);
                return u32::from_le_bytes([r, g, b, 255]);
            }
            let h = (a + (b - a) * fraction) * 6.;
            [0., 4., 2.].map(|i| (((h + i) % 6. - 3.).abs() - 1.).clamp(0., 1.) * 255.)
        } else {
            let mid = [20., 209., 181.];
            let (a, b, t) = if fraction < 0.5 {
                ([19., 61., 148.], mid, fraction * 2.)
            } else {
                (mid, [255., 166., 43.], fraction * 2. - 1.)
            };
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        u32::from_le_bytes([
            rgb[0].round() as u8,
            rgb[1].round() as u8,
            rgb[2].round() as u8,
            255,
        ])
    }
    pub fn paint(&self, pixels: &mut [u8], values: &[i64; 1024]) -> Result<()> {
        self.paint_at(pixels, values, 1, None)
    }
    pub(crate) fn paint_at(
        &self,
        pixels: &mut [u8],
        values: &[i64; 1024],
        stride: usize,
        tile: Option<Tile<'_>>,
    ) -> Result<()> {
        ensure!(
            stride.is_power_of_two() && stride <= 16,
            "invalid overlay stride"
        );
        let width = 512 / stride;
        ensure!(
            pixels.len() == width * width * 4,
            "invalid overlay dimensions"
        );
        let colors = values.map(|v| self.color(v));
        if self.smooth {
            let mut grid = edges::Grid::new(&colors);
            if stride < 16
                && let Some(tile) = tile
            {
                grid.extend(self, tile, &Mask::FULL)?;
            }
            smooth::paint(pixels, &grid, stride, &Mask::FULL);
            return Ok(());
        }
        #[cfg(feature = "desktop")]
        if stride == 1
            && let Some(gpu) = crate::gpu::ready()
            && gpu.blend_in_place(pixels, &colors).is_ok()
        {
            return Ok(());
        }
        blend_selected(pixels, &colors, &Mask::FULL, stride);
        Ok(())
    }

    /// PNG output already lives in main memory. Avoid initializing a second
    /// device in a CLI process or making a GPU round trip for sparse exports.
    pub(crate) fn paint_selection(
        &self,
        pixels: &mut [u8],
        values: &[i64; 1024],
        mask: &Mask,
        tile: Tile<'_>,
        stride: usize,
    ) -> Result<()> {
        let colors = values.map(|v| self.color(v));
        if self.smooth {
            let mut grid = edges::Grid::new(&colors);
            if stride < 16 {
                grid.extend(self, tile, mask)?;
            }
            smooth::paint(pixels, &grid, stride, mask);
        } else {
            blend_selected(pixels, &colors, mask, stride);
        }
        Ok(())
    }
}

/// The overlay is 68% tint and 32% terrain, premultiplied by terrain alpha.
/// The odd denominator means no exact ties are possible when rounding.
/// u32 covers the full numerator including the half-denominator bias.
#[inline]
fn mix(base: u8, tint: u8, alpha: u8) -> u8 {
    let weighted = 8 * u32::from(base) + 17 * u32::from(tint);
    ((weighted * u32::from(alpha) + 3187) / 6375) as u8
}

pub(crate) fn blend_selected(pixels: &mut [u8], colors: &[u32; 1024], mask: &Mask, stride: usize) {
    let width = 512 / stride;
    let side = 16 / stride;
    let rgba = pixels.as_chunks_mut::<4>().0;
    for i in mask.indices() {
        let tint = colors[i].to_le_bytes();
        let first = ((i / 32) * width + i % 32) * side;
        for y in 0..side {
            let left = first + y * width;
            for pixel in &mut rgba[left..left + side] {
                for channel in 0..3 {
                    pixel[channel] = mix(pixel[channel], tint[channel], pixel[3]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_endpoints_identify_the_input_and_keep_the_parse_error() {
        for (metric, min, max, expected) in [
            (Metric::InhabitedTime, "?", "", InvalidBound::Minimum),
            (Metric::Timestamp, "0", "2147483648", InvalidBound::Maximum),
            (Metric::Entities, "0", "-", InvalidBound::Maximum),
        ] {
            let error = Overlay::parse(metric, min, max, None).unwrap_err();
            assert_eq!(error.downcast_ref::<InvalidBound>(), Some(&expected));
            let input = match expected {
                InvalidBound::Minimum => min,
                InvalidBound::Maximum => max,
            };
            let original = metric.value(input).unwrap_err();
            assert!(format!("{error:#}").ends_with(&format!("{original:#}")));
        }
        for (max, hues) in [("0", None), ("1", Some((0., f32::NAN)))] {
            let error = Overlay::parse(Metric::Entities, "0", max, hues).unwrap_err();
            assert!(!error.is::<InvalidBound>());
        }
    }

    #[test]
    fn all_channel_tint_and_alpha_combinations_match_original_rounding() {
        for base in 0..=255u8 {
            for tint in 0..=255u8 {
                for alpha in 0..=255u8 {
                    let original = ((base as f32 * 0.32 + tint as f32 * 0.68) * alpha as f32 / 255.)
                        .round() as u8;
                    assert_eq!(mix(base, tint, alpha), original, "{base}, {tint}, {alpha}");
                }
            }
        }
    }
}
