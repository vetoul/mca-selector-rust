//! Read only the sections needed by a palette or biome filter. Numeric
//! worlds need ID and metadata arrays, but never light or entity trees.
use crate::nbt_wire::ByteArrayRef;
use crate::{
    entity_lists::{EntityLists, identifiers},
    legacy,
    palette_name::Name,
};
use fastnbt::Value;
use serde::{Deserialize, de::IgnoredAny};

#[derive(Deserialize)]
struct Chunk<'a, S, E, L> {
    #[serde(borrow)]
    status: Option<Name<'a>>,
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
    #[serde(rename = "Biomes")]
    grid: Option<Value>,
    #[serde(alias = "Sections")]
    sections: Option<Vec<S>>,
    #[serde(rename = "Entities")]
    entities: Option<E>,
    #[serde(rename = "entities")]
    proto: Option<L>,
    #[serde(rename = "block_entities", alias = "TileEntities")]
    blocks: Option<L>,
}

#[derive(Deserialize)]
struct BiomeSection<'a> {
    #[serde(borrow)]
    biomes: Option<Storage<'a>>,
    #[serde(borrow)]
    noise_biomes: Option<Storage<'a>>,
}

#[derive(Deserialize)]
struct Section<'a> {
    #[serde(rename = "Y")]
    y: Option<i32>,
    #[serde(borrow, rename = "Blocks")]
    ids: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Data")]
    metadata: Option<ByteArrayRef<'a>>,
    #[serde(borrow, rename = "Add")]
    add: Option<ByteArrayRef<'a>>,
    #[serde(rename = "BlockStates")]
    words: Option<IgnoredAny>,
    #[serde(borrow, rename = "Palette")]
    classic: Option<Vec<Name<'a>>>,
    #[serde(borrow)]
    block_states: Option<Storage<'a>>,
    #[serde(borrow)]
    biomes: Option<Storage<'a>>,
    #[serde(borrow)]
    noise_biomes: Option<Storage<'a>>,
}

#[derive(Deserialize)]
struct Storage<'a> {
    #[serde(borrow)]
    palette: Option<Vec<Name<'a>>>,
}

/// Only the block predicates determine how much of a numeric palette to read.
/// Biomes and entity lists can still be requested alongside block searches.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Projection {
    blocks: Option<Blocks>,
    pub(super) biomes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Blocks {
    All,
    Selected(legacy::Membership),
}

impl Projection {
    pub(super) fn needs_blocks(&self) -> bool {
        self.blocks.is_some()
    }

    pub(super) fn require_blocks(&mut self, op: super::Op, names: &[String]) {
        use super::Op;
        // Collect every predicate, including separate OR branches. Once
        // full coverage is needed, later tests cannot narrow the search.
        let blocks = self
            .blocks
            .get_or_insert(Blocks::Selected(Default::default()));
        if let Blocks::Selected(wanted) = blocks
            && (!matches!(op, Op::All | Op::Any | Op::None)
                || !names.iter().all(|name| wanted.add(name)))
        {
            *blocks = Blocks::All;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lists {
    Skip,
    Counts,
    Names,
}

pub(super) enum Grid<'a> {
    Borrowed(legacy::BiomeGrid<'a>),
    Decoded(Value),
}

impl Grid<'_> {
    pub(super) fn view(&self) -> anyhow::Result<legacy::BiomeGrid<'_>> {
        match self {
            Self::Borrowed(grid) => Ok(*grid),
            Self::Decoded(value) => legacy::BiomeGrid::read(value),
        }
    }
}

#[derive(Default)]
pub(super) struct Palettes<'a> {
    pub version: i64,
    pending: bool,
    pub grid: Option<Grid<'a>>,
    pub lists: Option<EntityLists>,
    pub blocks: Vec<Name<'a>>,
    pub biomes: Vec<Name<'a>>,
    pub numeric: Option<legacy::Palette>,
}

impl<'a> Palettes<'a> {
    // An unsupported or malformed projection falls back to the full
    // decoder so invalid arrays still report the original chunk error.
    pub fn read(bytes: &'a [u8], projection: Projection, lists: Lists) -> Option<Self> {
        use crate::nbt_wire::SectionNames;
        let names = lists == Lists::Names;
        // Even exact block filters compare sets of stored names. The limit
        // on numeric probes only applies to the fallback for older chunks.
        let raw = if projection.needs_blocks() {
            SectionNames::membership(bytes, names, projection.biomes)
        } else if projection.biomes {
            SectionNames::biomes(bytes, names)
        } else {
            return None;
        };
        if let Some(raw) = raw {
            // The wire reader can decode both layouts. Defer conflicting
            // storage to the checked reader for a chunk and section path.
            if raw.grid.is_some() && raw.has_section_biomes {
                return None;
            }
            return Some(Self {
                version: raw.version,
                blocks: raw.blocks,
                biomes: raw.biomes,
                grid: raw.grid.map(Grid::Borrowed),
                lists: (lists != Lists::Skip).then_some(raw.lists),
                ..Self::default()
            });
        }
        Self::decode_palettes(bytes, projection, lists)
    }

