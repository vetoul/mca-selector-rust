//! Pre-flattening block IDs and metadata, plus numeric Java Edition biomes.
//! scripts/legacy.py combines MCA Selector 2.9 and PrismarineJS minecraft-data.
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{IntArray, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

#[path = "legacy_tiles.rs"]
pub(crate) mod tiles;
use tiles::Tiles;

type Tags = HashMap<String, Value>;
struct Registry {
    blocks: HashMap<&'static str, Vec<u16>>,
    biomes: HashMap<&'static str, i32>,
    names: HashMap<i32, &'static str>,
    transparent: [bool; 256],
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut out = Registry {
        blocks: HashMap::new(),
        biomes: HashMap::new(),
        names: HashMap::new(),
        transparent: [false; 256],
    };
    let mut rows = include_str!("../data/legacy.txt").lines();
    for id in rows.next().unwrap().split_whitespace() {
        out.transparent[id.parse::<usize>().unwrap()] = true;
    }
    for row in rows.chain(include_str!("../data/legacy_aliases.txt").lines()) {
        let mut data = row.split_whitespace();
        let kind = data.next().unwrap();
        let name = data.next().unwrap();
        match kind {
            "B" => {
                out.blocks
                    .insert(name, data.map(|v| v.parse().unwrap()).collect());
            }
            "M" => {
                let id = data.next().unwrap().parse().unwrap();
                out.biomes.insert(name, id);
                out.names.insert(id, name);
            }
            _ => unreachable!("Invalid generated registry"),
        }
    }
    out.biomes.extend(NUMERIC_BIOME_ALIASES.iter().copied());
    for &(name, ids) in RENAMED_BIOMES {
        out.biomes.entry(name).or_insert(ids[0]);
    }
    out
});

pub(crate) fn block_names() -> impl Iterator<Item = &'static str> {
    REGISTRY.blocks.keys().copied()
}

pub fn variants(id: &str) -> &'static [u16] {
    REGISTRY
        .blocks
        .get(id.strip_prefix("minecraft:").unwrap_or(id))
        .map_or(&[], Vec::as_slice)
}

// The same numeric ID stores ordinary doubles and smooth full blocks.
// A smooth block has no slab placement to carry over to the target.
fn double_slab(state: u16) -> bool {
    matches!(
        (state >> 4, state & 15),
        (43, 0..=7 | 10..=14) | (125, 0..=5) | (181 | 204, 0)
    )
}

fn single_slab(state: u16) -> bool {
    matches!(state >> 4, 44 | 126 | 182 | 205)
}

pub(crate) fn replacement_state(source: u16, sources: &[u16], targets: &[u16]) -> Option<u16> {
    let &default = targets.first()?;
    // Filling a cauldron by name must not drain an existing level 2 or 3
    // back to 1. The broader historical target starts at 0 to empty it.
    if default == 118 * 16 + 1 && targets.contains(&source) {
        return Some(source);
    }
    // A wall torch uses faces 1..=4. Only carry a face the target can
    // represent. A standing torch uses 5 and explicit mount changes must
    // still use the requested default. Prefer the target's lit/unlit ID.
    if matches!(source >> 4, 50 | 75 | 76)
        && matches!(default >> 4, 50 | 75 | 76)
        && (1..=4).contains(&(source & 15))
    {
        let mounted = (default & !15) | (source & 15);
        if targets.contains(&mounted) {
            return Some(mounted);
        }
    }
    // A grouped source selects both halves of a single slab.
    // An explicit _top source can still request a move to the lower half.
    if single_slab(source)
        && source & 8 != 0
        && sources.contains(&(source ^ 8))
        && single_slab(default)
    {
        return Some(default | 8);
    }
    if double_slab(source)
        && single_slab(default)
        && let Some(&double) = targets.iter().find(|&&state| double_slab(state))
    {
        // Preserve the seamless bit only if that encoding is also a
        // registered double of the same material. Explicit _top targets
        // and historical single-slab names have no double variant.
        let seamless = double | 8;
        return Some(if source & 8 != 0 && targets.contains(&seamless) {
            seamless
        } else {
            double
        });
    }
    Some(material_state(source, default))
}

// The axis index is Y, X, Z. Quartz has contiguous variant numbers,
// unlike logs and other pillars. All-bark logs have no stored axis.
fn pillar_axis(state: u16) -> Option<u16> {
    let meta = state & 15;
    match (state >> 4, meta) {
        (17 | 162, 0..=11) | (170 | 202 | 216, 0 | 4 | 8) => Some(meta >> 2),
        (155, 2..=4) => Some(meta - 2),
        _ => None,
    }
}

pub(crate) const STAIR_IDS: [u16; 14] = [
    53, 67, 108, 109, 114, 128, 134, 135, 136, 156, 163, 164, 180, 203,
];

// Legacy queries include metadata 6 and 7 for some six-direction blocks.
// Keep those slots readable, but never transfer them to a new block.
pub(crate) fn reserved_facing(state: u16) -> bool {
    matches!(state >> 4, 29 | 33 | 34 | 137 | 210 | 211) && state & 7 >= 6
}

// Java's filters also match reserved metadata. On a material swap, use
// the placement Minecraft 1.12.2 reads from the old block. Keep the raw
// bits available for identity rules and explicit property validation.
pub(crate) fn stored_placement(state: u16) -> u16 {
    match state >> 4 {
        // On a door, bit 2 means open on the lower half only.
        64 | 71 | 193..=197 if state & 8 != 0 => state & !4,
        id if STAIR_IDS.contains(&id) => state & !8,
        _ => state,
    }
}

// Compute the placement bits to retain once per rule and source state.
fn material_state(source: u16, target: u16) -> u16 {
    if let Some(axis) = pillar_axis(source) {
        match (target >> 4, target & 15) {
            (155, 2) => return target + axis,
            (17 | 162, 0..=3) | (170 | 202 | 216, 0) => return target | (axis << 2),
            _ => {}
        }
    }
    let mask = match (source >> 4, target >> 4) {
        // Saplings store the species in bits 0–2 and the growth stage in
        // bit 3. Only these five farmland crops share the full age range.
        (6, 6) => 8,
        (59 | 104 | 105 | 141 | 142, 59 | 104 | 105 | 141 | 142) => 7,
        // Still and flowing water and lava all encode the level in the
        // entire nibble, including the high bit for falling fluid.
        (8..=11, 8..=11) => 15,
        // Piston bases store six directions and an extension flag. The
        // separate head and moving-piston record are different blocks.
        (29 | 33, 29 | 33) => 15,
        // Both repeater IDs store facing and delay in the same four bits.
        (93 | 94, 93 | 94) => 15,
        // Both cap colors share the same eleven face patterns. The
        // same IDs also encode stems (10 and 15), which are a separate target.
        (99 | 100, 99 | 100)
            if matches!(source & 15, 0..=9 | 14) && matches!(target & 15, 0..=9 | 14) =>
        {
            15
        }
        // Powered and activator rails share both shape and input power.
        // Detector power comes from a cart. Ordinary rails use 6..=9
        // for bends, so masking their high bit could turn a bend into
        // an energized straight rail.
        (27 | 157, 27 | 157) => 15,
        (66, 27 | 28 | 157) if source & 15 <= 5 => 7,
        (27 | 28 | 157, 27 | 28 | 66 | 157) => 7,
        // Buttons use three mounting bits and one power bit. Weighted
        // plates store a signal strength, unlike binary pressure plates.
        (77 | 143, 77 | 143) | (147 | 148, 147 | 148) => 15,
        (70 | 72, 70 | 72) => 1,
        (64 | 71 | 193..=197, 64 | 71 | 193..=197)
        | (96 | 167, 96 | 167)
        | (107 | 183..=187, 107 | 183..=187) => 15,
        (a, b) if STAIR_IDS.contains(&a) && STAIR_IDS.contains(&b) => 15,
        // Both leaf IDs encode species in bits 0–1 and decay flags in bits 2–3.
        (18 | 161, 18 | 161) => 12,
        // Glazed terracotta stores color in the ID. Anvils store damage
        // in bits 2–3. Both use the low two bits for facing, as do
        // carved pumpkins and jack o'lanterns.
        (235..=250, 235..=250) | (145, 145) | (86 | 91, 86 | 91) => 3,
        _ => 0,
    };
    (target & !mask) | (source & mask)
}

