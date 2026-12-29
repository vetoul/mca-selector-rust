//! Numeric block 140 uses metadata in early saves. A later FlowerPot
//! block entity takes precedence, even if the old nibble is still present.
use super::{Tags, Tile, integer, set_number};
use fastnbt::Value;
pub(crate) const ID: u8 = 140;

pub(crate) struct Plant {
    pub name: &'static str,
    item: &'static str,
    id: u8,
    data: u8,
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
            i64::from(plant.data) == data
                && match item {
                    Value::String(s) if s.is_empty() => plant.id == 0,
                    Value::String(s) => s.strip_prefix("minecraft:").unwrap_or(s) == plant.item,
                    _ => integer(item) == Some(i64::from(plant.id)),
                }
        })
    }

    // An existing pot may carry a custom name and arbitrary mod data.
    // Only unversioned saves use integer item IDs. Damage defaults to zero.
    pub(super) fn replant(&self, tags: &mut Tags, version: i64) {
        let item = tags.get_mut("Item").expect("validated pot item");
        match item {
            Value::String(name) if !name.is_empty() => {
                if name.starts_with("minecraft:") {
                    name.truncate("minecraft:".len());
                } else {
                    name.clear();
                }
                name.push_str(self.item);
            }
            value if version == 0 && integer(value).is_some() => set_number(value, self.id),
            value => *value = self.named_item(),
        }
        if let Some(damage) = tags.get_mut("Data") {
            set_number(damage, self.data);
        } else if self.data != 0 {
            tags.insert("Data".into(), Value::Int(self.data.into()));
        }
    }

    fn named_item(&self) -> Value {
        Value::String(format!("minecraft:{}", self.item))
    }

    pub fn tile(&self, version: i64) -> (Tags, usize) {
        let id = if version >= 704 {
            "minecraft:flower_pot"
        } else {
            "FlowerPot"
        };
        let tags = Tags::from([
            ("id".into(), Value::String(id.into())),
            ("Item".into(), self.named_item()),
            ("Data".into(), Value::Int(self.data.into())),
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
                let (mut tags, _) = plant.tile(version);
                assert_eq!(tags["Item"], plant.named_item());
                assert_eq!(tags["Data"], Value::Int(plant.data.into()));
                tags.insert("Item".into(), Value::Short(0));
                tags.remove("Data");
                plant.replant(&mut tags, version);
                assert_eq!(tags.contains_key("Data"), plant.data != 0);
                let value = Value::Compound(tags);
                let tile = fastnbt::from_value::<Tile>(&value)?;
                assert_eq!(Plant::read(&tile).unwrap().name, plant.name);
                assert_eq!(
                    tile.id.as_ref(),
                    if version >= 704 {
                        "minecraft:flower_pot"
                    } else {
                        "FlowerPot"
                    }
                );
                assert_eq!(tile.item.as_ref().and_then(integer).is_some(), version == 0);
            }
        }
        Ok(())
    }
}
