//! Pre-flattening block IDs and metadata, plus numeric Java Edition biomes.
//! Mapping data is derived from MCA Selector 2.9 by scripts/legacy.py.
use crate::query::get;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{IntArray, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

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
    for row in rows {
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
    for &(name, ids) in RENAMED_BIOMES {
        out.biomes.entry(name).or_insert(ids[0]);
    }
    out
});

pub fn variants(id: &str) -> &'static [u16] {
    REGISTRY
        .blocks
        .get(id.strip_prefix("minecraft:").unwrap_or(id))
        .map_or(&[], Vec::as_slice)
}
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

pub fn biome_id(name: &str) -> Option<i32> {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    name.parse()
        .ok()
        .or_else(|| REGISTRY.biomes.get(name).copied())
}

pub fn palette_biome(name: &str, version: i64) -> Option<&str> {
    match name.parse() {
        Ok(id) => biome_name(id, version),
        Err(_) => Some(name),
    }
}

pub fn biome_name(id: i32, version: i64) -> Option<&'static str> {
    if version < 2838 {
        return REGISTRY.names.get(&id).copied();
    }
    // There is no named, modern vanilla equivalent for the invalid
    // sentinel or the unused deep warm ocean. Never write an invented key.
    if matches!(id, -1 | 47) {
        return None;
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
        134 => 6,       // swamp
        157 => 29,      // dark forest
        169 => 168,     // bamboo jungle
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
        Ok(Self { blocks, data, add })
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

const PLANT: u16 = 175 << 4;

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
            .is_some_and(|row| row.contains(&(175u8 as i8)))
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

pub fn palette(body: &Value) -> Result<Option<HashSet<u16>>> {
    let Some(Value::List(sections)) = get(body, "Sections") else {
        return Ok(None);
    };
    let edges = PlantEdges::read(sections)?;
    let mut seen = None;
    let mut has_palette = false;
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section")
        };
        if let Some(data) = Section::read(tags)? {
            let values = seen.get_or_insert_with(HashSet::new);
            let mut last = None;
            let y = section_y(tags);
            for i in 0..4096 {
                let next = edges.resolve(&data, y, i, data.state(i));
                if Some(next) != last {
                    values.insert(next);
                    last = Some(next);
                }
            }
        } else {
            has_palette |= tags.contains_key("Palette");
        }
    }
    ensure!(!has_palette || seen.is_none(), "mixed section layouts");
    Ok(seen)
}

pub fn biomes(grid: Option<&Value>) -> Result<Option<HashSet<i32>>> {
    Ok(match grid {
        None => None,
        Some(Value::ByteArray(ids)) if ids.len() == 256 => Some(
            ids.chunk_by(|a, b| a == b)
                .map(|run| i32::from(run[0] as u8))
                .collect(),
        ),
        // A custom 1.17 dimension can store more than 16 sections. A
        // membership query depends on the cells, not the dimension's base Y.
        Some(Value::IntArray(ids))
            if (64..=64 * 256).contains(&ids.len()) && ids.len().is_multiple_of(64) =>
        {
            // Large vertical runs commonly repeat the same biome ID.
            Some(ids.chunk_by(|a, b| a == b).map(|run| run[0]).collect())
        }
        _ => bail!("invalid numeric biome array"),
    })
}

fn heights(body: &Tags, average: bool) -> Result<Option<[i32; 256]>> {
    let Some(Value::List(sections)) = body.get("Sections") else {
        return Ok(None);
    };
    let mut out = [0; 256];
    let mut present = false;
    let mut levels: [Option<Section<'_>>; 16] = std::array::from_fn(|_| None);
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("invalid section")
        };
        let Some(data) = Section::read(tags)? else {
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
    let mut remaining = out.len();
    for (y, section) in levels.into_iter().enumerate().rev() {
        let Some(data) = section else { continue };
        for (col, top) in out.iter_mut().enumerate() {
            if *top != 0 {
                continue;
            }
            for row in (0..16).rev() {
                let id = data.state(row * 256 + col) >> 4;
                let empty = if average {
                    matches!(id, 0 | 166 | 217)
                } else {
                    *REGISTRY
                        .transparent
                        .get(id as usize)
                        .context("unknown light opacity for a modded block")?
                };
                if !empty {
                    *top = (y * 16 + row) as i32 + i32::from(!average);
                    remaining -= 1;
                    if remaining == 0 {
                        return Ok(Some(out));
                    }
                    break;
                }
            }
        }
    }
    Ok(present.then_some(out))
}
pub fn average(body: &Tags) -> Result<Option<i64>> {
    Ok(heights(body, true)?.map(|v| i64::from(v.iter().sum::<i32>()) / 256))
}
pub fn repair(body: &mut Tags) -> Result<Option<bool>> {
    let Some(values) = heights(body, false)? else {
        return Ok(None);
    };
    let map = Value::IntArray(IntArray::new(values.to_vec()));
    let changed = body.get("HeightMap") != Some(&map);
    if changed {
        body.insert("HeightMap".to_owned(), map);
    }
    Ok(Some(changed))
}