// Historical spellings for numeric arrays only. Keep them out of the
// reverse map: a numeric ID written to a palette needs a newer name.
const NUMERIC_BIOME_ALIASES: &[(&str, i32)] = &[
    // 18w06a and 18w08a used these keys before the 1.13 renames.
    ("sky_island_low", 40),
    ("sky_island_medium", 41),
    ("sky_island_high", 42),
    ("sky_island_barren", 43),
    ("warm_deep_ocean", 47),
    ("lukewarm_deep_ocean", 48),
    ("cold_deep_ocean", 49),
    ("frozen_deep_ocean", 50),
    // 1.12.2
    ("extreme_hills", 3),
    ("swampland", 6),
    ("hell", 8),
    ("sky", 9),
    ("ice_flats", 12),
    ("ice_mountains", 13),
    ("mushroom_island", 14),
    ("mushroom_island_shore", 15),
    ("beaches", 16),
    ("forest_hills", 18),
    ("smaller_extreme_hills", 20),
    ("stone_beach", 25),
    ("cold_beach", 26),
    ("roofed_forest", 29),
    ("taiga_cold", 30),
    ("taiga_cold_hills", 31),
    ("redwood_taiga", 32),
    ("redwood_taiga_hills", 33),
    ("extreme_hills_with_trees", 34),
    ("savanna_rock", 36),
    ("mesa", 37),
    ("mesa_rock", 38),
    ("mesa_clear_rock", 39),
    ("void", 127),
    ("mutated_plains", 129),
    ("mutated_desert", 130),
    ("mutated_extreme_hills", 131),
    ("mutated_forest", 132),
    ("mutated_taiga", 133),
    ("mutated_swampland", 134),
    ("mutated_ice_flats", 140),
    ("mutated_jungle", 149),
    ("mutated_jungle_edge", 151),
    ("mutated_birch_forest", 155),
    ("mutated_birch_forest_hills", 156),
    ("mutated_roofed_forest", 157),
    ("mutated_taiga_cold", 158),
    ("mutated_redwood_taiga", 160),
    ("mutated_redwood_taiga_hills", 161),
    ("mutated_extreme_hills_with_trees", 162),
    ("mutated_savanna", 163),
    ("mutated_savanna_rock", 164),
    ("mutated_mesa", 165),
    ("mutated_mesa_rock", 166),
    ("mutated_mesa_clear_rock", 167),
];

pub(crate) const BIOME_RENAMES: i64 = 2838;
pub(crate) const MERGE_DEEP_WARM_OCEAN: i64 = 2843;

// DataVersion 2838 (21w40a) merged height variants and renamed biomes.
// Translate only numeric inputs. Literal palette names can belong to a data
// pack and must remain exact. New names map back to just their base ID.
const RENAMED_BIOMES: &[(&str, &[i32])] = &[
    ("windswept_hills", &[3, 20]),
    ("snowy_plains", &[12, 13]),
    ("sparse_jungle", &[23, 151]),
    ("stony_shore", &[25]),
    ("old_growth_pine_taiga", &[32, 33]),
    ("windswept_forest", &[34]),
    ("wooded_badlands", &[38, 166]),
    ("windswept_gravelly_hills", &[131, 162]),
    ("old_growth_birch_forest", &[155, 156]),
    ("old_growth_spruce_taiga", &[160, 161]),
    ("windswept_savanna", &[163, 164]),
    ("frozen_peaks", &[180]),
    ("jagged_peaks", &[181]),
];

/// Never treat a numeric array as authoritative when the same chunk
/// also supplies section biomes. During conversion the active palette
/// can be noise_biomes alone. Ignore inactive mod fields in older saves.
pub(crate) fn check_numeric_layout(body: &Tags, version: i64) -> Result<()> {
    check_no_section_biomes(body, version, "a numeric biome chunk")
}

/// The Level wrapper determines which body the reader and editor use.
/// Don't discard a competing root grid or create a second one under Level.
pub(crate) fn biome_body(root: &Tags, version: i64) -> Result<&Tags> {
    let Some(level) = root.get("Level") else {
        return Ok(root);
    };
    let Value::Compound(body) = level else {
        bail!("Expected a Level compound for biome storage");
    };
    ensure!(
        !root.contains_key("Biomes"),
        "Ambiguous biome layout. Found root Biomes alongside Level"
    );
    check_no_section_biomes(root, version, "a chunk with a Level wrapper")?;
    Ok(body)
}

fn check_no_section_biomes(body: &Tags, version: i64, layout: &str) -> Result<()> {
    let pending = crate::chunk_status::pending(version, body.get("status").and_then(Value::as_str));
    for key in ["Sections", "sections"] {
        let Some(Value::List(rows)) = body.get(key) else {
            continue;
        };
        for (index, row) in rows.iter().enumerate() {
            let Value::Compound(tags) = row else { continue };
            let field = if tags.contains_key("biomes") {
                "biomes"
            } else if pending && tags.contains_key("noise_biomes") {
                "noise_biomes"
            } else {
                continue;
            };
            bail!("Ambiguous biome layout. Found {key}[{index}].{field} in {layout}");
        }
    }
    Ok(())
}

/// During 2D integer biome generation Minecraft can save a structure
/// reference before it has generated any sections or biome columns.
/// Keep rejecting zero-length arrays in populated or unrelated layouts.
pub(crate) fn biome_placeholder(tags: &Tags, version: i64) -> bool {
    (1466..2203).contains(&version)
        && matches!(tags.get("Biomes"), Some(Value::IntArray(ids)) if ids.is_empty())
        && matches!(
            tags.get("Status").and_then(Value::as_str),
            Some("empty" | "minecraft:empty")
        )
        && matches!(tags.get("Sections"), Some(Value::List(rows)) if rows.is_empty())
        && !tags.contains_key("sections")
}

