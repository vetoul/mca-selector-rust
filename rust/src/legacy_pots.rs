//! Numeric block 140 uses metadata in early saves. A later FlowerPot
//! block entity takes precedence, even if the old nibble is still present.
use super::{Stored, Tags, Tile, integer};
use fastnbt::Value;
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

    pub(super) fn read(tile: &Tile) -> Option<&'static Self> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn pot_items_round_trip_and_match_legacy_metadata() -> Result<()> {
        for (i, plant) in PLANTS.iter().enumerate() {
            if i < 16 {
                assert_eq!(
                    crate::legacy::variants(plant.name),
                    &[(u16::from(ID) << 4) + i as u16]
                );
            }
            for version in [0, 169, 704, 1343] {
                let old = Stored {
                    variant: None,
                    rotation: None,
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
