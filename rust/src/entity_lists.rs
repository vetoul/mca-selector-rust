//! Entity queries only need list lengths and, for name filters, top-level
//! identifiers. Skip inventories, passenger trees and all other NBT values.
use anyhow::Result;
use hashbrown::HashSet;
use serde::{
    Deserialize,
    de::{
        Error, IgnoredAny, MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};

/// Some 1.16 spawn chunks store an empty TAG_Long_Array at Level.Entities.
/// Java excludes that chunk from entity predicates, even when the filter
/// asks for zero entities. A missing tag still represents a zero count.
pub(crate) enum Entries<T> {
    List(Vec<T>),
    Placeholder,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Entries<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Read<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Read<T> {
            type Value = Entries<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an entity list or an empty long array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(seq)).map(Entries::List)
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let array = fastnbt::LongArray::deserialize(MapAccessDeserializer::new(map))?;
                if !array.is_empty() {
                    return Err(A::Error::custom(
                        "expected an entity list, found a nonempty long array",
                    ));
                }
                Ok(Entries::Placeholder)
            }
        }
        d.deserialize_any(Read(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
struct Raw<T> {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "entities")]
    proto: Option<Vec<IgnoredAny>>,
    #[serde(rename = "Entities")]
    entities: Option<Entries<T>>,
    #[serde(rename = "block_entities", alias = "TileEntities")]
    blocks: Option<Vec<IgnoredAny>>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
}

#[derive(Deserialize)]
pub(crate) struct Named {
    id: Option<String>,
}

// The query operators only use set membership. Keep the number of list
// entries separately so repeated and unnamed mobs still contribute to counts.
pub(crate) type Identifiers = HashSet<Box<str>>;

pub(crate) fn identifiers(entries: Vec<Named>) -> Identifiers {
    entries
        .into_iter()
        .filter_map(|e| e.id.map(String::into_boxed_str))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layer {
    Terrain,
    Sidecar,
}

/// The terrain chunk's own version selects the authoritative storage.
/// For unversioned data, continue to prefer a separate record when present.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveSource {
    Embedded,
    Separate,
    Unversioned,
}

impl LiveSource {
    pub(crate) fn for_version(version: i64) -> Self {
        match version {
            2681.. => Self::Separate,
            100.. => Self::Embedded,
            _ => Self::Unversioned,
        }
    }
}

pub(crate) struct EntityLists {
    source: LiveSource,
    pub entities: Option<i64>,
    pub blocks: i64,
    pub proto: Option<i64>,
    pub names: Identifiers,
}

impl EntityLists {
    pub fn terrain(bytes: &[u8], names: bool) -> Result<Self> {
        Self::read(bytes, names, Layer::Terrain)
    }

    pub fn sidecar(bytes: &[u8], names: bool) -> Result<Self> {
        let lists = Self::read(bytes, names, Layer::Sidecar)?;
        anyhow::ensure!(
            lists.entities.is_some(),
            "Expected an entity list in the entity region"
        );
        Ok(lists)
    }

    pub(crate) fn for_terrain(mut self, version: i64) -> Self {
        self.source = LiveSource::for_version(version);
        if self.source == LiveSource::Separate {
            self.entities = Some(0);
            self.names.clear();
        }
        self
    }

    pub(crate) fn accepts_sidecar(&self) -> bool {
        self.source != LiveSource::Embedded
    }

    /// Live records never replace the proto-entity or block-entity lists.
    pub fn use_sidecar(&mut self, bytes: &[u8], names: bool) -> Result<()> {
        if !self.accepts_sidecar() {
            return Ok(());
        }
        let side = Self::sidecar(bytes, names)?;
        self.entities = side.entities;
        self.names = side.names;
        Ok(())
    }

    fn read(bytes: &[u8], names: bool, layer: Layer) -> Result<Self> {
        if let Some(lists) = crate::nbt_wire::SectionNames::lists(bytes, names, layer) {
            return Ok(lists);
        }
        Self::decode(bytes, names, layer)
    }

