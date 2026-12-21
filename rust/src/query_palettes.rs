//! Read only the sections needed by a palette or biome filter. Numeric
//! worlds need ID and metadata arrays, but never light or entity trees.
use crate::legacy;
use fastnbt::{ByteArray, Value};
use serde::{Deserialize, de::IgnoredAny};

#[derive(Deserialize)]
struct Chunk<S> {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
    #[serde(rename = "Biomes")]
    grid: Option<Value>,
    #[serde(alias = "Sections")]
    sections: Option<Vec<S>>,
}

#[derive(Deserialize)]
struct BiomeSection {
    biomes: Option<Storage>,
}

#[derive(Deserialize)]
struct Section {
    #[serde(rename = "Y")]
    y: Option<i32>,
    #[serde(rename = "Blocks")]
    ids: Option<ByteArray>,
    #[serde(rename = "Data")]
    metadata: Option<ByteArray>,
    #[serde(rename = "Add")]
    add: Option<ByteArray>,
    #[serde(rename = "BlockStates")]
    words: Option<IgnoredAny>,
    #[serde(rename = "Palette")]
    classic: Option<Vec<Value>>,
    block_states: Option<Storage>,
    biomes: Option<Storage>,
}

#[derive(Deserialize)]
struct Storage {
    palette: Option<Vec<Value>>,
}

#[derive(Default)]
pub(super) struct Palettes {
    pub version: i64,
    pub grid: Option<Value>,
    pub blocks: Vec<Value>,
    pub biomes: Vec<Value>,
    pub numeric: Option<legacy::Palette>,
}

impl Palettes {
    // An unsupported or malformed projection falls back to the full
    // decoder so invalid arrays still report the original chunk error.
    pub fn read(bytes: &[u8], blocks: bool) -> Option<Self> {
        let mut out = Self::default();
        if !blocks {
            for section in out.sections::<BiomeSection>(bytes)? {
                out.add_biomes(section.biomes);
            }
            return Some(out);
        }

        let sections = out.sections::<Section>(bytes)?;
        let mut numeric = Vec::new();
        let mut edges = legacy::PlantEdges::default();
        let mut locations = legacy::tiles::Locations::default();
        let mut named = false;
        for section in &sections {
            named |= section.classic.is_some() || section.block_states.is_some();
            if let Some(ids) = &section.ids {
                if section.words.is_some() {
                    return None;
                }
                let data = legacy::Section::from_arrays(
                    ids,
                    section.metadata.as_deref(),
                    section.add.as_deref(),
                )
                .ok()?;
                if legacy::PlantEdges::may_cross(ids) {
                    edges.remember(section.y, &data).ok()?;
                }
                locations.remember(section.y, data).ok()?;
                numeric.push((section.y, data));
            }
        }
        if !numeric.is_empty() {
            if named {
                return None;
            }
            let mut palette = legacy::Palette::default();
            let tiles = locations.project(bytes).ok()?;
            for (y, data) in numeric {
                palette.extend(&data, y, &edges, &tiles);
            }
            out.numeric = Some(palette);
        }
        for section in sections {
            if let Some(palette) = section
                .block_states
                .and_then(|s| s.palette)
                .or(section.classic)
            {
                out.blocks.extend(palette);
            }
            out.add_biomes(section.biomes);
        }
        Some(out)
    }

    fn sections<S: serde::de::DeserializeOwned>(&mut self, bytes: &[u8]) -> Option<Vec<S>> {
        let chunk: Chunk<S> = fastnbt::from_bytes(bytes).ok()?;
        self.version = chunk.version.unwrap_or_default().into();
        let body = match chunk.level {
            Some(body) => *body,
            None => chunk,
        };
        self.grid = body.grid;
        Some(body.sections.unwrap_or_default())
    }

    fn add_biomes(&mut self, storage: Option<Storage>) {
        if let Some(palette) = storage.and_then(|s| s.palette) {
            self.biomes.extend(palette);
        }
    }
}
