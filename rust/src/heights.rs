//! Build all requested maps in one top-down scan. Versioned classification
//! data comes from Querz/MCA Selector and tests against vanilla Minecraft.
use crate::{
    block_sections,
    blocks::{States, name, pack, properties},
    palette_name::Name,
    query::get,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::{collections::HashMap, sync::LazyLock};

type Tags = HashMap<String, Value>;
const NAMES: [&str; 5] = [
    "WORLD_SURFACE",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
    "LIGHT_BLOCKING",
];

struct Registry {
    versions: Vec<i64>,
    flags: HashMap<&'static str, &'static [u8]>,
}
static TABLE: LazyLock<Registry> = LazyLock::new(|| {
    let mut rows = include_str!("../data/heightmaps.txt").lines();
    let versions: Vec<i64> = rows
        .next()
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let flags = rows
        .map(|line| {
            let (id, v) = line.split_once(' ').unwrap();
            assert_eq!(v.len(), versions.len());
            (id, v.as_bytes())
        })
        .collect();
    Registry { versions, flags }
});

pub(crate) fn block_names() -> impl Iterator<Item = &'static str> {
    TABLE
        .flags
        .keys()
        .filter_map(|key| key.strip_prefix("minecraft:"))
}

/// Known in at least one version of the generated vanilla block table.
pub(crate) fn known_block(id: &str) -> bool {
    TABLE.flags.contains_key(id)
}

fn sections(tags: &Tags) -> Result<Vec<(i32, States<'_>)>> {
    let mut out = Vec::new();
    if let Some(list) = tags.get("sections").or_else(|| tags.get("Sections")) {
        let Value::List(list) = list else {
            bail!("bad section list")
        };
        for section in list {
            let Value::Compound(s) = section else {
                bail!("bad section")
            };
            if let Some(states) = States::read(s)? {
                let y = i8::try_from(
                    s.get("Y")
                        .and_then(Value::as_i64)
                        .context("missing section Y")?,
                )?;
                out.push((i32::from(y), states));
            }
        }
    }
    order_sections(&mut out)?;
    Ok(out)
}

fn order_sections<T>(out: &mut [(i32, States<'_, T>)]) -> Result<()> {
    out.sort_unstable_by_key(|(y, _)| -y);
    ensure!(
        out.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "duplicate section height"
    );
    Ok(())
}

// A modded block has no trusted classification. Only a block actually
// reached while resolving a requested map can affect the answer.
const UNKNOWN: u8 = u8::MAX;

/// A block reached by a height scan whose behavior cannot be determined
/// for the saved data version. Unused palette entries never trigger this.
#[derive(Debug, PartialEq, Eq)]
pub enum UnknownHeightBlock {
    Named(String),
    Numeric(u16),
}

impl std::fmt::Display for UnknownHeightBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Named(id) => write!(f, "unknown heightmap behavior for {id}"),
            Self::Numeric(id) => write!(f, "unknown light opacity for modded block ID {id}"),
        }
    }
}

impl std::error::Error for UnknownHeightBlock {}

/// The numeric biome grid cannot be located reliably before or after an edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiomeGridError {
    MissingSurface,
    ConflictingSurface,
    TerrainOutsideGrid,
    RowCount,
    LastSurface,
}

impl std::fmt::Display for BiomeGridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingSurface => "cannot verify custom biome grid origin without WORLD_SURFACE",
            Self::ConflictingSurface => "cannot verify custom biome grid origin from WORLD_SURFACE",
            Self::TerrainOutsideGrid => "terrain outside inferred biome grid",
            Self::RowCount => "biome and post-processing grids disagree",
            Self::LastSurface => {
                "edit would remove the last surface used to locate this custom biome grid"
            }
        })
    }
}

impl std::error::Error for BiomeGridError {}

trait BlockId {
    fn block_id(&self) -> Option<&str>;
}

impl BlockId for Value {
    fn block_id(&self) -> Option<&str> {
        name(self)
    }
}

impl BlockId for Name<'_> {
    fn block_id(&self) -> Option<&str> {
        Some(self.as_str())
    }
}