    pub(crate) fn decode(bytes: &[u8], names: bool, layer: Layer) -> Result<Self> {
        let terrain = layer == Layer::Terrain;
        if names {
            Ok(Self::collect(
                fastnbt::from_bytes(bytes)?,
                terrain,
                identifiers,
            ))
        } else {
            // IgnoredAny has zero size, so no allocation per entity.
            Ok(Self::collect(
                fastnbt::from_bytes(bytes)?,
                terrain,
                |_: Vec<IgnoredAny>| Identifiers::new(),
            ))
        }
    }
    fn collect<T>(
        mut raw: Raw<T>,
        terrain: bool,
        names: impl FnOnce(Vec<T>) -> Identifiers,
    ) -> Self {
        // Java's #ProtoEntities reads the root list, including on chunks
        // whose live entities and block entities still live under Level.
        let proto = raw.proto.take();
        let version = raw.version.unwrap_or_default();
        if terrain && let Some(level) = raw.level.take() {
            raw = *level;
        }
        let lists = Self::from_parts(raw.entities, raw.blocks, proto, names);
        if terrain {
            lists.for_terrain(version.into())
        } else {
            lists
        }
    }

    pub(crate) fn from_parts<T>(
        entities: Option<Entries<T>>,
        blocks: Option<Vec<IgnoredAny>>,
        proto: Option<Vec<IgnoredAny>>,
        names: impl FnOnce(Vec<T>) -> Identifiers,
    ) -> Self {
        let (count, entities) = match entities {
            Some(Entries::List(entries)) => (Some(entries.len() as i64), entries),
            Some(Entries::Placeholder) => (None, Vec::new()),
            None => (Some(0), Vec::new()),
        };
        Self {
            names: names(entities),
            ..Self::counts(
                count,
                blocks.unwrap_or_default().len() as i64,
                proto.map(|list| list.len() as i64),
            )
        }
    }

