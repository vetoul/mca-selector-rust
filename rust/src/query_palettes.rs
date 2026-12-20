//! Projection for Palette and Biome filters. Keep the original palette
//! entries for the same name and alias rules as script-backed filters.
//! Terrain indices, light arrays and block entities are irrelevant here.
use fastnbt::Value;
use serde::{Deserialize, de::IgnoredAny};

#[derive(Deserialize)]
struct Chunk<P> {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
    #[serde(rename = "Biomes")]
    grid: Option<Value>,
    #[serde(alias = "Sections")]
    sections: Option<Vec<Section<P>>>,
}

#[derive(Deserialize)]
struct Section<P> {
    #[serde(rename = "Blocks")]
    numeric: Option<IgnoredAny>,
    #[serde(rename = "Palette")]
    classic: Option<P>,
    block_states: Option<Storage<P>>,
    biomes: Option<Storage<Vec<Value>>>,
}

#[derive(Deserialize)]
struct Storage<P> {
    palette: Option<P>,
}

#[derive(Default)]
pub(super) struct Palettes {
    pub version: i64,
    pub grid: Option<Value>,
    pub blocks: Vec<Value>,
    pub biomes: Vec<Value>,
}

impl Palettes {
    /// Numeric block sections need their ID and metadata arrays. Return
    /// None to let the normal legacy decoder check those together.
    pub fn read(bytes: &[u8], blocks: bool) -> Option<Self> {
        if blocks {
            Self::collect::<Vec<Value>>(
                fastnbt::from_bytes(bytes).ok()?,
                true,
                std::convert::identity,
            )
        } else {
            Self::collect(fastnbt::from_bytes(bytes).ok()?, false, |_: IgnoredAny| {
                Vec::new()
            })
        }
    }
    fn collect<P>(
        chunk: Chunk<P>,
        blocks: bool,
        entries: impl Fn(P) -> Vec<Value>,
    ) -> Option<Self> {
        let mut out = Self {
            version: chunk.version.unwrap_or_default().into(),
            ..Default::default()
        };
        let body = match chunk.level {
            Some(body) => *body,
            None => chunk,
        };
        out.grid = body.grid;
        for section in body.sections.unwrap_or_default() {
            if blocks && section.numeric.is_some() {
                return None;
            }
            if let Some(palette) = section
                .block_states
                .and_then(|s| s.palette)
                .or(section.classic)
            {
                out.blocks.extend(entries(palette));
            }
            if let Some(palette) = section.biomes.and_then(|s| s.palette) {
                out.biomes.extend(palette);
            }
        }
        Some(out)
    }
}
