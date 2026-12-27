//! Count blocks without constructing the unrelated entity, lighting,
//! biome, tick and structure trees in every chunk.
use crate::nbt_wire::ByteArrayRef;
use crate::{blocks, legacy, palette_name::Name};
use anyhow::{Result, ensure};
use fastnbt::LongArray;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(borrow, rename = "Level")]
    level: Option<Level<'a>>,
    #[serde(borrow, alias = "Sections")]
    sections: Option<Vec<Section<'a>>>,
}
#[derive(Deserialize)]
struct Level<'a> {
    #[serde(borrow, alias = "Sections")]
    sections: Option<Vec<Section<'a>>>,
}

#[derive(Deserialize)]
struct Section<'a> {
    #[serde(rename = "Y")]
    y: Option<i32>,
    #[serde(borrow)]
    block_states: Option<Storage<'a>>,
    #[serde(borrow, rename = "Palette")]
    palette: Option<Vec<Name<'a>>>,
    #[serde(rename = "BlockStates")]
    words: Option<LongArray>,
    #[serde(borrow, rename = "Blocks")]
    blocks: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Data")]
    data: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Add")]
    add: Option<ByteArrayRef<'a>>,
}

#[derive(Deserialize)]
struct Storage<'a> {
    #[serde(borrow)]
    palette: Vec<Name<'a>>,
    data: Option<LongArray>,
}

struct Numeric {
    selected: [u16; 256],
    tall_plants: bool,
    tiles: bool,
}

impl Numeric {
    fn new(ids: &HashSet<String>) -> Self {
        let mut selected = [0; 256];
        let mut tall_plants = false;
        for &state in ids.iter().flat_map(|s| legacy::variants(s)) {
            selected[usize::from(state >> 4)] |= 1 << (state & 15);
            tall_plants |= legacy::plant_base(state);
        }
        let tiles = ids.iter().any(|n| legacy::tiles::needs_record(n));
        Self {
            selected,
            tall_plants,
            tiles,
        }
    }
}

pub(super) struct Counter<'a> {
    ids: &'a HashSet<String>,
    numeric: Option<Box<Numeric>>,
    hits: Vec<bool>,
}

impl<'a> Counter<'a> {
    pub(super) fn new(ids: &'a HashSet<String>) -> Self {
        Self {
            ids,
            numeric: None,
            hits: Vec::new(),
        }
    }