    fn decode_palettes(bytes: &'a [u8], projection: Projection, lists: Lists) -> Option<Self> {
        let mut out = Self::default();
        if !projection.needs_blocks() {
            for section in out.sections::<BiomeSection>(bytes, lists)? {
                out.add_biomes(section.biomes, section.noise_biomes)?;
            }
            return Some(out);
        }

        let sections = out.sections::<Section>(bytes, lists)?;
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
                if let Some(Blocks::Selected(wanted)) = &projection.blocks {
                    if palette.find_states(&data, y, &edges, &tiles, wanted) {
                        break;
                    }
                } else {
                    palette.extend(&data, y, &edges, &tiles);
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
            if projection.biomes {
                out.add_biomes(section.biomes, section.noise_biomes)?;
            }
        }
        Some(out)
    }

    fn sections<S: Deserialize<'a>>(&mut self, bytes: &'a [u8], lists: Lists) -> Option<Vec<S>> {
        // Skip entire lists for a pure palette query. For a count only,
        // IgnoredAny is zero-sized, including on chunks with many entities.
        match lists {
            Lists::Skip => self.decode(bytes, |_: Option<IgnoredAny>, _: Option<IgnoredAny>, _| {
                None
            }),
            Lists::Counts => self.decode(bytes, |e, b, p| {
                Some(EntityLists::from_parts(e, b, p, |_: Vec<IgnoredAny>| {
                    Default::default()
                }))
            }),
            Lists::Names => self.decode(bytes, |e, b, p| {
                Some(EntityLists::from_parts(e, b, p, identifiers))
            }),
        }
    }

    fn decode<S: Deserialize<'a>, E: Deserialize<'a>, L: Deserialize<'a>>(
        &mut self,
        bytes: &'a [u8],
        collect: impl FnOnce(Option<E>, Option<L>, Option<L>) -> Option<EntityLists>,
    ) -> Option<Vec<S>> {
        let mut chunk: Chunk<'a, S, E, L> = fastnbt::from_bytes(bytes).ok()?;
        let proto = chunk.proto.take();
        self.version = chunk.version.unwrap_or_default().into();
        let body = match chunk.level {
            // Never drop root data before checking for conflicting biomes.
            Some(_) if chunk.grid.is_some() || chunk.sections.is_some() => return None,
            Some(body) => *body,
            None => chunk,
        };
        self.pending =
            crate::chunk_status::pending(self.version, body.status.as_ref().map(Name::as_str));
        // Empty legacy columns require the exact Level.Status and Sections
        // tags. Decode that rare layout in full without expanding this projection.
        if matches!(&body.grid, Some(Value::IntArray(ids)) if ids.is_empty()) {
            return None;
        }
        self.grid = body.grid.map(Grid::Decoded);
        self.lists =
            collect(body.entities, body.blocks, proto).map(|lists| lists.for_terrain(self.version));
        Some(body.sections.unwrap_or_default())
    }

    fn add_biomes(&mut self, full: Option<Storage<'a>>, noise: Option<Storage<'a>>) -> Option<()> {
        let storage = if self.pending { noise.or(full) } else { full };
        if self.grid.is_some() && storage.is_some() {
            // Fall back to the full reader for a diagnostic with the section path.
            return None;
        }
        if let Some(palette) = storage.and_then(|s| s.palette) {
            self.biomes.extend(palette);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Query;
    use super::*;
    use fastnbt::{ByteArray, nbt};

    const BIOMES: Projection = Projection {
        blocks: None,
        biomes: true,
    };
    const BLOCKS: Projection = Projection {
        blocks: Some(Blocks::All),
        biomes: false,
    };
    const BOTH: Projection = Projection {
        biomes: true,
        ..BLOCKS
    };

    #[test]
    fn both_readers_defer_conflicting_storage_even_without_palette_entries() -> anyhow::Result<()> {
        for row in [nbt!({"biomes":{}}), nbt!({"noise_biomes":{}})] {
            let data = fastnbt::to_bytes(&nbt!({
                "Biomes":fastnbt::IntArray::new(vec![1;1024]),
                "sections":[row],"DataVersion":5141, "status":"minecraft:noise_biomes"
            }))?;
            let raw = crate::nbt_wire::SectionNames::both(&data, false).unwrap();
            assert!(raw.grid.is_some() && raw.has_section_biomes && raw.biomes.is_empty());
            for projection in [BIOMES, BOTH] {
                assert!(Palettes::read(&data, projection, Lists::Skip).is_none());
                assert!(Palettes::decode_palettes(&data, projection, Lists::Skip).is_none());
            }
            assert!(Palettes::read(&data, BLOCKS, Lists::Skip).is_some());
        }
        Ok(())
    }

    #[test]
    fn combined_projection_matches_serde_regardless_of_storage_order() -> anyhow::Result<()> {
        use crate::nbt_wire::SectionNames;
        let ordinary = nbt!({"palette":["minecraft:forest","minecraft:river"]});
        let pending = nbt!({"palette":["minecraft:plains","pack:🌳"]});
        let a = nbt!({"biomes":ordinary.clone(),"noise_biomes":pending.clone(),
            "block_states":{"palette":[{"id":"minecraft:hay_block"}]}});
        let b = nbt!({"biomes":ordinary,"Palette":[{"Name":"minecraft:stone"}]});
        let c = nbt!({"noise_biomes":pending});
        for (version, status) in [
            (2586, "full"),
            (2837, "full"),
            (3465, "minecraft:full"),
            (5115, "noise_biomes"),
            (5141, "noise_biomes"),
        ] {
            for _ in 0..16 {
                let body = nbt!({"sections":[a.clone(),b.clone(),c.clone(),a.clone()],
                    "status":status,"block_entities":[{},{}],"Entities":[{"id":"pig"},{"id":"pig"}]});
                let data = if version <= 2837 {
                    fastnbt::to_bytes(&nbt!({"Level":body,"DataVersion":version,"entities":[{}]}))?
                } else {
                    let Value::Compound(mut body) = body else {
                        unreachable!()
                    };
                    body.insert("DataVersion".into(), Value::Int(version));
                    fastnbt::to_bytes(&body)?
                };
                for lists in [Lists::Counts, Lists::Names] {
                    assert!(SectionNames::both(&data, lists == Lists::Names).is_some());
                    for projection in [BIOMES, BOTH] {
                        let actual = Palettes::read(&data, projection, lists).unwrap();
                        let expected = Palettes::decode_palettes(&data, projection, lists).unwrap();
                        assert_eq!(actual.version, expected.version);
                        assert!(
                            actual
                                .biomes
                                .iter()
                                .map(Name::as_str)
                                .eq(expected.biomes.iter().map(Name::as_str))
                        );
                        assert!(
                            actual
                                .blocks
                                .iter()
                                .map(Name::as_str)
                                .eq(expected.blocks.iter().map(Name::as_str))
                        );
                        let (a, b) = (actual.lists.unwrap(), expected.lists.unwrap());
                        assert_eq!(a.names, b.names);
                        assert_eq!(
                            a.names.contains("pig"),
                            lists == Lists::Names && version == 2586
                        );
                        assert_eq!(
                            (a.entities, a.blocks, a.proto),
                            (b.entities, b.blocks, b.proto)
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn exact_and_long_filters_visit_each_consecutive_named_palette_once() -> anyhow::Result<()> {
        use super::super::{Op, palette_filter::PaletteSet};

        let wanted =
            ["stone", "dirt", "sand", "clay", "gravel"].map(|name| format!("minecraft:{name}"));
        let base = nbt!({"block_states":{"palette":wanted.clone()},
            "biomes":{"palette":["minecraft:plains"]}});
        for changed in [false, true] {
            let mut sections = vec![base.clone(); 24];
            if changed {
                sections[23] = nbt!({"block_states":{"palette":["minecraft:gold_block"]},
                    "biomes":{"palette":["minecraft:forest"]}});
            }
            let bytes = fastnbt::to_bytes(&nbt!({"DataVersion":5141,"sections":sections}))?;
            for plan in [BLOCKS, BOTH] {
                let actual = Palettes::read(&bytes, plan, Lists::Skip).unwrap();
                assert_eq!(actual.blocks.len(), wanted.len() + usize::from(changed));
                assert_eq!(actual.biomes.len(), if plan.biomes { 24 } else { 0 });
                for (op, expected) in [(Op::Eq, !changed), (Op::Ne, changed), (Op::All, true)] {
                    let filter = PaletteSet::identifiers(op, &wanted);
                    assert_eq!(
                        filter.matches(op, actual.blocks.iter().map(Name::as_str)),
                        expected
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn partial_palettes_require_bounded_membership_tests() -> anyhow::Result<()> {
        for text in [
            "Palette contains stone",
            "Palette !contains granite",
            "Palette intersects stone",
            "Palette !intersects stone",
            "!(Palette intersects granite)",
            "!(Palette !intersects stone)",
            "Palette contains stone AND #TileEntities > 0",
            "Palette intersects redstone_torch",
            "Palette intersects \"stone,grass_block\"",
            "Palette contains granite OR Palette contains stone",
            "!(Palette !intersects granite AND Palette contains stone)",
            "Palette contains granite AND !(Palette contains dirt OR Palette contains stone)",
            "xPos < 4 OR !(Palette contains granite AND Entities contains pig)",
        ] {
            for query in [
                text.to_owned(),
                format!("({text}) AND Biome contains forest"),
                format!("Biome contains plains OR !({text})"),
            ] {
                let plan = Query::parse(&query)?.needs.palettes;
                assert!(matches!(plan.blocks, Some(Blocks::Selected(_))), "{query}");
                assert_eq!(plan.biomes, query.contains("Biome"), "{query}");
            }
        }
        for text in [
            "Palette = stone",
            "Palette != stone",
            "Palette contains flower_pot",
            "Palette contains skull",
            "Palette = dirt OR Palette contains stone",
            "Palette contains granite AND Palette = dirt",
            "Palette contains \"stone,granite,dirt,gold_block,iron_ore\"",
            "Palette contains stone AND Palette contains skull",
        ] {
            assert_eq!(Query::parse(text)?.needs.palettes, BLOCKS, "{text}");
            let mixed = format!("({text}) AND Biome contains forest");
            assert_eq!(Query::parse(&mixed)?.needs.palettes, BOTH, "{mixed}");
        }
        assert_eq!(
            Query::parse("Biome contains forest")?.needs.palettes,
            BIOMES
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires the MCWorldLib copy at MCA_SELECTOR_ENTITY_FIXTURE"]
    fn compare_named_block_projection() -> anyhow::Result<()> {
        use super::super::{get, list, short};
        use crate::{nbt_wire::SectionNames, region::Reader, world::World};
        use std::collections::HashSet;

        let path = std::env::var_os("MCA_SELECTOR_ENTITY_FIXTURE").unwrap();
        let world = World::open(path.as_ref())?;
        let (mut buf, mut nbt) = (Vec::new(), Vec::new());
        let (mut checked, mut hits) = (0, 0);
        for (&pos, mask) in &world.regions {
            let mut file = Reader::open(&world.layers.region, pos)?;
            for slot in mask.indices() {
                file.decode(slot, &mut buf, &mut nbt)?;
                let full: Value = fastnbt::from_bytes(&nbt)?;
                let body = get(&full, "Level").unwrap_or(&full);
                let sections = list(get(body, "sections").or_else(|| get(body, "Sections")));
                let expected = sections.iter().flat_map(|section| {
                    let palette = get(section, "block_states")
                        .and_then(|s| get(s, "palette"))
                        .or_else(|| get(section, "Palette"));
                    list(palette).iter().filter_map(crate::blocks::name)
                });
                let actual = Palettes::read(&nbt, BLOCKS, Lists::Counts)
                    .expect("sample contains only named sections");
                // Check order and repeats against the complete reader, then
                // compare the names a filter sees, independent of duplicates.
                let raw = SectionNames::blocks(&nbt, false);
                let ordered = raw.as_ref().map_or(&actual.blocks, |raw| &raw.blocks);
                assert!(
                    ordered.iter().map(Name::as_str).eq(expected.clone()),
                    "{pos:?} {slot}"
                );
                assert_eq!(
                    actual
                        .blocks
                        .iter()
                        .map(Name::as_str)
                        .collect::<HashSet<_>>(),
                    expected.collect::<HashSet<_>>(),
                    "{pos:?} {slot}"
                );
                let lists = actual.lists.unwrap();
                let reference =
                    EntityLists::decode(&nbt, true, crate::entity_lists::Layer::Terrain)?;
                for counts in [&lists, &EntityLists::terrain(&nbt, false)?] {
                    assert_eq!(counts.entities, reference.entities);
                    assert_eq!(counts.accepts_sidecar(), reference.accepts_sidecar());
                    assert_eq!(counts.blocks, reference.blocks);
                    assert_eq!(counts.proto, reference.proto);
                }
                if lists.blocks > 0
                    && actual
                        .blocks
                        .iter()
                        .any(|name| short(name.as_str()) == "stone")
                {
                    hits += 1;
                }
                checked += 1;
            }
        }
        assert_eq!((checked, hits), (1967, 81));
        Ok(())
    }

    #[test]
    #[ignore = "requires the MCWorldLib copy at MCA_SELECTOR_ENTITY_FIXTURE"]
    fn measure_numeric_biome_searches() -> anyhow::Result<()> {
        use crate::{region::Reader, world::World};
        use std::{hint::black_box, time::Instant};

        let path = std::env::var_os("MCA_SELECTOR_ENTITY_FIXTURE").unwrap();
        let world = World::open(path.as_ref())?;
        assert_eq!(world.count, 1967);
        let mut grids = Vec::new();
        let (mut buf, mut nbt) = (Vec::new(), Vec::new());
        for (&pos, mask) in &world.regions {
            let mut file = Reader::open(&world.layers.region, pos)?;
            for slot in mask.indices() {
                file.decode(slot, &mut buf, &mut nbt)?;
                let direct = Palettes::read(&nbt, BIOMES, Lists::Skip).unwrap();
                let decoded = Palettes::decode_palettes(&nbt, BIOMES, Lists::Skip).unwrap();
                assert_eq!(direct.grid.is_some(), decoded.grid.is_some());
                if let Some(Grid::Decoded(grid)) = decoded.grid {
                    let view = direct.grid.as_ref().unwrap().view()?;
                    assert_eq!(view.distinct(), legacy::BiomeGrid::read(&grid)?.distinct());
                    grids.push(grid);
                }
            }
        }
        assert_eq!(grids.len(), 1845);
        super::super::biomes::measure_multiple(&grids);
        for (id, exact, expected) in [
            (45, false, 603),
            (45, true, 237),
            (3, false, 221),
            (127, false, 0),
        ] {
            let mut times = [vec![], vec![]];
            for round in 0..=30 {
                let mut results = [Vec::new(), Vec::new()];
                for k in [round % 2, 1 - round % 2] {
                    let start = Instant::now();
                    results[k] = black_box(&grids)
                        .iter()
                        .map(|data| {
                            let grid = legacy::BiomeGrid::read(data).unwrap();
                            if k == 0 {
                                let ids = grid.distinct();
                                ids.contains(&id) && (!exact || ids.len() == 1)
                            } else {
                                grid.matches(id, exact)
                            }
                        })
                        .collect();
                    let elapsed = start.elapsed();
                    if round > 0 {
                        times[k].push(elapsed);
                    }
                }
                assert_eq!(results[0], results[1]);
                assert_eq!(results[0].iter().filter(|&&hit| hit).count(), expected);
            }
            for values in &mut times {
                values.sort_unstable();
            }
            let [set, direct] = times.map(|t| (t[14] + t[15]) / 2);
            println!("id={id} exact={exact} set={set:?} direct={direct:?}");
        }
        Ok(())
    }

    #[test]
    fn standalone_membership_checks_high_bits_and_late_metadata_matches() -> anyhow::Result<()> {
        for (name, id, hit, miss) in [
            ("granite", 1, 1, 0),
            ("gold_block", 41, 0, 3),
            ("dark_oak_log", 162u8 as i8, 9, 0),
            ("black_concrete", 251u8 as i8, 15, 1),
            ("rose_bush", 175u8 as i8, 4, 1),
        ] {
            let query = Query::parse(&format!("Palette contains {name}"))?;
            let projection = query.needs.palettes;
            assert!(matches!(projection.blocks, Some(Blocks::Selected(_))));
            for n in [1, 2, 7, 8, 9, 10, 4095, 4096] {
                for (wanted, extended) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let mut ids = vec![0; 4096];
                    ids[..n].fill(id);
                    let mut metadata = vec![miss * 17; 2048];
                    let mut high = vec![0; 2048];
                    if extended && n > 1 {
                        // A modded low-byte match must not end the search.
                        high[0] = 1;
                        metadata[0] = (miss << 4) | hit;
                    }
                    if n < 4096 {
                        // A matching nibble on the adjacent air block is not a hit.
                        legacy::put_nibble(&mut metadata, n, hit as u16);
                    }
                    if wanted {
                        let i = n - 1;
                        let shift = (i & 1) * 4;
                        metadata[i / 2] = (metadata[i / 2] & !(15 << shift)) | (hit << shift);
                    }
                    let bytes = fastnbt::to_bytes(&nbt!({"Level":{"Sections":[{
                        "Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(metadata),
                        "Add":ByteArray::new(high)
                    }]}}))?;
                    for mode in [projection, BLOCKS] {
                        let p = Palettes::read(&bytes, mode, Lists::Skip).unwrap();
                        assert_eq!(
                            p.numeric.unwrap().contains_name(name),
                            wanted,
                            "{name} {n} {mode:?} extended={extended}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn membership_across_sections_matches_the_complete_palette() -> anyhow::Result<()> {
        // High IDs before low ones, two variants sharing an ID, and a
        // second section in reverse Y order. Exercise both metadata nibbles.
        let targets = [
            ("black_concrete", 251u8 as i8, 15),
            ("stone", 1, 0),
            ("granite", 1, 1),
            ("gold_block", 41, 0),
        ];
        let queries = [
            r#"Palette contains "black_concrete,stone,granite,gold_block""#,
            r#"Palette !intersects "stone,black_concrete" OR !(Palette contains granite AND Palette contains gold_block)"#,
        ];
        for text in queries {
            let plan = Query::parse(text)?.needs.palettes;
            assert!(matches!(plan.blocks, Some(Blocks::Selected(_))));
            for mask in 0..16 {
                for extended in [false, true] {
                    let row = |y: usize| {
                        let mut ids = vec![0i8; 4096];
                        let mut meta = vec![0i8; 2048];
                        let mut high = vec![0i8; 2048];
                        for (n, &(_, id, variant)) in targets.iter().enumerate() {
                            if n / 2 != y {
                                continue;
                            }
                            if extended {
                                // Earlier occurrences have matching low bytes
                                // and metadata but are outside vanilla's IDs.
                                ids[n] = id;
                                legacy::put_nibble(&mut meta, n, variant);
                                legacy::put_nibble(&mut high, n, 1);
                            }
                            if mask & (1 << n) != 0 {
                                ids[4092 + n] = id;
                                legacy::put_nibble(&mut meta, 4092 + n, variant);
                            }
                        }
                        nbt!({"Y": y as i8, "Blocks": ByteArray::new(ids),
                            "Data":ByteArray::new(meta), "Add":ByteArray::new(high)})
                    };
                    let bytes = fastnbt::to_bytes(&nbt!({"Level":{"Sections":[row(1),row(0)]}}))?;
                    for projection in [plan, BLOCKS] {
                        let p = Palettes::read(&bytes, projection, Lists::Skip)
                            .unwrap()
                            .numeric
                            .unwrap();
                        for (n, (name, _, _)) in targets.iter().enumerate() {
                            assert_eq!(
                                p.contains_name(name),
                                mask & (1 << n) != 0,
                                "{text}, {name}, {mask}, {extended}, {projection:?}"
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn early_match_checks_later_sections_and_skips_modded_ids() -> anyhow::Result<()> {
        let query = Query::parse("Palette contains stone")?;
        let search = query.needs.palettes;
        let section = |y: i8, id: i8, size: usize, high: i8| {
            nbt!({"Y":y,"Blocks":ByteArray::new(vec![id;size]),
                "Data":ByteArray::new(vec![0;2048]),"Add":ByteArray::new(vec![high;2048])})
        };
        let read = |sections: Vec<Value>| {
            let bytes =
                fastnbt::to_bytes(&nbt!({"Level":{"Sections":Value::List(sections)}})).unwrap();
            Palettes::read(&bytes, search, Lists::Skip).map(|p| p.numeric.unwrap())
        };
        let stone = section(0, 1, 4096, 0);
        let both = Query::parse("Palette contains stone AND Palette contains grass_block")?;
        let invalid = fastnbt::to_bytes(&nbt!({"Level":{"Sections":[
            stone.clone(), section(1, 2, 4096, 0), section(2, 3, 4095, 0)
        ]}}))?;
        assert!(Palettes::read(&invalid, both.needs.palettes, Lists::Skip).is_none());
        let extra = section(2, 1, 4096, 0x11);
        assert!(read(vec![stone.clone(), section(1, 2, 4095, 0)]).is_none());
        assert!(!read(vec![extra.clone()]).unwrap().contains_name("stone"));
        assert!(read(vec![extra, stone]).unwrap().contains_name("stone"));
        Ok(())
    }
}