pub(crate) fn biome_names() -> impl Iterator<Item = (&'static str, i32)> {
    REGISTRY.biomes.iter().map(|(&name, &id)| (name, id))
}

/// Look up names only. A qualified path like `minecraft:34` is not a numeric ID.
pub(crate) fn named_biome(path: &str) -> Option<(&'static str, i32)> {
    REGISTRY
        .biomes
        .get_key_value(path)
        .map(|(&name, &id)| (name, id))
}

// Filter inputs have already been qualified. A bare nonnumeric value
// is a literal palette name and has no numeric counterpart.
pub fn biome_id(name: &str) -> Option<i32> {
    name.parse().ok().or_else(|| {
        let path = name.strip_prefix("minecraft:")?;
        named_biome(path).map(|(_, id)| id)
    })
}

// Allocate once per filter and naming era, outside the chunk loop.
pub fn palette_biome(name: &str, version: i64) -> Option<Box<str>> {
    match name.parse() {
        Ok(id) => biome_name(id, version).map(|path| format!("minecraft:{path}").into_boxed_str()),
        Err(_) => Some(name.into()),
    }
}

pub fn biome_name(id: i32, version: i64) -> Option<&'static str> {
    // The numeric invalid sentinel has no corresponding palette entry.
    if id == -1 {
        return None;
    }
    if version < BIOME_RENAMES {
        return REGISTRY.names.get(&id).copied();
    }
    if let Some(&(name, _)) = RENAMED_BIOMES.iter().find(|(_, ids)| ids.contains(&id)) {
        return Some(name);
    }
    let base = match id {
        15 => 14,       // mushroom fields
        17 | 130 => 2,  // desert
        18 => 4,        // forest
        19 | 133 => 5,  // taiga
        22 | 149 => 21, // jungle
        28 => 27,       // birch forest
        31 | 158 => 30, // snowy taiga
        39 | 167 => 37, // badlands
        47 if version >= MERGE_DEEP_WARM_OCEAN => 44,
        134 => 6,   // swamp
        157 => 29,  // dark forest
        169 => 168, // bamboo jungle
        _ => id,
    };
    REGISTRY.names.get(&base).copied()
}

fn nibble(values: &[i8], i: usize) -> u16 {
    ((values[i / 2] as u8 >> ((i & 1) * 4)) & 15) as u16
}
pub fn put_nibble(values: &mut [i8], i: usize, value: u16) {
    let shift = (i & 1) * 4;
    let byte = values[i / 2] as u8;
    values[i / 2] = ((byte & !(15 << shift)) | (((value & 15) as u8) << shift)) as i8;
}

#[derive(Clone, Copy)]
pub struct Section<'a> {
    pub blocks: &'a [i8],
    pub data: &'a [i8],
    add: Option<&'a [i8]>,
}
impl<'a> Section<'a> {
    pub fn read(tags: &'a Tags) -> Result<Option<Self>> {
        let Some(ids) = tags.get("Blocks") else {
            return Ok(None);
        };
        ensure!(
            !tags.contains_key("Palette")
                && !tags.contains_key("block_states")
                && !tags.contains_key("BlockStates"),
            "mixed numeric and palette section"
        );
        let Value::ByteArray(blocks) = ids else {
            bail!("invalid Blocks type")
        };
        let array = |name| -> Result<Option<&'a [i8]>> {
            match tags.get(name) {
                None => Ok(None),
                Some(Value::ByteArray(data)) => Ok(Some(data)),
                _ => bail!("expected 2048 bytes of {name}"),
            }
        };
        Self::from_arrays(blocks, array("Data")?, array("Add")?).map(Some)
    }
    pub(crate) fn from_arrays(
        blocks: &'a [i8],
        data: Option<&'a [i8]>,
        add: Option<&'a [i8]>,
    ) -> Result<Self> {
        ensure!(blocks.len() == 4096, "expected 4096 block IDs");
        let data = data.context("missing block metadata")?;
        ensure!(data.len() == 2048, "expected 2048 bytes of Data");
        ensure!(
            add.is_none_or(|bytes| bytes.len() == 2048),
            "expected 2048 bytes of Add"
        );
        // Some writers emit Add for every section. Validate the stored
        // length first, then treat all-zero high bits as eight-bit IDs.
        let add = add.filter(|bytes| *bytes != [0; 2048]);
        Ok(Self { blocks, data, add })
    }
    /// The low nibble belongs to the even index and the high nibble
    /// to its odd neighbor. Use this path only for eight-bit IDs
    /// when a query can ignore tall plants or none occur in this section.
    pub fn local_pairs(
        &self,
        resolve_plants: bool,
    ) -> Option<impl Iterator<Item = ([u8; 2], u8)> + '_> {
        if self.add.is_some() || (resolve_plants && self.blocks.contains(&(PLANT_ID as i8))) {
            return None;
        }
        let (pairs, _) = self.blocks.as_chunks::<2>();
        Some(
            pairs
                .iter()
                .zip(self.data)
                .map(|(&[a, b], &meta)| ([a as u8, b as u8], meta as u8)),
        )
    }
    // The first occurrence had the wrong variant. Search only this ID
    // instead of building the entire palette for a single membership test.
    fn find_metadata(&self, start: usize, id: u8, wanted: u16) -> Option<u16> {
        // Entire stone sections commonly use only metadata zero. A
        // nonzero variant cannot occur anywhere in this case, even if
        // every block has the requested ID.
        if wanted & 1 == 0 && self.data == [0; 2048] {
            return None;
        }
        let groups = self.blocks.as_chunks::<8>().0;
        let metadata = self.data.as_chunks::<4>().0;
        let mut previous = None;
        for (&ids, &meta) in groups.iter().zip(metadata).skip(start / 8) {
            if previous == Some((ids, meta)) {
                continue;
            }
            previous = Some((ids, meta));
            if !ids.contains(&(id as i8)) {
                continue;
            }
            for (pair, bits) in ids.as_chunks::<2>().0.iter().zip(meta) {
                let even = 1 << (bits as u8 & 15);
                let odd = 1 << (bits as u8 >> 4);
                if pair[0] == id as i8 && wanted & even != 0 {
                    return Some(even);
                }
                if pair[1] == id as i8 && wanted & odd != 0 {
                    return Some(odd);
                }
            }
        }
        None
    }

    /// The low nibble stores metadata. The optional high four ID bits are
    /// significant, so modded block 257 can never be mistaken for stone.
    pub fn state(&self, i: usize) -> u16 {
        (self.add.map_or(0, |a| nibble(a, i)) << 12)
            | (u16::from(self.blocks[i] as u8) << 4)
            | nibble(self.data, i)
    }
}

/// Old Java worlds store both halves of tall plants as block 175. The
/// upper half takes its species from the block immediately below it.
/// Keep just the section edges we need, before a replacement can edit
/// the lower half. The on-disk section list need not be sorted by Y.
#[derive(Default)]
pub(crate) struct PlantEdges(HashMap<i32, Box<[u16; 256]>>);

const PLANT_ID: u8 = 175;
const PLANT: u16 = (PLANT_ID as u16) << 4;

