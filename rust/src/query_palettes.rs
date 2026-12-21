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

/// Membership tests can stop at the first hit. Equality, multiple names,
/// compound expressions and tile-dependent names still need the full set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Projection<'a> {
    Biomes,
    Full,
    Single { id: i8, name: &'a str },
}

impl<'a> Projection<'a> {
    pub fn for_query(query: &'a super::Query) -> Self {
        use super::{Expr, Op, Test};
        if !query.needs.palette {
            return Self::Biomes;
        }
        if let Expr::Test(_, Test::Names(_, Op::All | Op::Any | Op::None, names)) = &query.expr
            && let [name] = names.as_slice()
            && !legacy::tiles::needs_record(name)
            && let [first, rest @ ..] = legacy::variants(name)
            && rest.iter().all(|state| state >> 4 == first >> 4)
        {
            Self::Single {
                id: (first >> 4) as i8,
                name,
            }
        } else {
            Self::Full
        }
    }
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
    pub fn read(bytes: &[u8], projection: Projection<'_>) -> Option<Self> {
        let mut out = Self::default();
        if projection == Projection::Biomes {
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
                // Validate every section and the tile index above, even
                // if the requested block occurs in the first section.
                if let Projection::Single { id, .. } = projection
                    && memchr::memchr(id as u8, bytemuck::cast_slice(data.blocks)).is_none()
                {
                    continue;
                }
                palette.extend(&data, y, &edges, &tiles);
                if let Projection::Single { name, .. } = projection
                    && palette.contains_name(name)
                {
                    break;
                }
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

#[cfg(test)]
mod tests {
    use super::super::Query;
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn only_standalone_membership_queries_can_use_a_partial_palette() -> anyhow::Result<()> {
        for text in [
            "Palette contains stone",
            "Palette !contains granite",
            "Palette intersects stone",
        ] {
            let query = Query::parse(text)?;
            assert!(matches!(
                Projection::for_query(&query),
                Projection::Single { id: 1, .. }
            ));
        }
        for text in [
            "Palette = stone",
            "Palette != stone",
            "Palette contains \"stone,grass_block\"",
            "Palette contains redstone_torch",
            "Palette contains flower_pot",
            "Palette contains skull",
            "Palette contains stone AND Biome contains forest",
            "Palette contains granite OR Palette contains stone",
        ] {
            assert_eq!(
                Projection::for_query(&Query::parse(text)?),
                Projection::Full,
                "{text}"
            );
        }
        assert_eq!(
            Projection::for_query(&Query::parse("Biome contains forest")?),
            Projection::Biomes
        );
        Ok(())
    }

    #[test]
    fn early_match_checks_later_sections_and_skips_modded_ids() -> anyhow::Result<()> {
        let query = Query::parse("Palette contains stone")?;
        let search = Projection::for_query(&query);
        let section = |y: i8, id: i8, size: usize, high: i8| {
            nbt!({"Y":y,"Blocks":ByteArray::new(vec![id;size]),
                "Data":ByteArray::new(vec![0;2048]),"Add":ByteArray::new(vec![high;2048])})
        };
        let read = |sections: Vec<Value>| {
            let bytes =
                fastnbt::to_bytes(&nbt!({"Level":{"Sections":Value::List(sections)}})).unwrap();
            Palettes::read(&bytes, search)
        };
        let stone = section(0, 1, 4096, 0);
        let extra = section(2, 1, 4096, 0x11);
        assert!(read(vec![stone.clone(), section(1, 2, 4095, 0)]).is_none());
        assert!(
            !read(vec![extra.clone()])
                .unwrap()
                .numeric
                .unwrap()
                .contains_name("stone")
        );
        assert!(
            read(vec![extra, stone])
                .unwrap()
                .numeric
                .unwrap()
                .contains_name("stone")
        );
        Ok(())
    }
}
