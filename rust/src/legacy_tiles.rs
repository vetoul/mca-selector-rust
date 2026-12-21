//! Resolve block entities that disambiguate numeric block IDs. Full edits
//! and projected reads use the same coordinate validation and item rules.
use super::{Section, Tags};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use serde::Deserialize;
use std::collections::HashMap;

#[path = "legacy_heads.rs"]
mod heads;
#[path = "legacy_pots.rs"]
mod pots;
use heads::Head;
use pots::Plant;
pub(crate) use pots::canonical;

#[derive(Clone, Copy)]
pub(crate) enum Variant {
    Pot(&'static Plant),
    Head(Head),
}

impl Variant {
    pub fn target(name: &str) -> Option<Self> {
        if canonical(name) == "skull" {
            Self::named("skeleton_skull")
        } else {
            Self::named(name)
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = canonical(name);
        Plant::named(name)
            .map(Self::Pot)
            .or_else(|| Head::named(name).map(Self::Head))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pot(p) => p.name,
            Self::Head(h) => h.name(),
        }
    }

    pub fn state(self, previous: u16) -> u16 {
        match self {
            Self::Pot(_) => u16::from(pots::ID) << 4,
            Self::Head(head) => head.state(previous),
        }
    }

    pub fn tile(self, version: i64, old: Option<&Stored>) -> (Tags, usize) {
        match self {
            Self::Pot(p) => p.tile(version, old),
            Self::Head(h) => h.tile(version, old.map_or(0, |v| v.rotation)),
        }
    }

    /// A change of mounting alone keeps the existing record in the list.
    /// This also preserves typed empty lists and custom skin information.
    pub fn keep_entity(self, old: Option<&Stored>) -> bool {
        matches!((self, old.and_then(|v| v.variant)), (Self::Head(a),Some(Self::Head(b))) if a.same_type(b))
    }
}

pub fn needs_record(name: &str) -> bool {
    canonical(name) == "skull" || Variant::named(name).is_some()
}

pub fn matches(name: &str, wanted: &str) -> bool {
    let wanted = canonical(wanted);
    name == wanted || (wanted == "skull" && Head::named(name).is_some())
}

pub(crate) struct Stored {
    pub variant: Option<Variant>,
    numeric: bool,
    rotation: i8,
}

impl Stored {
    pub fn name(&self) -> &'static str {
        // Neither a custom tile nor an unknown plant is an empty pot.
        // The empty string cannot be a valid filter or replacement ID.
        self.variant.map_or("", Variant::name)
    }
}

pub fn is_skull(state: u16) -> bool {
    state >> 4 == u16::from(heads::ID)
}

fn relevant(id: u16) -> bool {
    id == u16::from(pots::ID) || id == u16::from(heads::ID)
}

fn may_contain(blocks: &[i8]) -> bool {
    blocks.contains(&(pots::ID as i8)) || blocks.contains(&(heads::ID as i8))
}

/// Only allocate this sparse index when a pot or skull is present. Unknown
/// items stay distinct from empty pots and never match a vanilla name.
#[derive(Default)]
pub(crate) struct Tiles(HashMap<(i32, usize), Stored>);

/// Only retain arrays for sections that may contain a pot or skull.
/// Use the full twelve-bit ID to exclude modded blocks sharing the same low bytes.
#[derive(Default)]
pub(crate) struct Locations<'a>(Vec<(i32, Section<'a>)>);

impl<'a> Locations<'a> {
    pub fn remember(&mut self, y: Option<i32>, data: Section<'a>) -> Result<()> {
        if !may_contain(data.blocks) {
            return Ok(());
        }
        if data.add.is_some() && !(0..4096).any(|i| relevant(data.state(i) >> 4)) {
            return Ok(());
        }
        let y = y.context("missing block entity section Y")?;
        ensure!(
            !self.0.iter().any(|(key, _)| *key == y),
            "duplicate block entity section Y"
        );
        self.0.push((y, data));
        Ok(())
    }

