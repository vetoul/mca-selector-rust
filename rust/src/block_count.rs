//! Count blocks using just the IDs, packed states and relevant block entities.
use crate::{block_sections, legacy};
use anyhow::{Result, ensure};
use std::collections::HashSet;

/// A single block ID with fixed metadata bits. For example, oak leaves
/// match all four decay flag combinations but only one wood species.
struct SingleId {
    id: u8,
    value: u8,
    mask: u8,
}

impl SingleId {
    fn compile(selected: &[u16; 256]) -> Option<Self> {
        let mut ids = selected.iter().enumerate().filter(|&(_, &bits)| bits != 0);
        let (id, &bits) = ids.next()?;
        if ids.next().is_some() {
            return None;
        }
        let first = bits.trailing_zeros() as u8;
        let mut varying = 0u8;
        for meta in 0..16 {
            if bits & (1 << meta) != 0 {
                varying |= first ^ meta;
            }
        }
        // Every selected state passes the fixed-bit test. Require the
        // reverse too: oak logs, for instance, exclude the all-bark axis.
        if bits.count_ones() != 1 << varying.count_ones() {
            return None;
        }
        // Repeat the value and mask for the even and odd nibbles.
        Some(Self {
            id: id as u8,
            value: first * 0x11,
            mask: (15 ^ varying) * 0x11,
        })
    }

    /// Called only for validated 4096-block sections with local 8-bit IDs.
    fn count(&self, section: &legacy::Section<'_>) -> i64 {
        let ids: &[u8] = bytemuck::cast_slice(section.blocks);
        if self.mask == 0 {
            return memchr::memchr_iter(self.id, ids).count() as i64;
        }
        if memchr::memchr(self.id, ids).is_none() {
            return 0;
        }
        // Keep the metadata in block order so the compiler can compare
        // 32 IDs at a time. Each byte accumulates at most 4096 / 32 hits.
        let mut hits = [0u8; 32];
        let batches = ids.as_chunks::<32>().0;
        let metadata = section.data.as_chunks::<16>().0;
        for (blocks, packed) in batches.iter().zip(metadata) {
            let mut diff = [0u8; 32];
            for (i, &pair) in packed.iter().enumerate() {
                let mismatch = (pair as u8 ^ self.value) & self.mask;
                diff[2 * i] = mismatch & 15;
                diff[2 * i + 1] = mismatch >> 4;
            }
            for i in 0..32 {
                hits[i] += u8::from(((blocks[i] ^ self.id) | diff[i]) == 0);
            }
        }
        hits.into_iter().map(i64::from).sum()
    }
}

struct Numeric {
    selected: [u16; 256],
    single: Option<SingleId>,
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
            single: SingleId::compile(&selected),
            selected,
            tall_plants,
            tiles,
        }
    }
}

pub(crate) struct Counter<'a> {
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
        let sections = block_sections::read(bytes)?.sections;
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
            if let Some(ids) = &section.blocks {
                ensure!(!section.has_palette(), "mixed numeric and palette section");
                let data = legacy::Section::from_arrays(
                    ids,
                    section.data.as_deref(),
                    section.add.as_deref(),
                )?;
                let rules = self.numeric.as_ref().expect("compiled numeric section");
                let selected = &rules.selected;
                if !tiles.in_section(ids)
                    && let Some(pairs) = data.local_pairs(rules.tall_plants)
                {
                    if let Some(single) = &rules.single {
                        count += single.count(&data);
                        continue;
                    }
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
            let Some(states) = section.states()? else {
                continue;
            };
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
    use fastnbt::{ByteArray, LongArray, nbt};

    #[test]
    fn single_id_requires_every_combination_of_the_varying_bits() {
        let mut selected = [0; 256];
        let mut compiled = 0;
        for mask in 0..=u16::MAX {
            selected[255] = mask;
            if let Some(rule) = SingleId::compile(&selected) {
                compiled += 1;
                assert_eq!(rule.id, 255);
                for meta in 0..16u8 {
                    let matches = ((meta * 0x11) ^ rule.value) & rule.mask == 0;
                    assert_eq!(matches, mask & (1 << meta) != 0, "{mask:04x} {meta}");
                }
            }
        }
        // Each of four bits may be fixed to zero, fixed to one or ignored.
        assert_eq!(compiled, 3usize.pow(4));
        selected[0] = 1;
        assert!(SingleId::compile(&selected).is_none());
    }

    #[test]
    fn single_id_counts_every_lane_and_both_metadata_nibbles() -> Result<()> {
        let mut selected = [0; 256];
        let mut ids = [0xfeu8 as i8; 4096];
        let mut meta = [0x99u8 as i8; 2048];
        let mut count = |ids: &[i8], meta: &[i8], mask| -> Result<i64> {
            selected[254] = mask;
            let section = legacy::Section::from_arrays(ids, Some(meta), None)?;
            Ok(SingleId::compile(&selected).unwrap().count(&section))
        };
        assert_eq!(count(&ids, &meta, 1 << 9)?, 4096);
        assert_eq!(count(&ids, &meta, u16::MAX)?, 4096);
        for (i, id) in ids.iter_mut().enumerate() {
            if i % 7 == 0 {
                *id = 2;
            }
            legacy::put_nibble(&mut meta, i, ((i + i / 32) % 16) as u16);
        }
        let section = legacy::Section::from_arrays(&ids, Some(&meta), None)?;
        for mask in [1, 0x1111, 0xaaaa, 0x8000, 0x00ff, 0xffff] {
            let expected = (0..4096)
                .filter(|&i| {
                    let state = section.state(i);
                    state >> 4 == 254 && mask & (1 << (state & 15)) != 0
                })
                .count();
            assert_eq!(count(&ids, &meta, mask)?, expected as i64);
        }
        Ok(())
    }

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
