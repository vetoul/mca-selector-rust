//! Resolve block entities that disambiguate numeric block IDs. Full edits
//! and projected reads use the same coordinate validation and item rules.
use super::{Section, Tags};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use serde::Deserialize;
use std::{borrow::Cow, collections::HashMap, num::NonZeroU32};

#[path = "legacy_banners.rs"]
mod banners;
#[path = "legacy_beds.rs"]
mod beds;
#[path = "legacy_heads.rs"]
mod heads;
#[path = "legacy_pots.rs"]
mod pots;
use banners::Banner;
use beds::Bed;
pub(crate) use beds::Occupancy as BedOccupancy;
use heads::Head;
use pots::Plant;
pub(crate) use pots::canonical;

/// Numeric ID changes that keep the original block entity and its contents.
/// The target nibble is a placement default, not a requested direction.
pub(crate) fn remap_state(source: u16, target: u16) -> Option<u16> {
    let facing = source & 15;
    let metadata = match (source >> 4, target >> 4) {
        // Both chest types share the record. Their two vertical facing
        // codes decode to north in 1.12.2 and cannot be stored as-is.
        (54, 146) | (146, 54) if facing < 6 => facing.max(2),
        // Dispensers and droppers share all six faces and the triggered bit.
        (23, 158) | (158, 23) if facing & 7 < 6 => facing,
        // Impulse, repeating and chain share a command record, facing
        // and conditional bit. The mode is entirely in the block ID.
        (137 | 210 | 211, 137 | 210 | 211) => facing,
        // Lit and unlit furnaces have separate IDs but share their facing.
        (61 | 62, 61 | 62) | (63, 63) | (68, 68) => facing,
        // Both comparator IDs register all 16 combinations of direction,
        // mode and the separate powered flag. OutputSignal lives in the tile.
        (149 | 150, 149 | 150) => facing,
        // Inversion changes the detector ID. Both IDs use the same tile
        // and keep all four signal bits unless power is explicitly set.
        (151 | 178, 151 | 178) => facing,
        // All 16 shulker box colors share the six direction values.
        (219..=234, 219..=234) if facing < 6 => facing,
        // Standing signs count 16 steps clockwise from south. Round to
        // the nearest wall direction, breaking exact ties clockwise.
        (63, 68) => [3, 4, 2, 5][usize::from((facing + 2) / 4 % 4)],
        (68, 63) => match facing {
            2 => 8,
            3 => 0,
            4 => 4,
            5 => 12,
            _ => return None,
        },
        _ => return None,
    };
    Some((target & !15) | metadata)
}