pub(crate) fn plant_base(state: u16) -> bool {
    (PLANT..=PLANT + 5).contains(&state)
}

pub(crate) fn section_y(tags: &Tags) -> Option<i32> {
    i32::try_from(tags.get("Y")?.as_i64()?).ok()
}

impl PlantEdges {
    pub fn read(sections: &[Value]) -> Result<Self> {
        let mut edges = Self::default();
        for section in sections {
            if let Value::Compound(tags) = section
                && let Some(Value::ByteArray(ids)) = tags.get("Blocks")
                && Self::may_cross(ids)
                && let Some(data) = Section::read(tags)?
            {
                edges.remember(section_y(tags), &data)?;
            }
        }
        Ok(edges)
    }

    pub fn may_cross(ids: &[i8]) -> bool {
        ids.get(3840..4096)
            .is_some_and(|row| row.contains(&(PLANT_ID as i8)))
    }

    pub fn remember(&mut self, y: Option<i32>, data: &Section<'_>) -> Result<()> {
        if let Some(y) = y {
            let row = Box::new(std::array::from_fn(|i| data.state(3840 + i)));
            ensure!(self.0.insert(y, row).is_none(), "duplicate plant section Y");
        }
        Ok(())
    }

    /// Leave an orphan top or a modded neighbor unidentified. In particular,
    /// the three low bits alone cannot tell a sunflower from a peony.
    pub fn resolve(&self, data: &Section<'_>, y: Option<i32>, i: usize, state: u16) -> u16 {
        if !(PLANT + 8..=PLANT + 15).contains(&state) {
            return state;
        }
        let below = if i >= 256 {
            data.state(i - 256)
        } else if let Some(row) = y
            .and_then(|v| v.checked_sub(1))
            .and_then(|v| self.0.get(&v))
        {
            row[i]
        } else {
            return state;
        };
        if plant_base(below) { below } else { state }
    }
}

/// A match on any of these metadata values is enough for this name.
/// Two names may share an ID but require different metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Probe {
    id: u8,
    metadata: u16,
}

/// Bound the number of searches per section. Longer lists are better
/// served by one complete scan. An empty metadata mask ends the list.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Membership([Probe; 4]);

impl Membership {
    pub(crate) fn add(&mut self, name: &str) -> bool {
        let states = variants(name);
        if !name.starts_with("minecraft:") || states.is_empty() || tiles::needs_record(name) {
            return false;
        }
        // A name such as redstone_torch can cover more than one ID.
        for group in states.chunk_by(|a, b| a >> 4 == b >> 4) {
            let id = group[0] >> 4;
            if tiles::relevant(id) || id > u16::from(u8::MAX) {
                return false;
            }
            let probe = Probe {
                id: id as u8,
                metadata: group
                    .iter()
                    .fold(0, |mask, state| mask | (1 << (state & 15))),
            };
            if !self.0.contains(&probe) {
                let Some(slot) = self.0.iter_mut().find(|p| p.metadata == 0) else {
                    return false;
                };
                *slot = probe;
            }
        }
        true
    }
}

/// One 16-bit metadata mask per numeric ID. Ordinary worlds need just
/// 512 bytes. Allocate space for the additional ID bits only on demand.
#[derive(Default)]
pub struct Palette {
    by_id: Vec<u16>,
    tile_names: HashSet<&'static str>,
}

/// Union of the metadata permitted by an exact numeric palette filter.
/// A name may span several IDs and several names may share one state.
pub(crate) struct AllowedStates([u16; 256]);

impl AllowedStates {
    pub(crate) fn new(names: &[String]) -> Box<Self> {
        let mut masks = Box::new(Self([0; 256]));
        for name in names {
            for &state in variants(name) {
                masks.0[usize::from(state >> 4)] |= 1 << (state & 15);
            }
        }
        masks
    }
}

impl Palette {
    pub fn contains_name(&self, name: &str) -> bool {
        self.tile_names.iter().any(|&n| tiles::matches(n, name))
            || variants(name).iter().any(|&state| self.contains(state))
    }

    pub(crate) fn contains_exact_name(&self, name: &str) -> bool {
        // Java 2.9 checks every original ID row for equality. Metadata
        // within a row is interchangeable. Keep later aliases (such as
        // single and double slabs) out of this rule.
        match name {
            "minecraft:comparator"
            | "minecraft:daylight_detector"
            | "minecraft:dead_bush"
            | "minecraft:furnace"
            | "minecraft:redstone_lamp"
            | "minecraft:redstone_ore"
            | "minecraft:redstone_torch"
            | "minecraft:redstone_wall_torch"
            | "minecraft:repeater" => {
                let states = variants(name);
                !states.is_empty()
                    && states
                        .chunk_by(|a, b| a >> 4 == b >> 4)
                        .all(|row| row.iter().any(|&state| self.contains(state)))
            }
            _ => self.contains_name(name),
        }
    }

    pub(crate) fn covered_by(&self, allowed: &AllowedStates, names: &[String]) -> bool {
        // Extended IDs are outside the registry. Reject a nonempty high
        // mask even if the low byte happens to match an allowed block.
        let (vanilla, extended) = self.by_id.split_at(self.by_id.len().min(allowed.0.len()));
        vanilla
            .iter()
            .zip(&allowed.0)
            .all(|(&bits, &mask)| bits & !mask == 0)
            && extended.iter().all(|&bits| bits == 0)
            && self
                .tile_names
                .iter()
                .all(|name| names.iter().any(|w| tiles::matches(name, w)))
    }

