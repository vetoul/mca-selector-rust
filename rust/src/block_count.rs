//! Count blocks without constructing the unrelated entity, lighting,
//! biome, tick and structure trees in every chunk.
use crate::{blocks, legacy};
use anyhow::{Result, ensure};
use fastnbt::{ByteArray, LongArray, Value};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct Chunk {
    #[serde(rename = "Level")]
    level: Option<Level>,
    #[serde(alias = "Sections")]
    sections: Option<Vec<Section>>,
}
#[derive(Deserialize)]
struct Level {
    #[serde(alias = "Sections")]
    sections: Option<Vec<Section>>,
}

#[derive(Deserialize)]
struct Section {
    #[serde(rename = "Y")]
    y: Option<i32>,
    block_states: Option<Storage>,
    #[serde(rename = "Palette")]
    palette: Option<Vec<Value>>,
    #[serde(rename = "BlockStates")]
    words: Option<LongArray>,
    #[serde(rename = "Blocks")]
    blocks: Option<ByteArray>,
    #[serde(rename = "Data")]
    data: Option<ByteArray>,
    #[serde(rename = "Add")]
    add: Option<ByteArray>,
}

#[derive(Deserialize)]
struct Storage {
    palette: Vec<Value>,
    data: Option<LongArray>,
}

pub(super) struct Counter<'a> {
    ids: &'a HashSet<String>,
    numeric: Option<Box<[bool; 4096]>>,
    count_pots: bool,
    hits: Vec<bool>,
}

impl<'a> Counter<'a> {
    pub(super) fn new(ids: &'a HashSet<String>) -> Self {
        Self {
            ids,
            numeric: None,
            count_pots: ids.iter().any(|n| legacy::pots::Plant::named(n).is_some()),
            hits: Vec::new(),
        }
    }

    pub(super) fn count(&mut self, bytes: &[u8]) -> Result<i64> {
        let root: Chunk = fastnbt::from_bytes(bytes)?;
        let sections = root.level.map_or(root.sections, |level| level.sections);
        let sections = sections.unwrap_or_default();
        let mut edges = legacy::PlantEdges::default();
        let mut locations = legacy::pots::Locations::default();
        for section in &sections {
            if let Some(ids) = &section.blocks
                && (self.count_pots || legacy::PlantEdges::may_cross(ids))
            {
                let data = legacy::Section::from_arrays(
                    ids,
                    section.data.as_deref(),
                    section.add.as_deref(),
                )?;
                if legacy::PlantEdges::may_cross(ids) {
                    edges.remember(section.y, &data)?;
                }
                if self.count_pots {
                    locations.remember(section.y, data)?;
                }
            }
        }
        let pots = locations.project(bytes)?;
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
                let selected = self.numeric.get_or_insert_with(|| {
                    let mut flags = Box::new([false; 4096]);
                    for key in self.ids.iter().flat_map(|s| legacy::variants(s)) {
                        flags[*key as usize] = true;
                    }
                    flags
                });
                if !pots.in_section(&ids)
                    && let Some(pairs) = data.local_pairs()
                {
                    for ([lo, hi], meta) in pairs {
                        count += i64::from(selected[usize::from(lo) * 16 + usize::from(meta & 15)]);
                        count += i64::from(selected[usize::from(hi) * 16 + usize::from(meta >> 4)]);
                    }
                    continue;
                }
                count += (0..4096)
                    .filter(|&i| {
                        let state = edges.resolve(&data, section.y, i, data.state(i));
                        if let Some(pot) = pots.at(state, section.y, i) {
                            return self
                                .ids
                                .iter()
                                .any(|wanted| legacy::pots::canonical(wanted) == pot.name);
                        }
                        selected.get(state as usize) == Some(&true)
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
                    .map(|state| blocks::name(state).is_some_and(|n| self.ids.contains(n))),
            );
            count += states.count(&self.hits)?;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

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