    pub(crate) fn counts(entities: Option<i64>, blocks: i64, proto: Option<i64>) -> Self {
        Self {
            source: LiveSource::Unversioned,
            entities,
            blocks,
            proto,
            names: Identifiers::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, LongArray, nbt};

    #[test]
    fn terrain_count_scan_matches_checked_lists_and_placeholders() -> Result<()> {
        let numeric = nbt!({"Blocks":ByteArray::new(vec![1;4096])});
        for version in [0, 100, 2680, 2681, 5141] {
            for live in [
                nbt!([]),
                nbt!([{"id":"sheep","Passengers":[{},{}]},{"id":"pig"}]),
                nbt!(LongArray::new(Vec::new())),
            ] {
                for data in [
                    nbt!({"DataVersion":version,"Entities":live.clone(),"entities":[{},{}],
                        "block_entities":[{"Items":[{},{}]}]}),
                    nbt!({"DataVersion":version,"Level":{"Sections":[numeric.clone()],
                        "TileEntities":[{},{}],"Entities":live.clone()},"entities":[]}),
                    nbt!({"DataVersion":version,"Level":{"Entities":live.clone(),"entities":[{}]}}),
                ] {
                    let bytes = fastnbt::to_bytes(&data)?;
                    let expected = EntityLists::decode(&bytes, false, Layer::Terrain)?;
                    let actual = EntityLists::terrain(&bytes, false)?;
                    assert_eq!(actual.accepts_sidecar(), expected.accepts_sidecar());
                    assert_eq!(actual.entities, expected.entities);
                    assert_eq!(actual.blocks, expected.blocks);
                    assert_eq!(actual.proto, expected.proto);
                    assert!(actual.names.is_empty());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn direct_ids_are_distinct_but_counts_include_unnamed_and_repeated_mobs() -> Result<()> {
        use crate::nbt_wire::SectionNames;

        let mobs = nbt!([
            {"id":"pig","Passengers":[{"id":"cow","Passengers":[{"id":"horse"}]}]},
            {"id":"pig","Items":[{"id":"stone"}]},
            {"Name":"wolf","data":{"id":"cow"}},
            {"id":"mod:\u{1f984}\0"},
            {"id":"minecraft:pig"},
        ]);
        let side = fastnbt::to_bytes(&nbt!({"DataVersion":3465, "Entities":mobs.clone()}))?;
        for version in [0, 1343, 2680, 2681, 3465] {
            let terrain = fastnbt::to_bytes(&nbt!({
                "DataVersion":version, "entities":[{}], "Entities":[{"id":"stray"}],
                "Level":{"TileEntities":[{},{}], "Entities":mobs.clone()}
            }))?;
            for (data, layer) in [(&terrain, Layer::Terrain), (&side, Layer::Sidecar)] {
                for names in [false, true] {
                    let scan = SectionNames::lists(data, names, layer).unwrap();
                    let checked = EntityLists::decode(data, names, layer)?;
                    assert_eq!(scan.names, checked.names);
                    assert_eq!(scan.entities, checked.entities);
                    assert_eq!(scan.proto, checked.proto);
                    assert_eq!(scan.blocks, checked.blocks);
                    if !names {
                        assert!(scan.names.is_empty());
                    }
                }
            }
            let mut lists = EntityLists::terrain(&terrain, true)?;
            if version >= 2681 {
                assert_eq!(lists.entities, Some(0));
                assert!(lists.names.is_empty());
            }
            lists.use_sidecar(&side, true)?;
            assert_eq!(lists.entities, Some(5));
            assert_eq!((lists.blocks, lists.proto), (2, Some(1)));
            assert_eq!(lists.names.len(), 3);
            for id in ["pig", "mod:\u{1f984}\0", "minecraft:pig"] {
                assert!(lists.names.contains(id));
            }
        }
        Ok(())
    }

    #[test]
    fn moving_mobs_keep_exact_ids_counts_and_list_boundaries() -> Result<()> {
        use crate::nbt_wire::SectionNames;
        let mobs = nbt!([
            {"id":"", "Rotation":[1.0f32, 2.0f32]},
            {"id":"mod:\u{1f984}\0", "Pos":[0.0f64, -1.25f64, 6.5f64]},
            {"id":"mod:\u{1f984}\0", "Motion":[0.0f64, 0.0f64, 0.0f64]},
            {"Passengers":[{"id":"cow", "Pos":[1.0f64, 2.0f64, 3.0f64]}]},
            {"id":"mod:\u{1f984}\0", "Air":300i16},
            {"id":"pig", "Rotation":[4.0f32, 5.0f32]}
        ]);
        let bytes = fastnbt::to_bytes(&nbt!({"Entities":mobs, "DataVersion":3465}))?;
        for names in [true, false] {
            let scan = SectionNames::lists(&bytes, names, Layer::Sidecar).unwrap();
            let checked = EntityLists::decode(&bytes, names, Layer::Sidecar)?;
            assert_eq!(scan.entities, Some(6));
            assert_eq!(scan.names, checked.names);
            assert_eq!(scan.names.len(), if names { 3 } else { 0 });
            assert!(!scan.names.contains("cow"));
            for end in 0..bytes.len() {
                assert!(SectionNames::lists(&bytes[..end], names, Layer::Sidecar).is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn entity_ids_never_hide_invalid_tags_or_trailing_damage() -> Result<()> {
        use crate::nbt_wire::SectionNames;

        let mut duplicate = fastnbt::to_bytes(&nbt!({"Entities":[{"id":"a","ix":"b"}]}))?;
        let ix = duplicate.windows(2).position(|s| s == b"ix").unwrap();
        duplicate[ix + 1] = b'd';
        for data in [
            duplicate,
            fastnbt::to_bytes(&nbt!({"Entities":[{"id":"pig"},{"id":12}]}))?,
            fastnbt::to_bytes(&nbt!({"Entities":[1,2]}))?,
        ] {
            for layer in [Layer::Sidecar, Layer::Terrain] {
                assert!(SectionNames::lists(&data, true, layer).is_none());
                assert!(EntityLists::read(&data, true, layer).is_err());
            }
        }
        let data = fastnbt::to_bytes(&nbt!({
            "DataVersion":3465,"Entities":[{"id":"pig","Passengers":[{"id":"cow"}]},{"id":"wolf"}]
        }))?;
        for end in 0..data.len() {
            for names in [false, true] {
                assert!(EntityLists::sidecar(&data[..end], names).is_err(), "{end}");
            }
        }
        Ok(())
    }

    #[test]
    fn count_scan_rejects_ambiguous_or_damaged_lists() -> Result<()> {
        for data in [
            nbt!({"Level":{"Entities":LongArray::new(vec![1])}}),
            nbt!({"block_entities":[],"TileEntities":[]}),
            nbt!({"entities":"invalid"}),
            nbt!({"Level":{"entities":123}}),
        ] {
            let bytes = fastnbt::to_bytes(&data)?;
            assert!(EntityLists::decode(&bytes, false, Layer::Terrain).is_err());
            assert!(EntityLists::terrain(&bytes, false).is_err());
        }
        let bytes = fastnbt::to_bytes(&nbt!({"Entities":[{"item":{"components":[1,2,3]}}]}))?;
        for end in 0..bytes.len() {
            assert!(EntityLists::terrain(&bytes[..end], false).is_err(), "{end}");
        }
        Ok(())
    }
}