    pub fn contains(&self, state: u16) -> bool {
        self.by_id
            .get(usize::from(state >> 4))
            .is_some_and(|bits| bits & (1 << (state & 15)) != 0)
    }

    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.by_id.iter().enumerate().flat_map(|(id, &bits)| {
            let mut remaining = bits;
            std::iter::from_fn(move || {
                if remaining == 0 {
                    return None;
                }
                let meta = remaining.trailing_zeros() as u16;
                remaining &= remaining - 1;
                Some((id as u16) << 4 | meta)
            })
        })
    }

    /// Keep matching states across sections. Only stop when every group
    /// has a hit, including groups requested by separate OR branches.
    pub(crate) fn find_states(
        &mut self,
        data: &Section<'_>,
        y: Option<i32>,
        edges: &PlantEdges,
        tiles: &Tiles,
        wanted: &Membership,
    ) -> bool {
        let mut complete = true;
        for &Probe { id, metadata } in &wanted.0 {
            if metadata == 0 {
                break;
            }
            let index = usize::from(id);
            if self
                .by_id
                .get(index)
                .is_some_and(|bits| bits & metadata != 0)
            {
                continue;
            }
            let Some(i) = memchr::memchr(id, bytemuck::cast_slice(data.blocks)) else {
                complete = false;
                continue;
            };
            let state = edges.resolve(data, y, i, data.state(i));
            let bit = 1 << (state & 15);
            let hit = if state >> 4 == u16::from(id) && metadata & bit != 0 {
                bit
            } else if data.add.is_some() || id == PLANT_ID {
                // High bits and plant neighbors can distinguish identical
                // groups. Scan the section once for all remaining probes.
                self.extend(data, y, edges, tiles);
                return false;
            } else if let Some(bit) = data.find_metadata(i, id, metadata) {
                bit
            } else {
                complete = false;
                continue;
            };
            if index >= self.by_id.len() {
                self.by_id.resize(index + 1, 0);
            }
            self.by_id[index] |= hit;
        }
        complete
    }

    pub fn extend(
        &mut self,
        data: &Section<'_>,
        y: Option<i32>,
        edges: &PlantEdges,
        tiles: &Tiles,
    ) {
        let ids = if data.add.is_some() { 4096 } else { 256 };
        if self.by_id.len() < ids {
            self.by_id.resize(ids, 0);
        }
        // A group of eight neighboring IDs shares four metadata bytes.
        // Repeated groups only contribute once to a set of states. A
        // block entity or tall plant can depend on its exact position.
        if !tiles.in_section(data.blocks) {
            let ids = data.blocks.as_chunks::<8>().0;
            let metadata = data.data.as_chunks::<4>().0;
            let extra = data.add.map(|a| a.as_chunks::<4>().0);
            let mut previous = None;
            for (index, (&group, &meta)) in ids.iter().zip(metadata).enumerate() {
                let high = extra.map_or([0; 4], |a| a[index]);
                if previous == Some((group, meta, high)) {
                    continue;
                }
                if group.contains(&(PLANT_ID as i8)) {
                    for i in index * 8..(index + 1) * 8 {
                        let state = edges.resolve(data, y, i, data.state(i));
                        self.by_id[usize::from(state >> 4)] |= 1 << (state & 15);
                    }
                    continue;
                }
                previous = Some((group, meta, high));
                for ((&[a, b], value), upper) in group.as_chunks::<2>().0.iter().zip(meta).zip(high)
                {
                    let value = value as u8;
                    let upper = upper as u8 as usize;
                    let even = ((upper & 15) << 8) | a as u8 as usize;
                    let odd = ((upper >> 4) << 8) | b as u8 as usize;
                    self.by_id[even] |= 1 << (value & 15);
                    self.by_id[odd] |= 1 << (value >> 4);
                }
            }
            return;
        }
        let mut last = None;
        for i in 0..4096 {
            let state = edges.resolve(data, y, i, data.state(i));
            if let Some(record) = tiles.at(state, y, i) {
                self.tile_names.insert(record.name());
                continue;
            }
            if last != Some(state) {
                self.by_id[usize::from(state >> 4)] |= 1 << (state & 15);
                last = Some(state);
            }
        }
    }
}

pub fn palette(root: &Value) -> Result<Option<Palette>> {
    use crate::query::get;
    let body = get(root, "Level").unwrap_or(root);
    let version = get(root, "DataVersion")
        .or_else(|| get(body, "DataVersion"))
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let Value::Compound(body) = body else {
        return Ok(None);
    };
    let Some(Value::List(sections)) = body.get("Sections") else {
        return Ok(None);
    };
    let edges = PlantEdges::read(sections)?;
    let tiles = Tiles::read(body, version)?;
    let mut seen = None;
    let mut has_palette = false;
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section")
        };
        if let Some(data) = Section::read(tags)? {
            seen.get_or_insert_with(Palette::default).extend(
                &data,
                section_y(tags),
                &edges,
                &tiles,
            );
        } else {
            has_palette |= tags.contains_key("Palette") || tags.contains_key("block_states");
        }
    }
    ensure!(!has_palette || seen.is_none(), "mixed section layouts");
    Ok(seen)
}