    pub fn project(&self, bytes: &[u8]) -> Result<Tiles> {
        if self.0.is_empty() {
            return Ok(Tiles::default());
        }
        // Skip light, entities, inventories and tick lists. This second
        // read is only needed for numeric chunks that contain a pot or skull.
        let mut root: Chunk = fastnbt::from_bytes(bytes)?;
        let body = root.level.take().map_or(root, |level| *level);
        self.resolve(body.x, body.z, body.tiles.unwrap_or_default())
    }

    fn resolve(&self, cx: Option<i32>, cz: Option<i32>, tiles: Vec<Tile>) -> Result<Tiles> {
        let mut tiles_by_position = Tiles::default();
        for tile in tiles {
            let kind = tile.id.as_deref();
            let pot = matches!(
                kind,
                Some("FlowerPot" | "minecraft:flower_pot" | "flower_pot")
            );
            let head = matches!(kind, Some("Skull" | "minecraft:skull" | "skull"));
            let (Some(x), Some(y), Some(z)) = (tile.x, tile.y, tile.z) else {
                ensure!(!pot && !head, "missing block entity coordinate");
                continue;
            };
            if cx != Some(x >> 4) || cz != Some(z >> 4) {
                ensure!(!pot && !head, "block entity outside chunk");
                continue;
            }
            let index = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            let Some((_, data)) = self.0.iter().find(|(sy, _)| *sy == y >> 4) else {
                continue;
            };
            let state = data.state(index);
            let id = state >> 4;
            if !relevant(id) {
                continue;
            }
            let is_pot = id == u16::from(pots::ID);
            let variant = if is_pot && pot {
                Plant::read(&tile).map(Variant::Pot)
            } else if !is_pot && head {
                Head::read(&tile, state).map(Variant::Head)
            } else {
                None
            };
            let entry = Stored {
                variant,
                numeric: pot && tile.item.as_ref().and_then(integer).is_some(),
                rotation: if head {
                    tile.rotation
                        .as_ref()
                        .and_then(integer)
                        .and_then(|v| i8::try_from(v).ok())
                        .unwrap_or(0)
                } else {
                    0
                },
            };
            ensure!(
                tiles_by_position.0.insert((y >> 4, index), entry).is_none(),
                "duplicate {} coordinates",
                if is_pot { "flower pot" } else { "skull" }
            );
        }
        Ok(tiles_by_position)
    }
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
    #[serde(rename = "xPos")]
    x: Option<i32>,
    #[serde(rename = "zPos")]
    z: Option<i32>,
    #[serde(rename = "TileEntities")]
    tiles: Option<Vec<Tile>>,
}

#[derive(Deserialize)]
struct Tile {
    id: Option<String>,
    x: Option<i32>,
    y: Option<i32>,
    z: Option<i32>,
    #[serde(rename = "Item")]
    item: Option<Value>,
    #[serde(rename = "Data")]
    data: Option<Value>,
    #[serde(rename = "SkullType")]
    skull_type: Option<Value>,
    #[serde(rename = "Rot")]
    rotation: Option<Value>,
}

fn integer(v: &Value) -> Option<i64> {
    match v {
        Value::Byte(_) | Value::Short(_) | Value::Int(_) | Value::Long(_) => v.as_i64(),
        _ => None,
    }
}

impl Tiles {
    pub fn read(body: &Tags) -> Result<Self> {
        let (Some(Value::List(sections)), Some(tiles)) =
            (body.get("Sections"), body.get("TileEntities"))
        else {
            return Ok(Self::default());
        };
        let mut locations = Locations::default();
        for section in sections {
            if let Value::Compound(tags) = section
                && let Some(data) = Section::read(tags)?
            {
                locations.remember(super::section_y(tags), data)?;
            }
        }
        if locations.0.is_empty() {
            return Ok(Self::default());
        }
        let coord = |key| i32::try_from(integer(body.get(key)?)?).ok();
        locations.resolve(coord("xPos"), coord("zPos"), fastnbt::from_value(tiles)?)
    }

    pub fn at(&self, state: u16, y: Option<i32>, i: usize) -> Option<&Stored> {
        if !relevant(state >> 4) || self.0.is_empty() {
            return None;
        }
        self.0.get(&(y?, i))
    }

    pub fn in_section(&self, blocks: &[i8]) -> bool {
        !self.0.is_empty() && may_contain(blocks)
    }
}
