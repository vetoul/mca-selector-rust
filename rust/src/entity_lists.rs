//! Entity queries only need list lengths and, for name filters, top-level
//! identifiers. Skip inventories, passenger trees and all other NBT values.
use anyhow::Result;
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

pub(crate) fn identifiers(entries: Vec<Named>) -> Vec<String> {
    entries.into_iter().filter_map(|e| e.id).collect()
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
    pub names: Vec<String>,
}

impl EntityLists {
    pub fn terrain(bytes: &[u8], names: bool) -> Result<Self> {
        if !names && let Some(counts) = crate::nbt_wire::SectionNames::counts(bytes) {
            return Ok(counts);
        }
        Self::read(bytes, names, true)
    }

    pub fn sidecar(bytes: &[u8], names: bool) -> Result<Self> {
        let lists = Self::read(bytes, names, false)?;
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

    fn read(bytes: &[u8], names: bool, terrain: bool) -> Result<Self> {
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
                |_: Vec<IgnoredAny>| Vec::new(),
            ))
        }
    }
    fn collect<T>(
        mut raw: Raw<T>,
        terrain: bool,
        names: impl FnOnce(Vec<T>) -> Vec<String>,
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
        names: impl FnOnce(Vec<T>) -> Vec<String>,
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
            names: Vec::new(),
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
                    let expected = EntityLists::read(&bytes, false, true)?;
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
    fn count_scan_rejects_ambiguous_or_damaged_lists() -> Result<()> {
        for data in [
            nbt!({"Level":{"Entities":LongArray::new(vec![1])}}),
            nbt!({"block_entities":[],"TileEntities":[]}),
            nbt!({"entities":"invalid"}),
            nbt!({"Level":{"entities":123}}),
        ] {
            let bytes = fastnbt::to_bytes(&data)?;
            assert!(EntityLists::read(&bytes, false, true).is_err());
            assert!(EntityLists::terrain(&bytes, false).is_err());
        }
        let bytes = fastnbt::to_bytes(&nbt!({"Entities":[{"item":{"components":[1,2,3]}}]}))?;
        for end in 0..bytes.len() {
            assert!(EntityLists::terrain(&bytes[..end], false).is_err(), "{end}");
        }
        Ok(())
    }
}