    pub(super) fn count(&mut self, bytes: &[u8]) -> Result<i64> {
        let root: Chunk = fastnbt::from_bytes(bytes)?;
        let sections = root.level.map_or(root.sections, |level| level.sections);
        let sections = sections.unwrap_or_default();
        // A normal block count never needs a neighbor lookup. Even when
        // the chunk contains a tall plant or block entity, its own ID cannot
        // match an unrelated filter.
        let mut edges = legacy::PlantEdges::default();
        let mut locations = legacy::tiles::Locations::default();
        if sections.iter().any(|s| s.blocks.is_some()) {
            let rules = self
                .numeric
                .get_or_insert_with(|| Box::new(Numeric::new(self.ids)));
            if rules.tall_plants || rules.tiles {
                for section in &sections {
                    let Some(ids) = &section.blocks else { continue };
                    let data = legacy::Section::from_arrays(
                        ids,
                        section.data.as_deref(),
                        section.add.as_deref(),
                    )?;
                    if rules.tall_plants && legacy::PlantEdges::may_cross(ids) {
                        edges.remember(section.y, &data)?;
                    }
                    if rules.tiles {
                        locations.remember(section.y, data)?;
                    }
                }
            }
        }
        let tiles = locations.project(bytes)?;
        let mut count = 0;
        for section in sections {
            if let Some(ids) = section.blocks {
                ensure!(
                    section.block_states.is_none()
                        && section.palette.is_none()
                        && section.words.is_none(),
                    "mixed numeric and palette section"
                );
                let data = legacy::Section::from_arrays(
                    &ids,
                    section.data.as_deref(),
                    section.add.as_deref(),
                )?;
                let rules = self.numeric.as_ref().expect("compiled numeric section");
                let selected = &rules.selected;
                if !tiles.in_section(&ids)
                    && let Some(pairs) = data.local_pairs(rules.tall_plants)
                {
                    for ([lo, hi], meta) in pairs {
                        count += i64::from((selected[usize::from(lo)] >> (meta & 15)) & 1);
                        count += i64::from((selected[usize::from(hi)] >> (meta >> 4)) & 1);
                    }
                    continue;
                }
                count += (0..4096)
                    .filter(|&i| {
                        let state = edges.resolve(&data, section.y, i, data.state(i));
                        if let Some(record) = tiles.at(state, section.y, i) {
                            return self
                                .ids
                                .iter()
                                .any(|wanted| legacy::tiles::matches(record.name(), wanted));
                        }
                        selected
                            .get(usize::from(state >> 4))
                            .is_some_and(|bits| bits & (1 << (state & 15)) != 0)
                    })
                    .count() as i64;
                continue;
            }
            let storage = match (section.block_states, section.palette, section.words) {
                (Some(s), ..) => s,
                (None, Some(palette), data) => Storage { palette, data },
                (None, None, None) => continue,
                _ => anyhow::bail!("missing block palette"),
            };
            let states = blocks::States::from_arrays(&storage.palette, storage.data.as_deref())?;
            self.hits.clear();
            self.hits.extend(
                states
                    .palette
                    .iter()
                    .map(|state| self.ids.contains(state.as_str())),
            );
            count += states.count(&self.hits)?;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, nbt};

    #[test]
    fn counts_both_nibbles_and_rejects_invalid_last_index() -> Result<()> {
        let ids = HashSet::from(["minecraft:stone".into()]);
        let mut counter = Counter::new(&ids);
        let chunk = |words: Vec<i64>| {
            fastnbt::to_bytes(&nbt!({
                "sections":[{"block_states":{
                    "palette":[{"Name":"minecraft:stone"},{"Name":"minecraft:dirt"},{"Name":"minecraft:stone","Properties":{"kind":"test"}}],
                    "data":LongArray::new(words)
                }}]
            }))
        };
        let mut words = vec![0x1111_1111_1111_1111i64; 256];
        for (i, word) in words.iter_mut().enumerate() {
            *word ^= if i % 2 == 0 { 0x13 } else { 0x10 };
        }
        assert_eq!(counter.count(&chunk(words.clone())?)?, 384);
        words[255] |= 3 << 60;
        assert!(counter.count(&chunk(words)?).is_err());
        Ok(())
    }

    #[test]
    fn resolve_only_the_neighbors_needed_by_mixed_numeric_filters() -> Result<()> {
        let mut ids = vec![1i8; 4096];
        let mut metadata = vec![0i8; 2048];
        ids[..4].copy_from_slice(&[175u8 as i8, 140u8 as i8, 1, 1]);
        ids[256] = 175u8 as i8;
        metadata[0] = 0x11; // lilac and stale poppy
        metadata[1] = 0x10; // stone and granite
        metadata[128] = 8; // lilac top
        let chunk = nbt!({"Level":{"xPos":0,"zPos":0,
            "Sections":[{"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(metadata)}],
            "TileEntities":[{"id":"FlowerPot","x":1,"y":16,"z":0,"Item":6,"Data":1}]
        }});
        let data = fastnbt::to_bytes(&chunk)?;
        for (names, expected) in [
            ("stone", 4092),
            ("granite", 1),
            ("potted_poppy", 0),
            ("lilac", 2),
            ("potted_spruce_sapling,stone", 4093),
            ("lilac,stone,granite", 4095),
            ("stone,granite,potted_spruce_sapling,lilac", 4096),
        ] {
            let names = names.split(',').map(|s| format!("minecraft:{s}")).collect();
            assert_eq!(Counter::new(&names).count(&data)?, expected, "{names:?}");
        }
        Ok(())
    }

    #[test]
    fn reuses_counter_across_level_root_and_numeric_sections() -> Result<()> {
        let ids = HashSet::from(["minecraft:stone".into()]);
        let mut counter = Counter::new(&ids);
        let mut high = vec![0i8; 2048];
        high[0] = 1;
        let old = nbt!({"Level":{"Sections":[{"Blocks":ByteArray::new(vec![1;4096]), "Data":ByteArray::new(vec![0;2048]),"Add":ByteArray::new(high)}]}});
        let modern = nbt!({"sections":[{"block_states":{"palette":["minecraft:stone"]}},{"block_states":{"palette":["minecraft:dirt"]}},{"Y":1i8}]});
        let classic = nbt!({"Level":{"Sections":[{"Palette":[{"id":"minecraft:stone"},{"Name":"minecraft:air"}],"BlockStates":LongArray::new(vec![0x11;256])}]}});
        for (data, n) in [
            (&old, 4095),
            (&modern, 4096),
            (&classic, 3584),
            (&old, 4095),
        ] {
            assert_eq!(counter.count(&fastnbt::to_bytes(data)?)?, n);
        }
        for bad in [
            nbt!({"sections":[{"block_states":{"palette":["minecraft:stone","minecraft:air"]}}]}),
            nbt!({"sections":[{"Palette":[],"Blocks":[B;1]}]}),
            nbt!({"Level":{"Sections":[{"Blocks":ByteArray::new(vec![1;4096]),"Data":[B;1]}]}}),
        ] {
            assert!(counter.count(&fastnbt::to_bytes(&bad)?).is_err());
        }
        Ok(())
    }
}