/// Numeric columns store unsigned IDs in a byte. Later grids use signed
/// 32-bit IDs and custom vertical ranges, with 64 cells per section.
#[derive(Clone, Copy)]
pub(crate) enum BiomeGrid<'a> {
    Columns(&'a [i8]),
    Cells(&'a [i32]),
    // NBT integer arrays can start at any byte boundary. Compare the four
    // bytes directly for a single ID and decode only distinct runs for sets.
    Encoded(&'a [[u8; 4]]),
}

// Both decoded and on-disk grids contain 64 cells per section. Compare
// 32 at a time so the compiler can vectorize the inner loop, then stop at
// the first decisive batch. Encoded cells need no alignment or byte swap.
fn match_cells<T: Copy + Eq>(values: &[T], id: T, exact: bool) -> bool {
    let (batches, tail) = values.as_chunks::<32>();
    debug_assert!(tail.is_empty(), "validated biome grid");
    if exact {
        batches
            .iter()
            .all(|row| row.iter().fold(true, |all, &v| all & (v == id)))
    } else {
        batches
            .iter()
            .any(|row| row.iter().fold(false, |any, &v| any | (v == id)))
    }
}

impl<'a> BiomeGrid<'a> {
    pub(crate) fn valid_cells(count: usize) -> bool {
        (64..=64 * 256).contains(&count) && count.is_multiple_of(64)
    }

    pub fn read(value: &'a Value) -> Result<Self> {
        match value {
            Value::ByteArray(ids) if ids.len() == 256 => Ok(Self::Columns(ids)),
            Value::IntArray(ids) if Self::valid_cells(ids.len()) => Ok(Self::Cells(ids)),
            _ => bail!("invalid numeric biome array"),
        }
    }

    /// Equality with one requested name requires every cell to match.
    /// A single ID never needs a distinct-value set.
    pub fn matches(&self, id: i32, exact: bool) -> bool {
        match self {
            Self::Columns(ids) => {
                let Ok(id) = u8::try_from(if id == -1 { 255 } else { id }) else {
                    return false;
                };
                if exact {
                    ids.iter().all(|&v| v == id as i8)
                } else {
                    memchr::memchr(id, bytemuck::cast_slice(ids)).is_some()
                }
            }
            Self::Encoded(ids) => match_cells(ids, id.to_be_bytes(), exact),
            Self::Cells(ids) => match_cells(ids, id, exact),
        }
    }

    #[cfg(test)]
    pub fn distinct(self) -> HashSet<i32> {
        match self {
            Self::Columns(ids) => ids
                .chunk_by(|a, b| a == b)
                .map(|run| i32::from(run[0] as u8))
                .collect(),
            Self::Encoded(ids) => ids.iter().copied().map(i32::from_be_bytes).collect(),
            Self::Cells(ids) => ids.chunk_by(|a, b| a == b).map(|run| run[0]).collect(),
        }
    }
}

fn heights(body: &Tags, average: bool) -> Result<Option<[i32; 256]>> {
    let Some(Value::List(sections)) = body.get("Sections") else {
        return Ok(None);
    };
    ensure!(
        !body.contains_key("sections"),
        "multiple terrain section lists"
    );
    let mut present = false;
    let mut has_palette = false;
    let mut levels: [Option<Section<'_>>; 16] = std::array::from_fn(|_| None);
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section")
        };
        let Some(data) = Section::read(tags)? else {
            ensure!(
                !tags.contains_key("Data") && !tags.contains_key("Add"),
                "block metadata without numeric blocks"
            );
            has_palette |= tags.contains_key("Palette")
                || tags.contains_key("BlockStates")
                || tags.contains_key("block_states");
            continue;
        };
        present = true;
        let y = tags
            .get("Y")
            .and_then(Value::as_i64)
            .context("missing section Y")?;
        ensure!(
            (0..16).contains(&y) && levels[y as usize].is_none(),
            "invalid or repeated legacy section Y"
        );
        levels[y as usize] = Some(data);
    }
    // A lower block with unknown opacity is harmless if we already found
    // this column's surface. Validate all sections before taking shortcuts.
    if !present {
        return Ok(None);
    }
    ensure!(!has_palette, "mixed section layouts");
    scan_heights(levels, average).map(Some)
}

fn scan_heights(levels: [Option<Section<'_>>; 16], average: bool) -> Result<[i32; 256]> {
    let mut out = [0; 256];
    let transparent = (!average).then(|| &REGISTRY.transparent);
    let mut remaining = out.len();
    for (y, section) in levels.into_iter().enumerate().rev() {
        let Some(data) = section else { continue };
        for (col, top) in out.iter_mut().enumerate() {
            if *top != 0 {
                continue;
            }
            for row in (0..16).rev() {
                let id = data.state(row * 256 + col) >> 4;
                let empty = if let Some(transparent) = transparent {
                    // The 1.12.2 registry skips two IDs before structure_block.
                    // Modded saves can use those slots even without an Add array.
                    ensure!(
                        id <= 252 || id == 255,
                        crate::heights::UnknownHeightBlock::Numeric(id)
                    );
                    transparent[usize::from(id)]
                } else {
                    matches!(id, 0 | 166 | 217)
                };
                if !empty {
                    *top = (y * 16 + row) as i32 + i32::from(!average);
                    remaining -= 1;
                    if remaining == 0 {
                        return Ok(out);
                    }
                    break;
                }
            }
        }
    }
    Ok(out)
}

// The caller has seen at least one numeric section under Level.Sections.
// Decline mixed or incomplete data so the normal reader reports its error.
pub(crate) fn projected_average(sections: &[crate::block_sections::Section<'_>]) -> Option<i64> {
    let mut levels = [None; 16];
    for section in sections {
        if section.has_palette() {
            return None;
        }
        let Some(blocks) = &section.blocks else {
            if section.data.is_some() || section.add.is_some() {
                return None;
            }
            continue;
        };
        let slot = levels.get_mut(usize::try_from(section.y?).ok()?)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(
            Section::from_arrays(blocks, section.data.as_deref(), section.add.as_deref()).ok()?,
        );
    }
    let tops = scan_heights(levels, true).ok()?;
    Some(i64::from(tops.iter().sum::<i32>()) / 256)
}

pub fn average(body: &Tags) -> Result<Option<i64>> {
    Ok(heights(body, true)?.map(|v| i64::from(v.iter().sum::<i32>()) / 256))
}
// A flattened name can map to multiple numeric states. Only use it for
// legacy light heights if every possible ID has the same opacity.
pub(crate) fn opaque(name: &str) -> Option<bool> {
    let mut states = variants(name)
        .iter()
        .map(|id| REGISTRY.transparent[usize::from(id >> 4)]);
    let transparent = states.next()?;
    states.all(|v| v == transparent).then_some(!transparent)
}

pub fn repair(body: &mut Tags) -> Result<Option<bool>> {
    let Some(values) = heights(body, false)? else {
        return Ok(None);
    };
    Ok(Some(store_heights(body, values)))
}

pub(crate) fn store_heights(body: &mut Tags, values: [i32; 256]) -> bool {
    let map = Value::IntArray(IntArray::new(values.to_vec()));
    let changed = body.get("HeightMap") != Some(&map);
    if changed {
        body.insert("HeightMap".to_owned(), map);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biome_batches_check_every_cell_and_respect_encoded_boundaries() {
        let mut raw = [0; 4 * 128 + 3];
        for offset in 0..4 {
            let bytes = raw[offset..offset + 4 * 128].as_chunks_mut::<4>().0;
            for (base, other) in [
                (1i32, 65537i32),
                (-1, 255),
                (i32::MIN, i32::MAX),
                (0x12345678, -1),
            ] {
                let mut cells = [base; 128];
                bytes.fill(base.to_be_bytes());
                for i in 0..=cells.len() {
                    if i != 0 {
                        cells[i - 1] = other;
                        bytes[i - 1] = other.to_be_bytes();
                    }
                    for grid in [BiomeGrid::Cells(&cells), BiomeGrid::Encoded(bytes)] {
                        assert!(grid.matches(base, false));
                        assert_eq!(grid.matches(base, true), i == 0);
                        assert_eq!(grid.matches(other, false), i != 0);
                        assert!(!grid.matches(other, true));
                        // This value can straddle two consecutive IDs but
                        // never occurs at an actual cell boundary.
                        assert!(!grid.matches(0x34567812, false));
                    }
                    if i != 0 {
                        cells[i - 1] = base;
                        bytes[i - 1] = base.to_be_bytes();
                    }
                }
            }
        }
    }

    #[test]
    fn exact_palette_masks_cover_each_variant_but_never_extended_ids() {
        for (&name, states) in &REGISTRY.blocks {
            let names = [format!("minecraft:{name}")];
            let allowed = AllowedStates::new(&names);
            let mut found = Palette {
                by_id: vec![0; 256],
                ..Default::default()
            };
            for &state in states {
                found.by_id[usize::from(state >> 4)] |= 1 << (state & 15);
            }
            assert!(found.covered_by(&allowed, &names), "{name}");
            for &state in states {
                let id = usize::from(state >> 4);
                let original = found.by_id[id];
                found.by_id[id] = u16::MAX;
                assert_eq!(
                    found.covered_by(&allowed, &names),
                    original == u16::MAX,
                    "{name}"
                );
                found.by_id[id] = original;
            }
            let low = usize::from(states[0] >> 4);
            found.by_id.resize(4096, 0);
            assert!(found.covered_by(&allowed, &names), "{name}");
            found.by_id[256 + low] = found.by_id[low];
            assert!(!found.covered_by(&allowed, &names), "{name}");
        }
    }

    #[test]
    fn exact_palette_keeps_block_entity_variants_and_aliases_distinct() {
        let names =
            ["minecraft:bed", "minecraft:red_wool", "minecraft:blue_wool"].map(String::from);
        let allowed = AllowedStates::new(&names);
        let mut found = Palette {
            by_id: vec![0; 256],
            tile_names: ["red_bed", "white_bed"].into(),
        };
        found.by_id[35] = (1 << 14) | (1 << 11);
        assert!(found.covered_by(&allowed, &names));
        found.by_id[35] |= 1;
        assert!(!found.covered_by(&allowed, &names));
        found.by_id[35] &= !1;
        found.tile_names.insert("white_banner");
        assert!(!found.covered_by(&allowed, &names));
    }

    #[test]
    fn numeric_torches_keep_wall_faces_and_respect_explicit_mount_changes() {
        let replace =
            |state, from, to| replacement_state(state, variants(from), variants(to)).unwrap();
        for face in 1..=4 {
            let wall = 50 * 16 + face;
            let lit = 76 * 16 + face;
            let off = 75 * 16 + face;
            assert_eq!(replace(wall, "wall_torch", "redstone_wall_torch"), lit);
            assert_eq!(replace(wall, "wall_torch", "unlit_redstone_torch"), off);
            for source in [lit, off] {
                assert_eq!(replace(source, "redstone_wall_torch", "wall_torch"), wall);
                assert_eq!(replace(source, "redstone_wall_torch", "torch"), 50 * 16 + 5);
            }
        }
        for direction in 0..4 {
            let pumpkin = 86 * 16 + direction;
            let lantern = 91 * 16 + direction;
            assert_eq!(
                replace(pumpkin, "carved_pumpkin", "jack_o_lantern"),
                lantern
            );
            assert_eq!(replace(lantern, "lit_pumpkin", "pumpkin"), pumpkin);
        }
    }

    #[test]
    fn cap_recoloring_keeps_faces_and_respects_explicit_stem_targets() {
        let brown = variants("brown_mushroom_block");
        let red = variants("red_mushroom_block");
        let stems = variants("mushroom_stem");
        for (from, to) in [(brown, red), (red, brown)] {
            for &cap in from {
                let changed = replacement_state(cap, from, to).unwrap();
                assert!(to.contains(&changed));
                assert_eq!(cap & 15, changed & 15);
                assert_eq!(replacement_state(cap, from, stems), Some(stems[0]));
            }
            for &stem in stems {
                assert_eq!(replacement_state(stem, stems, to), Some(to[0]));
            }
        }
    }

    #[test]
    fn fluid_swaps_retain_level_and_falling_flag_only_between_fluids() {
        for from in 8..=11 {
            for level in 0..16 {
                let source = from * 16 + level;
                for to in 8..=11 {
                    assert_eq!(material_state(source, to * 16), to * 16 + level);
                }
                assert_eq!(material_state(source, 16), 16);
                assert_eq!(material_state(16 + level, from * 16), from * 16);
            }
        }
    }

    #[test]
    fn only_quartz_pillars_transfer_an_axis() {
        let quartz = 155 * 16;
        let plain = variants("quartz_block");
        let pillars = variants("quartz_pillar");
        assert_eq!(plain.first(), Some(&quartz));
        assert_eq!(pillars, &[quartz + 2, quartz + 3, quartz + 4]);
        for meta in 0..16 {
            let state = quartz + meta;
            assert_eq!(plain.contains(&state), !matches!(meta, 1..=4));
            assert_eq!(
                variants("chiseled_quartz_block").contains(&state),
                meta == 1
            );
            if !pillars.contains(&state) {
                assert_eq!(pillar_axis(state), None);
                assert_eq!(material_state(state, 17 * 16 + 2), 17 * 16 + 2);
            }
        }
    }

    #[test]
    fn pillar_swaps_translate_quartz_axes_and_keep_log_species() {
        for axis in 0..3 {
            let quartz = 155 * 16 + 2 + axis;
            for target in [17 * 16 + 3, 162 * 16 + 1, 170 * 16, 202 * 16, 216 * 16] {
                let oriented = target + axis * 4;
                assert_eq!(material_state(quartz, target), oriented);
                assert_eq!(material_state(oriented, 155 * 16 + 2), quartz);
                assert_eq!(material_state(oriented, 155 * 16 + 1), 155 * 16 + 1);
                assert_eq!(material_state(oriented, 17 * 16 + 12), 17 * 16 + 12);
            }
        }
        for source in [155 * 16, 155 * 16 + 1, 17 * 16 + 12, 18 * 16 + 8] {
            assert_eq!(material_state(source, 202 * 16), 202 * 16);
        }
    }

    #[test]
    fn growth_survives_numeric_replacements_without_changing_the_target_species() {
        for from in 0..6 {
            for to in 0..6 {
                for stage in [0, 8] {
                    let source = 6 * 16 + from + stage;
                    let target = 6 * 16 + to;
                    assert_eq!(material_state(source, target), target + stage);
                }
            }
        }
        let crops = [59, 104, 105, 141, 142];
        for from in crops {
            for age in 0..8 {
                let source = from * 16 + age;
                for to in crops {
                    assert_eq!(material_state(source, to * 16), to * 16 + age);
                }
                // Beetroots use only ages 0–3.
                for other in [6, 207] {
                    assert_eq!(material_state(source, other * 16), other * 16);
                    assert_eq!(material_state(other * 16 + 1, from * 16), from * 16);
                }
            }
        }
    }

    #[test]
    fn material_rules_separate_placement_from_species_color_and_damage() {
        for flags in [0, 4, 8, 12] {
            let oak = 18 * 16 + flags;
            let dark_oak = 161 * 16 + 1 + flags;
            assert_eq!(material_state(oak, 161 * 16 + 1), dark_oak);
            assert_eq!(material_state(dark_oak, 18 * 16 + 8), oak);
            assert_eq!(material_state(oak, 18 * 16 + 2), oak + 2);
        }
        for facing in 0..4 {
            let white = 235 * 16 + facing;
            let anvil = 145 * 16 + facing;
            assert_eq!(material_state(white, 250 * 16), 250 * 16 + facing);
            assert_eq!(material_state(anvil, 145 * 16 + 8), anvil + 8);
            assert_eq!(material_state(anvil + 8, 145 * 16), anvil);
            assert_eq!(material_state(white, 145 * 16), 145 * 16);
        }
        assert_eq!(material_state(17 * 16 + 4, 18 * 16), 18 * 16);
        assert_eq!(material_state(18 * 16 + 12, 17 * 16), 17 * 16);
    }

    #[test]
    fn original_block_names_are_distinct_and_use_valid_metadata() {
        let mut seen = HashSet::new();
        for row in include_str!("../data/legacy.txt")
            .lines()
            .chain(include_str!("../data/legacy_aliases.txt").lines())
        {
            if let Some(block) = row.strip_prefix("B ") {
                let name = block.split_whitespace().next().unwrap();
                assert!(!name.contains(':'), "namespaced numeric alias {name}");
                assert!(seen.insert(name), "duplicate block name {name}");
                assert!(!variants(name).is_empty());
                assert_eq!(variants(name), variants(&format!("minecraft:{name}")));
                assert!(variants(&format!("mod:{name}")).is_empty());
            }
        }
        assert_eq!(variants("planks"), &[80, 81, 82, 83, 84, 85]);
        assert_eq!(
            variants("double_plant"),
            &[2800, 2801, 2802, 2803, 2804, 2805]
        );
        assert_eq!(
            variants("golden_rail"),
            &[432, 433, 434, 435, 436, 437, 440, 441, 442, 443, 444, 445]
        );
        assert_eq!(variants("powered_rail"), variants("golden_rail"));
        for name in ["detector_rail", "activator_rail"] {
            let states = variants(name);
            assert_eq!(states.len(), 12);
            assert!(states.iter().all(|v| v & 7 <= 5));
        }
        let door = variants("wooden_door");
        assert_eq!(door[0], 1027);
        let mut all = door.to_vec();
        all.sort_unstable();
        assert_eq!(all, (1024..1036).collect::<Vec<_>>());
        for (name, state) in [
            ("leaves", 18 * 16 + 8),
            ("piston_extension", 36 * 16 + 2),
            ("stone_stairs", 67 * 16 + 3),
            ("lit_pumpkin", 91 * 16 + 2),
            ("unpowered_repeater", 93 * 16 + 2),
            ("powered_repeater", 94 * 16 + 2),
            ("fence_gate", 107 * 16 + 2),
            ("wooden_button", 143 * 16 + 4),
            ("unpowered_comparator", 149 * 16 + 2),
            ("powered_comparator", 150 * 16 + 2),
            ("leaves2", 161 * 16 + 8),
            ("silver_shulker_box", 227 * 16 + 1),
            ("silver_glazed_terracotta", 243 * 16 + 2),
        ] {
            assert_eq!(variants(name)[0], state, "{name}");
        }
        assert_eq!(
            variants("unlit_redstone_torch"),
            &[1205, 1201, 1202, 1203, 1204]
        );
        for (name, id) in [
            ("chest", 54),
            ("ender_chest", 130),
            ("trapped_chest", 146),
            ("wall_banner", 177),
            ("portal", 90),
            ("nether_portal", 90),
        ] {
            let values = variants(name);
            assert_eq!(values[0], id * 16 + if id == 90 { 1 } else { 2 });
            assert!(values.contains(&(id * 16)), "keep reserved states readable");
        }
        assert_eq!(variants("snow_layer"), variants("snow"));
        assert_eq!(variants("snow_block"), &[1280]);
        assert_eq!(variants("grass"), &[497]);
        assert_eq!(variants("grass_block"), &[32]);
    }

    #[test]
    fn legacy_names_do_not_replace_palette_keys() {
        let mut distinct = HashSet::new();
        for &(name, id) in NUMERIC_BIOME_ALIASES {
            assert!(distinct.insert(id));
            assert_eq!(biome_id(name), None);
            assert_eq!(biome_id(&format!("minecraft:{name}")), Some(id));
            assert_eq!(biome_id(&format!("mod:{name}")), None);
            for version in [2837, 2838, 4189] {
                assert_ne!(biome_name(id, version).unwrap(), name);
                assert_eq!(palette_biome(name, version).as_deref(), Some(name));
            }
        }
    }

    #[test]
    fn repeated_groups_keep_different_metadata_and_plant_neighbors() -> Result<()> {
        let mut blocks = [1i8; 4096];
        let mut meta = [0i8; 2048];
        // Identical groups of plant tops share the same ID and metadata.
        // Only the first two have valid bases in the preceding section.
        let mut lower = [0i8; 4096];
        let mut below = [0i8; 2048];
        for (offset, species) in [(0, 1), (8, 5)] {
            lower[3840 + offset] = PLANT_ID as i8;
            put_nibble(&mut below, 3840 + offset, species);
        }
        let mut edges = PlantEdges::default();
        edges.remember(Some(2), &Section::from_arrays(&lower, Some(&below), None)?)?;
        for i in [0, 8, 16] {
            blocks[i] = PLANT_ID as i8;
            put_nibble(&mut meta, i, 8);
        }
        // All other groups are stone. Each nibble position can be the
        // only difference between two groups, including the very last.
        for i in 0..8 {
            put_nibble(&mut meta, 4096 - (8 - i) * 8 + i, i as u16 + 1);
        }
        let section = Section::from_arrays(&blocks, Some(&meta), None)?;
        let mut result = Palette::default();
        result.extend(&section, Some(3), &edges, &Tiles::default());
        let expected: Vec<u16> = (16..=24).chain([PLANT + 1, PLANT + 5, PLANT + 8]).collect();
        assert_eq!(result.iter().collect::<Vec<_>>(), expected);
        Ok(())
    }

    #[test]
    fn empty_high_bits_use_short_ids_only_after_length_validation() -> Result<()> {
        let blocks = [1; 4096];
        let meta = [0; 2048];
        for bad in [&[0; 2047][..], &[0; 2049]] {
            assert!(Section::from_arrays(&blocks, Some(&meta), Some(bad)).is_err());
        }
        let data = Section::from_arrays(&blocks, Some(&meta), Some(&[0; 2048]))?;
        assert_eq!(data.local_pairs(false).unwrap().count(), 2048);
        let mut palette = Palette::default();
        palette.extend(&data, None, &PlantEdges::default(), &Tiles::default());
        assert_eq!(palette.by_id.len(), 256);
        assert!(palette.iter().eq([16]));
        Ok(())
    }

    #[test]
    fn repeated_groups_distinguish_every_high_nibble() -> Result<()> {
        let blocks = [1; 4096];
        let meta = [0x42; 2048];
        let mut high = [0; 2048];
        let mut expected = vec![18, 20];
        // The low IDs and metadata never change. Only the last eight
        // groups introduce extended IDs, including the final odd slot.
        for offset in 0..8 {
            let id = offset as u16 + 8;
            put_nibble(&mut high, 4096 - (8 - offset) * 8 + offset, id);
            expected.push((id << 12) | if offset % 2 == 0 { 18 } else { 20 });
        }
        let data = Section::from_arrays(&blocks, Some(&meta), Some(&high))?;
        assert!(data.local_pairs(false).is_none());
        let mut palette = Palette::default();
        palette.extend(&data, None, &PlantEdges::default(), &Tiles::default());
        assert_eq!(palette.iter().collect::<Vec<_>>(), expected);
        Ok(())
    }

    #[test]
    fn numeric_palette_keeps_even_and_odd_metadata_and_extended_ids() -> Result<()> {
        let edges = PlantEdges::default();
        let mut result = Palette::default();
        let mut expected = HashSet::new();
        let mut blocks = [0i8; 4096];
        let mut data = [0i8; 2048];
        let mut add = [0i8; 2048];
        for (i, block) in blocks.iter_mut().enumerate() {
            let id = (i / 16) as u8;
            *block = if id == 175 { 0 } else { id as i8 };
            put_nibble(&mut data, i, (15 - i % 16) as u16);
            put_nibble(&mut add, i, (i % 16) as u16);
        }
        // The same low ID occurs with 16 different metadata values.
        // Adding a high ID nibble must not erase any earlier state.
        for extra in [None, Some(add.as_slice()), None] {
            let section = Section::from_arrays(&blocks, Some(&data), extra)?;
            assert_eq!(section.local_pairs(true).is_some(), extra.is_none());
            result.extend(&section, Some(0), &edges, &Tiles::default());
            for i in 0..4096 {
                let id = if i / 16 == 175 { 0 } else { i / 16 };
                let high = if extra.is_some() { i % 16 } else { 0 };
                expected.insert(((high << 12) | (id << 4) | (15 - i % 16)) as u16);
            }
            assert_eq!(result.iter().collect::<HashSet<_>>(), expected);
            assert_eq!(result.iter().count(), expected.len());
            for v in 0..=u16::MAX {
                assert_eq!(result.contains(v), expected.contains(&v), "{v}");
            }
        }
        Ok(())
    }
}