#[derive(Clone, Copy)]
pub(crate) enum Variant {
    Pot(&'static Plant),
    Head(Head),
    Banner(Banner),
    Bed(Bed),
}

impl Variant {
    pub fn target(name: &str) -> Option<Self> {
        if canonical(name) == "skull" {
            Self::named("skeleton_skull")
        } else {
            Self::named(name).or_else(|| Banner::mount(canonical(name), None).map(Self::Banner))
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = canonical(name);
        Plant::named(name)
            .map(Self::Pot)
            .or_else(|| Head::named(name).map(Self::Head))
            .or_else(|| Banner::named(name).map(Self::Banner))
            .or_else(|| Bed::named(name).map(Self::Bed))
    }

    /// A generic mount target keeps an existing banner's base color.
    pub fn for_record(self, target: &str, old: Option<&Stored>) -> Self {
        if let Self::Banner(_) = self
            && let Some(Self::Banner(previous)) = old.and_then(|t| t.variant)
            && let Some(mounted) = Banner::mount(canonical(target), Some(previous))
        {
            Self::Banner(mounted)
        } else {
            self
        }
    }

    pub fn alias(self) -> Option<&'static str> {
        match self {
            Self::Pot(_) => None,
            Self::Head(_) => Some("skull"),
            Self::Banner(b) => Some(b.alias()),
            Self::Bed(_) => Some("bed"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pot(p) => p.name,
            Self::Head(h) => h.name(),
            Self::Banner(b) => b.name(),
            Self::Bed(b) => b.name(),
        }
    }

    pub fn state(self, previous: u16) -> u16 {
        match self {
            Self::Pot(_) => u16::from(pots::ID) << 4,
            Self::Head(head) => head.state(previous),
            Self::Banner(b) => b.state(previous),
            Self::Bed(_) => previous,
        }
    }

    pub fn tile(self, version: i64, old: Option<&Stored>) -> (Tags, usize) {
        match self {
            Self::Pot(p) => p.tile(version),
            Self::Head(h) => h.tile(version, old.and_then(|v| v.rotation).unwrap_or(0)),
            Self::Banner(b) => b.tile(version),
            Self::Bed(b) => b.tile(),
        }
    }

    /// List indices are stable until Pending::clean filters the old records.
    pub fn kept_index(self, old: Option<&Stored>) -> Option<u32> {
        let old = old?;
        let index = old.ordinal?.get() - 1;
        match (self, old.variant?) {
            (Self::Head(a), Self::Head(b)) if a.same_type(b) => Some(index),
            (Self::Banner(_), Self::Banner(_))
            | (Self::Bed(_), Self::Bed(_))
            | (Self::Pot(_), Self::Pot(_)) => Some(index),
            _ => None,
        }
    }

    pub fn rotation(self) -> Option<i8> {
        match self {
            Self::Head(h) => h.rotation(),
            _ => None,
        }
    }

    pub fn update_kept(self, tags: &mut Tags, version: i64) {
        match self {
            Self::Head(head) => {
                if let Some(rotation) = head.rotation() {
                    if let Some(tag) = tags.get_mut("Rot")
                        && integer(tag).is_some()
                    {
                        set_number(tag, rotation as u8);
                    } else {
                        tags.insert("Rot".into(), Value::Byte(rotation));
                    }
                }
            }
            Self::Banner(b) => b.recolor(tags),
            Self::Bed(b) => b.recolor(tags),
            Self::Pot(plant) => plant.replant(tags, version),
        }
    }
}

// Colors, rotations, pot items and their damage values all fit a signed byte.
fn set_number(tag: &mut Value, number: u8) {
    match tag {
        Value::Byte(v) => *v = number as i8,
        Value::Short(v) => *v = number.into(),
        Value::Int(v) => *v = number.into(),
        Value::Long(v) => *v = number.into(),
        _ => unreachable!("validated integer tag"),
    }
}

fn set_color(tags: &mut Tags, key: &str, color: u8) {
    set_number(tags.get_mut(key).expect("validated color"), color);
}

pub fn is_bed(state: u16) -> bool {
    state >> 4 == u16::from(beds::ID)
}

pub fn can_color_bed(state: u16, version: i64) -> bool {
    is_bed(state) && version >= beds::FIRST_COLORED
}

pub fn needs_record(name: &str) -> bool {
    matches!(
        canonical(name),
        "bed" | "skull" | "standing_banner" | "wall_banner"
    ) || Variant::named(name).is_some()
}

pub fn matches(name: &str, wanted: &str) -> bool {
    let wanted = canonical(wanted);
    name == wanted
        || match wanted {
            "skull" => Head::named(name).is_some(),
            "bed" => Bed::named(name).is_some(),
            "standing_banner" | "wall_banner" => {
                Banner::named(name).is_some_and(|b| b.alias() == wanted)
            }
            _ => false,
        }
}

pub(crate) struct Stored {
    pub variant: Option<Variant>,
    // A one-based position keeps this optional field at four bytes.
    // Implicit red beds predate bed records.
    ordinal: Option<NonZeroU32>,
    pub rotation: Option<i8>,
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

pub(crate) fn relevant(id: u16) -> bool {
    [
        beds::ID,
        pots::ID,
        heads::ID,
        banners::STANDING,
        banners::WALL,
    ]
    .map(u16::from)
    .contains(&id)
}

fn may_contain(blocks: &[i8]) -> bool {
    // Look for two or three IDs per pass using the platform's vectorized byte search.
    // Check the high bits separately if an Add array exists.
    let bytes = bytemuck::cast_slice(blocks);
    memchr::memchr3(beds::ID, pots::ID, heads::ID, bytes).is_some()
        || memchr::memchr2(banners::STANDING, banners::WALL, bytes).is_some()
}

/// Only allocate this sparse index when a bed, pot, skull or banner is present. Unknown
/// items stay distinct from empty pots and never match a vanilla name.
#[derive(Default)]
pub(crate) struct Tiles {
    records: HashMap<(i32, usize), Stored>,
    implicit_red: bool,
}

/// Only retain arrays for sections that may contain a bed, pot, skull or banner.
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
        // read is only needed for numeric chunks that contain a bed, pot, skull or banner.
        let mut root: Chunk<'_> = fastnbt::from_bytes(bytes)?;
        let version = root.version;
        let body = root.level.take().map_or(root, |level| *level);
        self.resolve(
            body.x,
            body.z,
            body.tiles.unwrap_or_default(),
            i64::from(version.or(body.version).unwrap_or_default()),
        )
    }