// Each bit represents one unresolved heightmap at that column. Once a column
// finds its highest qualifying block for a map, lower layers cannot change it.
fn scan<const N: usize, T: BlockId>(
    sections: &[(i32, States<'_, T>)],
    enabled: u8,
    classify: impl Fn(&T) -> Result<u8>,
) -> Result<[[Option<i32>; 256]; N]> {
    let mut out = [[None; 256]; N];
    debug_assert!(N < 8 && enabled < 1 << N);
    let mut needed = [enabled; 256];
    for (y, states) in sections {
        if needed.iter().all(|&v| v == 0) {
            break;
        }
        let flags = states
            .palette
            .iter()
            .map(&classify)
            .collect::<Result<Vec<_>>>()?;
        let available = flags.iter().fold(0, |a, &v| a | v);
        if available == 0 {
            continue;
        }
        for (col, pending) in needed.iter_mut().enumerate() {
            if *pending & available == 0 {
                continue;
            }
            for row in (0..16).rev() {
                let index = states.index(row * 256 + col)?;
                if flags[index] == UNKNOWN {
                    let id = states.palette[index]
                        .block_id()
                        .context("missing block ID")?;
                    return Err(UnknownHeightBlock::Named(id.to_owned()).into());
                }
                let mut hits = flags[index] & *pending;
                *pending &= !hits;
                while hits != 0 {
                    let map = hits.trailing_zeros() as usize;
                    out[map][col] = Some(y * 16 + row as i32);
                    hits &= hits - 1;
                }
                if *pending & available == 0 {
                    break;
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn average(data: &[u8]) -> Result<i64> {
    if let Some(value) = projected_average(data) {
        return Ok(value);
    }
    decoded_average(data)
}

// The overlay needs only block IDs and indices. Retain the full reader
// for unusual layouts and the original error diagnostics.
fn projected_average(data: &[u8]) -> Option<i64> {
    let decoded = block_sections::read(data).ok()?;
    if decoded.classic_level && decoded.sections.iter().any(|s| s.blocks.is_some()) {
        return crate::legacy::projected_average(&decoded.sections);
    }
    let mut terrain = Vec::with_capacity(decoded.sections.len());
    for section in &decoded.sections {
        if section.blocks.is_some() || section.data.is_some() || section.add.is_some() {
            return None;
        }
        if let Some(states) = section.states().ok()? {
            let y = i8::try_from(section.y?).ok()?;
            terrain.push((i32::from(y), states));
        }
    }
    order_sections(&mut terrain).ok()?;
    palette_average(&terrain).ok()
}

fn decoded_average(data: &[u8]) -> Result<i64> {
    let root: Value = fastnbt::from_bytes(data)?;
    let Value::Compound(body) = get(&root, "Level").unwrap_or(&root) else {
        bail!("invalid chunk root")
    };
    if let Some(value) = crate::legacy::average(body)? {
        return Ok(value);
    }
    palette_average(&sections(body)?)
}

fn palette_average<T: BlockId>(terrain: &[(i32, States<'_, T>)]) -> Result<i64> {
    let [heights] = scan(terrain, 1, |state| {
        let id = state.block_id().context("missing block ID")?;
        Ok(u8::from(!matches!(
            id,
            "minecraft:air"
                | "minecraft:cave_air"
                | "minecraft:void_air"
                | "minecraft:barrier"
                | "minecraft:structure_void"
        )))
    })?;
    Ok(i64::from(heights.into_iter().flatten().sum::<i32>()) / 256)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum StoredMaps {
    #[default]
    Uninitialized,
    Runtime,
    BeforeLight,
    LegacyArray,
}

impl StoredMaps {
    // Capture the layout before replacement invalidates live heights. A
    // partially upgraded world can have palettes and the old integer array.
    fn read(tags: &Tags, version: i64) -> Self {
        match tags.get("Heightmaps") {
            Some(Value::Compound(maps))
                if maps.keys().any(|name| NAMES.contains(&name.as_str())) =>
            {
                // In 1.13 the four terrain maps may be present before
                // lighting starts, even within the same saved status.
                if version < 1901
                    && !maps.contains_key("LIGHT_BLOCKING")
                    && matches!(
                        Self::status(tags, version),
                        Some("base" | "carved" | "liquid_carved" | "decorated")
                    )
                {
                    Self::BeforeLight
                } else {
                    Self::Runtime
                }
            }
            None if version < 2834
                && matches!(tags.get("HeightMap"), Some(Value::IntArray(_)))
                && matches!(tags.get("Sections"), Some(Value::List(_))) =>
            {
                Self::LegacyArray
            }
            _ => Self::Uninitialized,
        }
    }

    fn status(tags: &Tags, version: i64) -> Option<&str> {
        let status = tags.get(crate::chunk_status::key(version))?.as_str()?;
        Some(status.strip_prefix("minecraft:").unwrap_or(status))
    }

    // Status alone is insufficient across versions. Some early chunks
    // have live heights, others only have the original generation snapshots.
    fn awaiting_generation(self, tags: &Tags, version: i64) -> bool {
        if self != Self::Uninitialized {
            return false;
        }
        let Some(status) = Self::status(tags, version) else {
            return false;
        };
        if version < 1901 && matches!(status, "base" | "carved" | "liquid_carved") {
            return true;
        }
        matches!(
            status,
            "empty"
                | "structure_starts"
                | "structure_references"
                | "biomes"
                | "noise_biomes"
                | "noise"
                | "surface"
                | "carvers"
                | "liquid_carvers"
                | "terrain"
        )
    }
}

/// Capture the dimension before an edit discards the old surface map.
/// In 1.17 a custom dimension can have sparse terrain and no Level.yPos.
/// Its biome grid still has 64 entries for every section, including air.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Span {
    pub min: i32,
    /// Height of a numeric 3D biome grid or a wrapped post-processing
    /// grid. Unfinished chunks can have a height before any biome IDs.
    pub layers: Option<usize>,
    has_grid: bool,
    pub version: i64,
    inferred: bool,
    stored: StoredMaps,
}

// Light-only boundary markers sit outside the dimension. A section that
// contains only biomes still pins its height in a wrapped 1.18 snapshot,
// even though there are no block states for the surface scan.
fn terrain_bounds(
    tags: &Tags,
    version: i64,
    terrain: &[(i32, States<'_>)],
) -> Result<Option<[i32; 2]>> {
    let mut bounds = terrain
        .last()
        .zip(terrain.first())
        .map(|(lo, hi)| [lo.0, hi.0]);
    if (2834..2841).contains(&version)
        && let Some(Value::List(rows)) = tags.get("Sections")
    {
        for row in rows {
            if get(row, "biomes").is_some() {
                let y = get(row, "Y")
                    .and_then(section_coordinate)
                    .context("missing biome section Y")?;
                i8::try_from(y).context("invalid biome section Y")?;
                let [low, high] = bounds.get_or_insert([y, y]);
                *low = (*low).min(y);
                *high = (*high).max(y);
            }
        }
    }
    Ok(bounds)
}

// A shifted 1.17 dimension can still be exactly 256 blocks tall.
// Preserve the evidence for a nonstandard origin across later edits.
fn grid_origin(tags: &Tags, layers: usize, version: i64) -> Result<(i32, bool)> {
    use conic_worldmap::GridOrigin;

    let terrain = sections(tags)?;
    let bounds = terrain_bounds(tags, version, &terrain)?;
    let heights = || bounds.into_iter().flatten();
    let version = i32::try_from(version)?;
    // 21w37a–21w42a use section palettes but still save Level without
    // yPos. The Overworld is back to 24 sections, other dimensions to 16.
    let wrapped_overworld = (2834..2841).contains(&version) && layers == 24;
    let fallback = match GridOrigin::for_sections(layers, version, heights()) {
        GridOrigin::Fixed(y) => {
            // Exact endpoints can pin a custom origin without WORLD_SURFACE.
            // A cut may remove either one, so preserve the origin on write.
            let custom = GridOrigin::standard_base(layers, version) != Some(y)
                && !(wrapped_overworld && y == -4);
            if custom {
                check_rows(tags, layers)?;
            }
            return Ok((y, custom));
        }
        GridOrigin::FromSurface { .. }
            if wrapped_overworld && heights().all(|y| (-4..20).contains(&y)) =>
        {
            Some(-4)
        }
        GridOrigin::FromSurface { fallback } => fallback,
    };
    // A sparse grid may fit the conventional range even if its origin
    // is shifted. Use that range only without any live height evidence.
    // A damaged map must never turn a relative height into an absolute one.
    let maps = tags.get("Heightmaps");
    let stored = |key| maps.and_then(|maps| get(maps, key));
    let Some(Value::LongArray(words)) = stored("WORLD_SURFACE") else {
        return fallback
            .filter(|_| NAMES.iter().all(|key| stored(key).is_none()))
            .map(|y| (y, false))
            .context(BiomeGridError::MissingSurface);
    };
    let [tops] = scan(&terrain, 1, |state| {
        let id = name(state).context("missing block ID")?;
        Ok(u8::from(!matches!(
            id,
            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        )))
    })?;
    if let Some(min) = fallback
        && tops.iter().all(Option::is_none)
        && NAMES
            .iter()
            .filter_map(|key| stored(key))
            .all(|map| matches!(map, Value::LongArray(values) if values.iter().all(|&h| h == 0)))
    {
        return Ok((min, false));
    }
    let min = conic_worldmap::infer_grid_base(layers, words, &tops)
        .context(BiomeGridError::ConflictingSurface)?;
    if Some(min) == fallback {
        return Ok((min, false));
    }
    ensure!(
        heights().all(|y| (min..min + layers as i32).contains(&y)),
        BiomeGridError::TerrainOutsideGrid
    );
    check_rows(tags, layers)?;
    Ok((min, true))
}

fn check_rows(tags: &Tags, layers: usize) -> Result<()> {
    if let Some(rows) = tags.get("PostProcessing") {
        ensure!(
            matches!(rows, Value::List(rows) if rows.len() == layers),
            BiomeGridError::RowCount
        );
    }
    Ok(())
}

pub(crate) fn section_coordinate(value: &Value) -> Option<i32> {
    match value {
        Value::Byte(y) => Some(i32::from(*y)),
        Value::Short(y) => Some(i32::from(*y)),
        Value::Int(y) => Some(*y),
        Value::Long(y) => i32::try_from(*y).ok(),
        _ => None,
    }
}

pub(crate) fn has_terrain(tags: &Tags) -> bool {
    tags.contains_key("block_states")
        || tags.contains_key("biomes")
        || tags.contains_key("noise_biomes")
}

/// Section coordinates in a palette chunk. Missing rows leave the upper
/// limit unknown. An empty or sparse terrain list cannot establish it.
#[derive(Clone, Copy)]
pub(crate) struct SavedSections {
    pub min: Option<i32>,
    pub end: Option<i32>,
}

impl SavedSections {
    pub(crate) fn checked_range(min: i32, layers: usize) -> Result<std::ops::Range<i32>> {
        ensure!(
            i8::try_from(min).is_ok() && (1..=256).contains(&layers) && min + layers as i32 <= 128,
            "build height outside section range"
        );
        Ok(min..min + layers as i32)
    }

    pub(crate) fn range(self) -> Option<std::ops::Range<i32>> {
        Some(self.min?..self.end?)
    }

    pub(crate) fn read(body: &Tags) -> Result<Self> {
        let min = match body.get("yPos") {
            Some(value) => {
                let y = section_coordinate(value).context("invalid yPos")?;
                Some(i32::from(
                    i8::try_from(y).context("yPos outside section range")?,
                ))
            }
            None => None,
        };
        let rows = match body.get("PostProcessing") {
            Some(Value::List(rows)) if !rows.is_empty() => Some(rows),
            None | Some(Value::List(_)) => None,
            _ => bail!("invalid PostProcessing"),
        };
        let end = if let (Some(min), Some(rows)) = (min, rows) {
            ensure!(
                rows.len() <= 256 && rows.iter().all(|row| matches!(row, Value::List(_))),
                "invalid PostProcessing"
            );
            Some(Self::checked_range(min, rows.len())?.end)
        } else {
            None
        };
        Ok(Self { min, end })
    }
}

pub(crate) fn light_marker(tags: &Tags) -> bool {
    tags.keys()
        .all(|key| matches!(key.as_str(), "Y" | "SkyLight" | "BlockLight"))
}

// Starting with 21w06a, a dimension's PostProcessing list has one row
// per section, including empty sections above and below sparse terrain.
// After packed tick migration, the new chunk format stores its own origin.
pub(crate) fn processing_layers(tags: &Tags, version: i64) -> Result<Option<usize>> {
    if !(2694..2841).contains(&version) {
        return Ok(None);
    }
    match tags.get("PostProcessing") {
        None => Ok(None),
        Some(Value::List(rows)) if rows.is_empty() => Ok(None),
        Some(Value::List(rows))
            if rows.len() <= 256 && rows.iter().all(|row| matches!(row, Value::List(_))) =>
        {
            Ok(Some(rows.len()))
        }
        _ => Err(BiomeGridError::RowCount.into()),
    }
}

impl Span {
    fn keeps_bounds(self, tags: &Tags, terrain: &[(i32, States<'_>)]) -> Result<bool> {
        let bounds = terrain_bounds(tags, self.version, terrain)?;
        Ok(self
            .layers
            .is_some_and(|layers| bounds == Some([self.min, self.min + layers as i32 - 1])))
    }

    // Before 21w06a, ordinary Anvil columns have 16 sections even when
    // the terrain is sparse. A saved 3D grid takes precedence. Later
    // variable-height worlds need real evidence for both boundaries.
    pub(crate) fn legacy_range(self) -> Result<Option<std::ops::Range<i32>>> {
        self.layers
            .or_else(|| (self.version < 2694).then_some(16))
            .map(|layers| SavedSections::checked_range(self.min, layers))
            .transpose()
    }

    pub fn biome_layers(self) -> Option<usize> {
        self.layers.filter(|_| self.has_grid)
    }

    pub fn read(root: &Value) -> Result<Self> {
        let level = get(root, "Level");
        let version = get(root, "DataVersion")
            .or_else(|| level.and_then(|tags| get(tags, "DataVersion")))
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let Value::Compound(tags) = level.unwrap_or(root) else {
            bail!("invalid terrain chunk")
        };
        let biomes = tags.get("Biomes");
        let grid = match biomes {
            None => None,
            Some(Value::ByteArray(b)) if b.len() == 256 => None,
            Some(Value::IntArray(b)) if b.len() == 256 && version < 2203 => None,
            Some(Value::IntArray(b))
                if b.is_empty() && crate::legacy::biome_placeholder(tags, version) =>
            {
                None
            }
            Some(Value::IntArray(b))
                if (64..=64 * 256).contains(&b.len()) && b.len().is_multiple_of(64) =>
            {
                Some(b.len() / 64)
            }
            _ => bail!("unsupported legacy biome array shape"),
        };
        let layers = if biomes.is_none() && level.is_some() {
            processing_layers(tags, version)?
        } else {
            grid
        };
        let (min, inferred) = match (tags.get("yPos"), layers) {
            (Some(y), _) => (
                i32::from(i8::try_from(y.as_i64().context("invalid yPos")?)?),
                false,
            ),
            (None, Some(16)) if version < 2694 => (0, false),
            (None, Some(layers)) => grid_origin(tags, layers, version)?,
            (None, None) if version >= 2834 => (-4, false),
            _ => (0, false),
        };
        if let Some(layers) = layers {
            ensure!(
                min + layers as i32 <= 128,
                "biome grid outside section range"
            );
        }
        Ok(Self {
            stored: StoredMaps::read(tags, version),
            min,
            layers,
            has_grid: grid.is_some(),
            version,
            inferred,
        })
    }

    // A later edit must be able to recover the same origin after the
    // original heights are invalidated. Never add synthetic yPos tags.
    pub fn refresh(self, tags: &mut Tags) -> Result<()> {
        if self.inferred {
            repair(tags, self, true)?;
        }
        Ok(())
    }
}

// The 1.13 table includes a block if *any* state stops light. In the
// game a thin snow layer does not, and most waterloggable blocks need
// water to do so. Slabs and stairs stop light even when dry.
fn light_113(id: &str, state: &Value, mut flags: u8) -> u8 {
    const LIGHT: u8 = 1 << 4;
    if flags & LIGHT == 0 || id.ends_with("_slab") || id.ends_with("_stairs") {
        return flags;
    }
    let property = |key| {
        properties(state)
            .and_then(|p| get(p, key))
            .and_then(Value::as_str)
    };
    if id == "minecraft:snow" {
        return if property("layers") == Some("8") {
            flags
        } else {
            flags & !LIGHT
        };
    }
    // Replacements may specify only a block name. Corals and conduits
    // default to wet. The ladder also needs water for its motion heights.
    let dry = match property("waterlogged") {
        Some("false") => true,
        Some("true") => false,
        _ => {
            id.ends_with("_fence")
                || id.ends_with("_trapdoor")
                || id.ends_with("_glass_pane")
                || matches!(
                    id,
                    "minecraft:chest"
                        | "minecraft:trapped_chest"
                        | "minecraft:ender_chest"
                        | "minecraft:sign"
                        | "minecraft:wall_sign"
                        | "minecraft:ladder"
                        | "minecraft:glass_pane"
                        | "minecraft:iron_bars"
                        | "minecraft:cobblestone_wall"
                        | "minecraft:mossy_cobblestone_wall"
                )
        }
    };
    if dry {
        flags &= !LIGHT;
        if id == "minecraft:ladder" {
            flags &= !MOTION;
        }
    }
    flags
}

const MOTION: u8 = (1 << 2) | (1 << 3);

fn classify(state: &Value, column: usize) -> Result<u8> {
    let id = name(state).context("missing block ID")?;
    // The source lists only blocks that affect at least one heightmap.
    // A missing row or empty version column may also mean the save uses a
    // newer or renamed block. Only the three air IDs can be safely skipped.
    if id == "minecraft:air" {
        return Ok(0);
    }
    let Some(row) = TABLE.flags.get(id) else {
        return Ok(UNKNOWN);
    };
    let mut flags = row[column] - b'A';
    if flags == 0 && !matches!(id, "minecraft:cave_air" | "minecraft:void_air") {
        return Ok(UNKNOWN);
    }
    // Non-solid blocks use their fluid for motion heights. Since 26.3
    // the no-leaves predicate also counts the water in waterlogged leaves.
    const SURFACE: u8 = 1;
    const FLOOR: u8 = 1 << 1;
    if TABLE.versions[column] == 1484 {
        flags = light_113(id, state, flags);
    }
    let non_solid = flags & (SURFACE | FLOOR) == SURFACE;
    let leaves = flags == 0b0111;
    if non_solid || (leaves && TABLE.versions[column] >= 4998) {
        match properties(state)
            .and_then(|p| get(p, "waterlogged"))
            .and_then(Value::as_str)
        {
            Some("false") if non_solid => flags &= !MOTION,
            Some("true") => flags |= MOTION,
            _ => {}
        }
    }
    Ok(flags)
}

pub(crate) fn repair(tags: &mut Tags, span: Span, explicit: bool) -> Result<bool> {
    let explicit = explicit || span.inferred;
    match rebuild(tags, span, explicit) {
        // Block replacement has already invalidated live heights. Leave
        // them absent for the modded game if a block's behavior is unknown.
        Err(err)
            if !explicit
                && matches!(
                    err.downcast_ref::<UnknownHeightBlock>(),
                    Some(UnknownHeightBlock::Named(_))
                ) =>
        {
            Ok(false)
        }
        result => result,
    }
}

fn rebuild(tags: &mut Tags, span: Span, explicit: bool) -> Result<bool> {
    let version = span.version;
    if let Some(changed) = crate::legacy::repair(tags)? {
        return Ok(changed);
    }
    if span.stored.awaiting_generation(tags, version) {
        ensure!(
            matches!(tags.get("Heightmaps"), None | Some(Value::Compound(_))),
            "invalid Heightmaps"
        );
        // Unfinished terrain has no runtime heightmaps to carry the origin.
        ensure!(
            !span.inferred || span.keeps_bounds(tags, &sections(tags)?)?,
            BiomeGridError::LastSurface
        );
        return Ok(false);
    }
    // Before 18w19a both numeric terrain and early palettes used one array.
    // Later chunks may retain it during upgrade. Deleting the last section
    // invalidates that array but leaves an empty list, meaning all air.
    let single = span.stored == StoredMaps::LegacyArray
        || (version < 1484 && tags.contains_key("Sections") && !tags.contains_key("Heightmaps"));
    if single && !span.inferred {
        ensure!(
            matches!(tags.get("Sections"), Some(Value::List(_))),
            "missing legacy section list"
        );
        let sections = sections(tags)?;
        ensure!(
            version >= 1451 || sections.is_empty(),
            "unexpected palette before 17w47a"
        );
        ensure!(
            sections.iter().all(|(y, _)| (0..16).contains(y)),
            "invalid legacy section height"
        );
        let [tops] = scan::<1, _>(&sections, 1, |state| {
            let id = name(state).context("missing block ID")?;
            if matches!(
                id,
                "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
            ) {
                return Ok(0);
            }
            Ok(crate::legacy::opaque(id).map_or(UNKNOWN, u8::from))
        })?;
        return Ok(crate::legacy::store_heights(
            tags,
            tops.map(|top| top.map_or(0, |y| y + 1)),
        ));
    }
    let Some(column) = TABLE
        .versions
        .partition_point(|&v| v <= version)
        .checked_sub(1)
    else {
        ensure!(
            !explicit,
            "FixHeightmaps requires legacy Sections or a chunk from 18w19a or later"
        );
        return Ok(false);
    };
    let sections = sections(tags)?;
    if sections.is_empty() && !tags.contains_key("Heightmaps") && !span.inferred {
        return Ok(false);
    }
    let min = span.min;
    // PostProcessing in a modern chunk covers even missing upper air
    // sections. Do not narrow a tall dimension to its highest stored block.
    let mut height = match (span.layers, tags.get("PostProcessing")) {
        (Some(n), _) => n as i32 * 16,
        (None, Some(Value::List(rows))) if version >= 2834 && (1..=256).contains(&rows.len()) => {
            rows.len() as i32 * 16
        }
        _ => 256,
    };
    for (y, _) in &sections {
        ensure!(*y >= min, "terrain section below dimension minimum");
        let top = (y - min + 1) * 16;
        ensure!(
            span.layers.is_none() || top <= height,
            "terrain section above biome grid"
        );
        height = height.max(top);
    }
    let bits = (i32::BITS - height.leading_zeros()) as usize;
    let mut enabled = 0b01110;
    if version < 1901 && span.stored != StoredMaps::BeforeLight {
        enabled |= 1 << 4;
    }
    if version >= 1503 {
        enabled |= 1;
    }
    // Terrain edits invalidate live maps before reaching this point.
    // A same-block settings edit can keep complete maps. Still check the
    // section range above and rebuild missing or malformed arrays. An
    // explicit repair always recomputes values, including stale ones.
    if !explicit && let Some(Value::Compound(saved)) = tags.get("Heightmaps") {
        let words = if version >= 2529 {
            256usize.div_ceil(64 / bits)
        } else {
            (256 * bits).div_ceil(64)
        };
        if NAMES.iter().enumerate().all(|(i, key)| {
            enabled & (1 << i) == 0
                || matches!(saved.get(*key), Some(Value::LongArray(v)) if v.len() == words)
        }) {
            return Ok(false);
        }
    }
    let maps = scan::<5, _>(&sections, enabled, |state| classify(state, column))?;
    ensure!(
        !span.inferred
            || maps[0].iter().any(Option::is_some)
            || span.keeps_bounds(tags, &sections)?,
        BiomeGridError::LastSurface
    );
    let mut changed = false;
    let Value::Compound(saved) = tags
        .entry("Heightmaps".into())
        .or_insert_with(|| Value::Compound(Tags::new()))
    else {
        bail!("invalid Heightmaps")
    };
    for (i, (key, heights)) in NAMES.into_iter().zip(maps).enumerate() {
        if enabled & (1 << i) == 0 {
            continue;
        }
        let values = heights.map(|top| top.map_or(0, |y| (y + 1 - min * 16) as u16));
        let tag = Value::LongArray(pack(&values, bits, version >= 2529));
        if saved.get(key) != Some(&tag) {
            saved.insert(key.into(), tag);
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn projected_surface_matches_full_reader_across_palettes_and_heights() -> Result<()> {
        for bits in 4..=10 {
            let last = 1u16 << (bits - 1);
            let mut ids = [0u16; 4096];
            // Half the columns have a block at Y=43, the rest end at Y=-17.
            // Interleave all five kinds of empty space above the surface.
            for (i, id) in ids.iter_mut().enumerate() {
                *id = if i / 256 == 11 && i % 2 == 0 {
                    last
                } else {
                    (i % 5) as u16
                };
            }
            let mut names = vec!["minecraft:air"; usize::from(last) + 1];
            names[1..5].copy_from_slice(&[
                "minecraft:cave_air",
                "minecraft:void_air",
                "minecraft:barrier",
                "minecraft:structure_void",
            ]);
            names[usize::from(last)] = "custom:🧱";
            let classic: Vec<Value> = names.iter().map(|id| nbt!({"Name": *id})).collect();
            let modern: Vec<Value> = names
                .iter()
                .map(|id| nbt!({"id": *id,"properties":{"facing":"east"}}))
                .collect();
            for chunk in [
                nbt!({"Level":{"Sections":[
                    {"Y":-2i8,"Palette":[{"Name":"minecraft:stone"}]},
                    {"Y":2i8,"Palette":classic,"BlockStates":pack(&ids,bits,false)}
                ]}}),
                nbt!({"sections":[
                    {"Y":-2i8,"block_states":{"palette":["minecraft:stone"]}},
                    {"Y":2i8,"block_states":{"palette":modern,"data":pack(&ids,bits,true)}},
                    {"Y":3i8,"SkyLight":fastnbt::ByteArray::new(vec![0;2048])}
                ]}),
                nbt!({"sections":[
                    {"Y":2i8,"block_states":{"palette":names,"data":pack(&ids,bits,true)}},
                    {"Y":-2i8,"block_states":{"palette":[{"":"minecraft:stone"}]}}
                ]}),
            ] {
                let bytes = fastnbt::to_bytes(&chunk)?;
                assert_eq!(decoded_average(&bytes)?, 13);
                assert_eq!(projected_average(&bytes), Some(13));
            }
        }
        Ok(())
    }

    #[test]
    fn projected_surface_preserves_numeric_ids_and_bad_section_errors() -> Result<()> {
        let numeric = fastnbt::to_bytes(&nbt!({"Level":{"Sections":[{"Y":1i8,
            "Blocks":fastnbt::ByteArray::new(vec![1;4096]),
            "Data":fastnbt::ByteArray::new(vec![0;2048])
        }]}}))?;
        assert_eq!(projected_average(&numeric), Some(31));
        assert_eq!(decoded_average(&numeric)?, 31);
        // High bits turn transparent barriers into modded solid blocks.
        let extended = fastnbt::to_bytes(&nbt!({"Level":{"Sections":[{"Y":2i8,
            "Blocks":fastnbt::ByteArray::new(vec![166u8 as i8;4096]),
            "Data":fastnbt::ByteArray::new(vec![0;2048]),
            "Add":fastnbt::ByteArray::new(vec![1;2048])
        }]}}))?;
        assert_eq!(projected_average(&extended), Some(23));
        assert_eq!(decoded_average(&extended)?, 23);
        for chunk in [
            nbt!({"Level":{"Sections":[{"Y":0i8,"Blocks":fastnbt::ByteArray::new(vec![1;4096])}]}}),
            nbt!({"Level":{"Sections":[{"Y":0i8,"Blocks":fastnbt::ByteArray::new(vec![1;4096]),"Data":fastnbt::ByteArray::new(vec![0;2048])},
                                      {"Y":1i8,"Palette":[{"Name":"minecraft:stone"}]}]}}),
            nbt!({"sections":[{"Y":0i8,"Blocks":fastnbt::ByteArray::new(vec![1;4096]),"Data":fastnbt::ByteArray::new(vec![0;2048])}]}),
            nbt!({"sections":[{"Y":128,"block_states":{"palette":["minecraft:stone"]}}]}),
            nbt!({"sections":[{"block_states":{"palette":["minecraft:stone"]}}]}),
            nbt!({"sections":[{"Y":1,"block_states":{"palette":["minecraft:air"]}},
                              {"Y":1,"block_states":{"palette":["minecraft:stone"]}}]}),
            nbt!({"sections":[{"Y":1,"block_states":{"palette":["minecraft:air","minecraft:stone"],
                 "data":fastnbt::LongArray::new(vec![-1;256])}}]}),
            nbt!({"Level":{"Sections":[{"Y":0i8,"Palette":[{}]}]}}),
        ] {
            let bytes = fastnbt::to_bytes(&chunk)?;
            assert_eq!(projected_average(&bytes), None);
            assert_eq!(
                average(&bytes).unwrap_err().to_string(),
                decoded_average(&bytes).unwrap_err().to_string()
            );
        }
        Ok(())
    }

    #[test]
    fn sparse_terrain_must_not_override_conflicting_origin_evidence() -> Result<()> {
        let mut heights = [48u16; 256];
        heights[255] += 1;
        let mut chunk = nbt!({"DataVersion":2730,"Level":{
            "Biomes":fastnbt::IntArray::new(vec![1;1024]),
            "Sections":[{"Y":6i8,"Palette":[{"Name":"minecraft:stone"}]}],
            "Heightmaps":{
                "WORLD_SURFACE":pack(&heights,9,true),
                "OCEAN_FLOOR":pack(&[48;256],9,true)
            }
        }});
        // All blocks fit inside 0..256, but 255 columns imply a bottom
        // of Y=64. Falling back to zero would overwrite every stored map.
        assert_eq!(
            Span::read(&chunk)
                .unwrap_err()
                .downcast::<BiomeGridError>()?,
            BiomeGridError::ConflictingSurface
        );
        let Value::Compound(root) = &mut chunk else {
            unreachable!()
        };
        let Some(Value::Compound(level)) = root.get_mut("Level") else {
            unreachable!()
        };
        let Some(Value::Compound(maps)) = level.get_mut("Heightmaps") else {
            unreachable!()
        };
        maps.remove("WORLD_SURFACE");
        assert_eq!(
            grid_origin(level, 16, 2730)
                .unwrap_err()
                .downcast::<BiomeGridError>()?,
            BiomeGridError::MissingSurface
        );
        level.insert("yPos".into(), Value::Byte(4));
        let span = Span::read(&chunk)?;
        assert_eq!(span.min, 4);
        assert!(!span.inferred);
        Ok(())
    }

    #[test]
    fn bounded_custom_grid_survives_removing_either_endpoint() -> Result<()> {
        for (low, high, width) in [(-8i8, 31i8, 10), (-4, 11, 9), (4, 19, 9)] {
            let layers = (high - low + 1) as usize;
            for keep in [low, high] {
                let root = nbt!({"DataVersion":2730,"Level":{
                    "Biomes":fastnbt::IntArray::new(vec![1;layers * 64]),
                    "Sections":[
                        {"Y":high,"Palette":[{"Name":"minecraft:stone"}]},
                        {"Y":low,"Palette":[{"Name":"minecraft:stone"}]},
                        {"Y":high + 1,"BlockLight":fastnbt::ByteArray::new(vec![0;2048])}
                    ]
                }});
                let span = Span::read(&root)?;
                assert_eq!(span.min, i32::from(low));
                let Some(Value::Compound(mut tags)) = get(&root, "Level").cloned() else {
                    unreachable!()
                };
                tags.insert(
                    "Sections".into(),
                    nbt!([
                        {"Y":keep,"Palette":[{"Name":"minecraft:stone"}]}
                    ]),
                );
                span.refresh(&mut tags)?;
                let expected = pack(&[(keep - low + 1) as u16 * 16; 256], width, true);
                assert_eq!(
                    get(&tags["Heightmaps"], "WORLD_SURFACE"),
                    Some(&Value::LongArray(expected))
                );
                assert_eq!(grid_origin(&tags, layers, 2730)?.0, i32::from(low));
                assert!(!tags.contains_key("yPos"));
            }
        }
        Ok(())
    }

    #[test]
    fn bounded_grid_checks_row_counts_and_does_not_invent_live_maps() -> Result<()> {
        let root = nbt!({"DataVersion":2730,"Level":{
            "Status":"surface","Biomes":fastnbt::IntArray::new(vec![1;1024]),
            "Sections":[
                {"Y":-4i8,"Palette":[{"Name":"minecraft:stone"}]},
                {"Y":11i8,"Palette":[{"Name":"minecraft:stone"}]}
            ]
        }});
        let span = Span::read(&root)?;
        let Some(Value::Compound(mut tags)) = get(&root, "Level").cloned() else {
            unreachable!()
        };
        span.refresh(&mut tags)?;
        assert!(!tags.contains_key("Heightmaps"));
        tags.insert("PostProcessing".into(), Value::List(vec![nbt!([]); 15]));
        assert_eq!(
            grid_origin(&tags, 16, 2730)
                .unwrap_err()
                .downcast::<BiomeGridError>()?,
            BiomeGridError::RowCount
        );
        tags.remove("PostProcessing");
        let Some(Value::List(rows)) = tags.get_mut("Sections") else {
            unreachable!()
        };
        rows.pop();
        assert_eq!(
            span.refresh(&mut tags)
                .unwrap_err()
                .downcast::<BiomeGridError>()?,
            BiomeGridError::LastSurface
        );
        assert!(!tags.contains_key("Heightmaps"));
        Ok(())
    }

    #[test]
    fn malformed_processing_rows_cannot_supply_a_dimension_height() {
        for rows in [nbt!([1, 2]), nbt!(42), Value::List(vec![nbt!([]); 257])] {
            let root = nbt!({"DataVersion":2730,"Level":{"PostProcessing":rows}});
            assert_eq!(
                Span::read(&root)
                    .unwrap_err()
                    .downcast_ref::<BiomeGridError>(),
                Some(&BiomeGridError::RowCount)
            );
        }
    }

    #[test]
    fn post_processing_can_locate_a_dimension_without_biomes() -> Result<()> {
        for (version, bottom, layers, width) in [
            (2694, -4, 24, 9),
            (2730, -4, 16, 9),
            (2730, 4, 16, 9),
            (2730, -8, 40, 10),
        ] {
            let height = (8 - bottom) as u16 * 16;
            let surface = pack(&[height; 256], width, true);
            let chunk = nbt!({"DataVersion":version,"Level":{
                "Sections":[{"Y":7i8,"Palette":[{"Name":"minecraft:stone"}]}],
                "Heightmaps":{"WORLD_SURFACE":surface.clone()},
                "PostProcessing":vec![nbt!([]);layers]
            }});
            let span = Span::read(&chunk)?;
            assert_eq!(span.min, bottom);
            let Some(Value::Compound(mut level)) = get(&chunk, "Level").cloned() else {
                unreachable!()
            };
            repair(&mut level, span, true)?;
            assert!(!level.contains_key("Biomes"));
            assert!(!level.contains_key("yPos"));
            for name in &NAMES[..4] {
                assert_eq!(
                    get(&level["Heightmaps"], name),
                    Some(&Value::LongArray(surface.clone()))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn known_bounds_and_empty_maps_keep_the_standard_origin() -> Result<()> {
        let mut chunk = nbt!({"DataVersion":2730,"Level":{
            "Biomes":fastnbt::IntArray::new(vec![1;1024]),
            "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:stone"}]},
                        {"Y":15i8,"Palette":[{"Name":"minecraft:air"}]}],
            "Heightmaps":{"WORLD_SURFACE":[L;7]}
        }});
        assert_eq!(Span::read(&chunk)?.min, 0);
        let Value::Compound(root) = &mut chunk else {
            unreachable!()
        };
        let Some(Value::Compound(level)) = root.get_mut("Level") else {
            unreachable!()
        };
        level.insert("Sections".into(), Value::List(vec![]));
        level.insert(
            "Heightmaps".into(),
            nbt!({"WORLD_SURFACE":pack(&[0;256],9,true)}),
        );
        assert_eq!(grid_origin(level, 16, 2730)?, (0, false));
        Ok(())
    }

    #[test]
    fn compact_states_use_the_blocks_default_fluid() -> Result<()> {
        for (id, mask) in [
            ("mangrove_propagule", 1),
            ("ladder", 1),
            ("dead_brain_coral", 15),
            ("brain_coral", 13),
            ("bubble_column", 13),
            ("sea_pickle", 13),
            ("water", 13),
        ] {
            let name = format!("minecraft:{id}");
            let state = nbt!({"":name});
            let column = TABLE.versions.binary_search(&5009).unwrap();
            assert_eq!(classify(&state, column)?, mask, "{id}");
        }
        Ok(())
    }

    #[test]
    fn light_blocking_depends_on_the_saved_113_state() -> Result<()> {
        let column = TABLE.versions.binary_search(&1484).unwrap();
        for layers in 1..=8 {
            let snow = nbt!({"Name":"minecraft:snow","Properties":{"layers":layers.to_string()}});
            assert_eq!(classify(&snow, column)?, if layers == 8 { 17 } else { 1 });
        }
        for (name, default, dry, wet) in [
            ("ladder", 1, 1, 29),
            ("oak_fence", 15, 15, 31),
            ("glass_pane", 15, 15, 31),
            ("trapped_chest", 15, 15, 31),
            ("iron_trapdoor", 15, 15, 31),
            ("oak_slab", 31, 31, 31),
            ("quartz_stairs", 31, 31, 31),
            ("tube_coral", 29, 1, 29),
            ("dead_tube_coral", 31, 15, 31),
            ("conduit", 31, 15, 31),
            ("sea_pickle", 13, 1, 13),
        ] {
            let id = format!("minecraft:{name}");
            assert_eq!(
                classify(&nbt!({"Name":id.clone()}), column)?,
                default,
                "{name}"
            );
            for (value, mask) in [("false", dry), ("true", wet)] {
                let state = nbt!({"Name":id.clone(), "Properties":{"waterlogged":value}});
                assert_eq!(classify(&state, column)?, mask, "{name} {value}");
            }
        }
        Ok(())
    }

    #[test]
    fn ice_and_building_blocks_follow_snapshot_boundaries() -> Result<()> {
        for (id, version, mask) in [
            ("ice_crystal", 5122, 1),
            ("icicle", 5122, 15),
            ("brittle_ice", 5124, 15),
            ("packed_ice_bricks", 5125, 15),
            ("snow_brick_slab", 5126, 15),
            ("chiseled_soulshale", 5127, 15),
            ("polished_calcite_wall", 5127, 15),
        ] {
            let name = format!("minecraft:{id}");
            let state = nbt!({"":name.clone()});
            let column = TABLE.versions.binary_search(&version).unwrap();
            assert_eq!(classify(&state, column - 1)?, UNKNOWN, "{id}");
            assert_eq!(classify(&state, column)?, mask, "{id}");
            let wet = nbt!({"id":name,"properties":{"waterlogged":"true"}});
            assert_eq!(classify(&wet, column)?, mask | 12, "{id}");
        }
        Ok(())
    }
}
