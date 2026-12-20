//! Numeric block 140 uses metadata in early saves. A later FlowerPot
//! block entity takes precedence, even if the old nibble is still present.
use super::{Section, Tags};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use serde::Deserialize;
use std::collections::HashMap;

pub(crate) const ID: u8 = 140;

pub(crate) struct Plant {
    pub name: &'static str,
    item: &'static str,
    id: i64,
    data: i64,
}

// Vanilla item names and item damage. Keep the first sixteen in legacy
// metadata order so the table can also be checked against legacy.txt.
macro_rules! plant {
    ($name:literal, $item:literal, $id:literal, $data:literal) => {
        Plant {
            name: $name,
            item: $item,
            id: $id,
            data: $data,
        }
    };
}

const PLANTS: &[Plant] = &[
    plant!("flower_pot", "air", 0, 0),
    plant!("potted_poppy", "red_flower", 38, 0),
    plant!("potted_dandelion", "yellow_flower", 37, 0),
    plant!("potted_oak_sapling", "sapling", 6, 0),
    plant!("potted_spruce_sapling", "sapling", 6, 1),
    plant!("potted_birch_sapling", "sapling", 6, 2),
    plant!("potted_jungle_sapling", "sapling", 6, 3),
    plant!("potted_red_mushroom", "red_mushroom", 40, 0),
    plant!("potted_brown_mushroom", "brown_mushroom", 39, 0),
    plant!("potted_cactus", "cactus", 81, 0),
    plant!("potted_dead_bush", "deadbush", 32, 0),
    plant!("potted_fern", "tallgrass", 31, 2),
    plant!("potted_acacia_sapling", "sapling", 6, 4),
    plant!("potted_dark_oak_sapling", "sapling", 6, 5),
    plant!("potted_blue_orchid", "red_flower", 38, 1),
    plant!("potted_allium", "red_flower", 38, 2),
    plant!("potted_azure_bluet", "red_flower", 38, 3),
    plant!("potted_red_tulip", "red_flower", 38, 4),
    plant!("potted_orange_tulip", "red_flower", 38, 5),
    plant!("potted_white_tulip", "red_flower", 38, 6),
    plant!("potted_pink_tulip", "red_flower", 38, 7),
    plant!("potted_oxeye_daisy", "red_flower", 38, 8),
];

pub(crate) fn canonical(name: &str) -> &str {
    match name.strip_prefix("minecraft:").unwrap_or(name) {
        "potted_pruce_sapling" => "potted_spruce_sapling",
        other => other,
    }
}

impl Plant {
    pub fn named(name: &str) -> Option<&'static Self> {
        let name = canonical(name);
        if name != "flower_pot" && !name.starts_with("potted_") {
            return None;
        }
        PLANTS.iter().find(|p| p.name == name)
    }

    fn read(tile: &Tile) -> Option<&'static Self> {
        let data = tile.data.as_ref().map_or(Some(0), integer)?;
        let item = tile.item.as_ref()?;
        PLANTS.iter().find(|plant| {
            plant.data == data
                && match item {
                    Value::String(s) if s.is_empty() => plant.id == 0,
                    Value::String(s) => s.strip_prefix("minecraft:").unwrap_or(s) == plant.item,
                    _ => integer(item) == Some(plant.id),
                }
        })
    }

    pub fn tile(&self, version: i64, original: Option<&Stored>) -> (Tags, usize) {
        let id = if version >= 704 {
            "minecraft:flower_pot"
        } else {
            "FlowerPot"
        };
        let item = if version == 0 && original.is_some_and(|old| old.numeric) {
            Value::Int(self.id as i32)
        } else {
            Value::String(format!("minecraft:{}", self.item))
        };
        let tags = Tags::from([
            ("id".into(), Value::String(id.into())),
            ("Item".into(), item),
            ("Data".into(), Value::Int(self.data as i32)),
        ]);
        // Conservative upper bound for these fixed tags plus the x/y/z coordinates.
        (tags, 128)
    }
}

pub(crate) struct Stored {
    pub name: &'static str,
    numeric: bool,
}

/// Only allocate this sparse index when the terrain contains a pot. Unknown
/// items stay distinct from empty pots and never match a vanilla name.
#[derive(Default)]
pub(crate) struct Pots(HashMap<(i32, usize), Stored>);