    fn resolve(
        &self,
        cx: Option<i32>,
        cz: Option<i32>,
        tiles: Vec<Tile<'_>>,
        version: i64,
    ) -> Result<Tiles> {
        let mut tiles_by_position = Tiles::new(version);
        for (slot, tile) in tiles.into_iter().enumerate() {
            let kind = tile.id.as_ref();
            let pot = matches!(kind, "FlowerPot" | "minecraft:flower_pot" | "flower_pot");
            let head = matches!(kind, "Skull" | "minecraft:skull" | "skull");
            let banner = matches!(kind, "Banner" | "minecraft:banner" | "banner");
            let bed = matches!(kind, "minecraft:bed" | "bed");
            let known = pot || head || banner || bed;
            let (Some(x), Some(y), Some(z)) = (tile.x, tile.y, tile.z) else {
                ensure!(!known, "missing block entity coordinate");
                continue;
            };
            if cx != Some(x >> 4) || cz != Some(z >> 4) {
                ensure!(!known, "block entity outside chunk");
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
            // relevant() has already excluded extended IDs.
            let variant = match id as u8 {
                beds::ID if bed && !tiles_by_position.implicit_red => {
                    Bed::read(&tile).map(Variant::Bed)
                }
                pots::ID if pot => Plant::read(&tile).map(Variant::Pot),
                heads::ID if head => Head::read(&tile, state).map(Variant::Head),
                banners::STANDING | banners::WALL if banner => {
                    Banner::read(&tile, state).map(Variant::Banner)
                }
                _ => None,
            };
            let entry = Stored {
                variant,
                ordinal: NonZeroU32::new(u32::try_from(slot + 1)?),
                rotation: if head {
                    tile.rotation
                        .as_ref()
                        .and_then(integer)
                        .and_then(|v| i8::try_from(v).ok())
                } else {
                    None
                },
            };
            ensure!(
                tiles_by_position
                    .records
                    .insert((y >> 4, index), entry)
                    .is_none(),
                "duplicate {} coordinates",
                match id as u8 {
                    beds::ID => "bed",
                    pots::ID => "flower pot",
                    heads::ID => "skull",
                    _ => "banner",
                }
            );
        }
        Ok(tiles_by_position)
    }
}

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "Level")]
    level: Option<Box<Self>>,
    #[serde(rename = "xPos")]
    x: Option<i32>,
    #[serde(rename = "zPos")]
    z: Option<i32>,
    #[serde(rename = "TileEntities", borrow)]
    tiles: Option<Vec<Tile<'a>>>,
}

#[derive(Deserialize)]
struct Tile<'a> {
    // Most names are ASCII slices of the input. Modified UTF-8 can
    // require an owned string. Missing and empty IDs are both unknown.
    #[serde(default, borrow)]
    id: Cow<'a, str>,
    x: Option<i32>,
    y: Option<i32>,
    z: Option<i32>,
    #[serde(rename = "Item")]
    item: Option<Value>,
    #[serde(rename = "Data")]
    data: Option<Value>,
    #[serde(rename = "Base")]
    base: Option<Value>,
    color: Option<Value>,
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
    fn new(version: i64) -> Self {
        Self {
            implicit_red: version < beds::FIRST_COLORED,
            ..Self::default()
        }
    }

    pub fn read(body: &Tags, version: i64) -> Result<Self> {
        let (Some(Value::List(sections)), Some(tiles)) =
            (body.get("Sections"), body.get("TileEntities"))
        else {
            return Ok(Self::new(version));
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
            return Ok(Self::new(version));
        }
        let coord = |key| i32::try_from(integer(body.get(key)?)?).ok();
        locations.resolve(
            coord("xPos"),
            coord("zPos"),
            fastnbt::from_value(tiles)?,
            version,
        )
    }

    pub fn at(&self, state: u16, y: Option<i32>, i: usize) -> Option<&Stored> {
        if !relevant(state >> 4) {
            return None;
        }
        if !self.records.is_empty()
            && let Some(key) = y
            && let Some(tile) = self.records.get(&(key, i))
        {
            return Some(tile);
        }
        // Older chunks have no bed records. Don't allocate one per half.
        (self.implicit_red && is_bed(state)).then_some(&beds::RED)
    }

    pub fn in_section(&self, blocks: &[i8]) -> bool {
        if !self.records.is_empty() {
            may_contain(blocks)
        } else {
            self.implicit_red && memchr::memchr(beds::ID, bytemuck::cast_slice(blocks)).is_some()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn tile_projection_borrows_plain_ids_and_decodes_modified_utf8() -> Result<()> {
        let root = nbt!({"Level":{"TileEntities":[
            {"id":"minecraft:bed"}, {"id":"mod:\u{1F333}"}, {"x":1}
        ]}});
        let bytes = fastnbt::to_bytes(&root)?;
        let chunk: Chunk<'_> = fastnbt::from_bytes(&bytes)?;
        let tiles = chunk.level.unwrap().tiles.unwrap();
        assert!(matches!(tiles[0].id, Cow::Borrowed("minecraft:bed")));
        assert_eq!(tiles[1].id, "mod:\u{1F333}");
        assert!(tiles[2].id.is_empty());
        Ok(())
    }
}
