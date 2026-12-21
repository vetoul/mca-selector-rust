//! Entity queries only need list lengths and, for name filters, top-level
//! identifiers. Skip inventories, passenger trees and all other NBT values.
use anyhow::Result;
use serde::{Deserialize, de::IgnoredAny};

#[derive(Deserialize)]
struct Raw<T> {
    #[serde(rename = "entities")]
    proto: Option<Vec<IgnoredAny>>,
    #[serde(rename = "Entities")]
    entities: Option<Vec<T>>,
    #[serde(rename = "block_entities", alias = "TileEntities")]
    blocks: Option<Vec<IgnoredAny>>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
}

#[derive(Deserialize)]
struct Named {
    id: Option<String>,
}

pub(crate) struct EntityLists {
    pub entities: i64,
    pub blocks: i64,
    pub proto: i64,
    pub names: Vec<String>,
}

impl EntityLists {
    pub fn terrain(bytes: &[u8], names: bool) -> Result<Self> {
        Self::read(bytes, names, true)
    }

    pub fn sidecar(bytes: &[u8], names: bool) -> Result<Self> {
        Self::read(bytes, names, false)
    }

    /// A separate record wins even if it has zero entities. It never
    /// replaces the terrain chunk's proto-entity or block-entity lists.
    pub fn use_sidecar(&mut self, bytes: &[u8], names: bool) -> Result<()> {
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
                |entries: Vec<Named>| entries.into_iter().filter_map(|e| e.id).collect(),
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
        if terrain && let Some(level) = raw.level.take() {
            raw = *level;
        }
        let entities = raw.entities.unwrap_or_default();
        Self {
            entities: entities.len() as i64,
            blocks: raw.blocks.unwrap_or_default().len() as i64,
            proto: raw.proto.unwrap_or_default().len() as i64,
            names: names(entities),
        }
    }
}