/// Keep borrowed section arrays only where a vanilla pot could occur.
/// Use the full twelve-bit ID to exclude modded blocks with low byte 140.
#[derive(Default)]
pub(crate) struct Locations<'a>(Vec<(i32, Section<'a>)>);

impl<'a> Locations<'a> {
    pub fn remember(&mut self, y: Option<i32>, data: Section<'a>) -> Result<()> {
        if !data.blocks.contains(&(ID as i8)) {
            return Ok(());
        }
        if data.add.is_some() && !(0..4096).any(|i| data.state(i) >> 4 == u16::from(ID)) {
            return Ok(());
        }
        let y = y.context("missing flower pot section Y")?;
        ensure!(
            !self.0.iter().any(|(key, _)| *key == y),
            "duplicate flower pot section Y"
        );
        self.0.push((y, data));
        Ok(())
    }

    pub fn project(&self, bytes: &[u8]) -> Result<Pots> {
        if self.0.is_empty() {
            return Ok(Pots::default());
        }
        // Skip light, entities, inventories and tick lists. This second
        // read is only needed for numeric chunks that contain a pot.
        let mut root: Chunk = fastnbt::from_bytes(bytes)?;
        let body = root.level.take().map_or(root, |level| *level);
        self.resolve(body.x, body.z, body.tiles.unwrap_or_default())
    }

    fn resolve(&self, cx: Option<i32>, cz: Option<i32>, tiles: Vec<Tile>) -> Result<Pots> {
        let mut pots = Pots::default();
        for tile in tiles {
            let vanilla = matches!(
                tile.id.as_deref(),
                Some("FlowerPot" | "minecraft:flower_pot" | "flower_pot")
            );
            let (Some(x), Some(y), Some(z)) = (tile.x, tile.y, tile.z) else {
                ensure!(!vanilla, "missing flower pot coordinate");
                continue;
            };
            if cx != Some(x >> 4) || cz != Some(z >> 4) {
                ensure!(!vanilla, "flower pot outside chunk");
                continue;
            }
            let index = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            if !self
                .0
                .iter()
                .any(|(sy, data)| *sy == y >> 4 && data.state(index) >> 4 == u16::from(ID))
            {
                continue;
            }
            let plant = if vanilla { Plant::read(&tile) } else { None };
            let entry = Stored {
                // Neither a custom tile nor an unknown plant is an empty pot.
                // The empty string cannot be a filter or replacement ID.
                name: plant.map_or("", |p| p.name),
                numeric: tile.item.as_ref().and_then(integer).is_some(),
            };
            ensure!(
                pots.0.insert((y >> 4, index), entry).is_none(),
                "duplicate flower pot coordinates"
            );
        }
        Ok(pots)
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
}

fn integer(v: &Value) -> Option<i64> {
    match v {
        Value::Byte(_) | Value::Short(_) | Value::Int(_) | Value::Long(_) => v.as_i64(),
        _ => None,
    }
}

impl Pots {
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
        if state >> 4 != u16::from(ID) || self.0.is_empty() {
            return None;
        }
        self.0.get(&(y?, i))
    }

    pub fn in_section(&self, blocks: &[i8]) -> bool {
        !self.0.is_empty() && blocks.contains(&(ID as i8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pot_items_round_trip_and_match_legacy_metadata() -> Result<()> {
        for (i, plant) in PLANTS.iter().enumerate() {
            if i < 16 {
                assert_eq!(
                    super::super::variants(plant.name),
                    &[(u16::from(ID) << 4) + i as u16]
                );
            }
            for version in [0, 169, 704, 1343] {
                let old = Stored {
                    name: "flower_pot",
                    numeric: true,
                };
                let (tags, _) = plant.tile(version, Some(&old));
                let tile = fastnbt::from_value::<Tile>(&Value::Compound(tags))?;
                assert_eq!(Plant::read(&tile).unwrap().name, plant.name);
                assert_eq!(
                    tile.id.as_deref(),
                    Some(if version >= 704 {
                        "minecraft:flower_pot"
                    } else {
                        "FlowerPot"
                    })
                );
                assert_eq!(tile.item.as_ref().and_then(integer).is_some(), version == 0);
            }
        }
        Ok(())
    }
}
