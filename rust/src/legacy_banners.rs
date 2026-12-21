//! Banner color lives in the block entity. Both numeric block IDs use
//! dye damage order (black first), independent of rotation or facing.
use super::{Tags, Tile, integer};
use fastnbt::Value;

pub(super) const STANDING: u8 = 176;
pub(super) const WALL: u8 = 177;

macro_rules! variants {
    ($($color:literal),*) => {
        [$( [concat!($color, "_banner"), concat!($color, "_wall_banner")] ),*]
    };
}

const NAMES: [[&str; 2]; 16] = variants!(
    "black",
    "red",
    "green",
    "brown",
    "blue",
    "purple",
    "cyan",
    "light_gray",
    "gray",
    "pink",
    "lime",
    "yellow",
    "light_blue",
    "magenta",
    "orange",
    "white"
);

#[derive(Clone, Copy)]
pub(crate) struct Banner {
    base: u8,
    wall: bool,
}

impl Banner {
    pub(super) fn read(tile: &Tile, state: u16) -> Option<Self> {
        let wall = state >> 4 == u16::from(WALL);
        if wall && !(2..=5).contains(&(state & 15)) {
            return None;
        }
        let base = u8::try_from(integer(tile.base.as_ref()?)?).ok()?;
        NAMES.get(usize::from(base))?;
        Some(Self { base, wall })
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        if !name.ends_with("_banner") {
            return None;
        }
        let wall = name.ends_with("_wall_banner");
        let index = NAMES
            .iter()
            .position(|names| names[usize::from(wall)] == name)?;
        Some(Self {
            base: index as u8,
            wall,
        })
    }

    pub(super) fn mount(name: &str, old: Option<Self>) -> Option<Self> {
        let wall = match name {
            "standing_banner" => false,
            "wall_banner" => true,
            _ => return None,
        };
        Some(Self {
            base: old.map_or(15, |b| b.base),
            wall,
        })
    }

    pub(super) fn name(self) -> &'static str {
        NAMES[usize::from(self.base)][usize::from(self.wall)]
    }

    pub(super) fn alias(self) -> &'static str {
        if self.wall {
            "wall_banner"
        } else {
            "standing_banner"
        }
    }

    pub(super) fn state(self, previous: u16) -> u16 {
        let id = if self.wall { WALL } else { STANDING };
        let block = u16::from(id) << 4;
        if previous & !15 == block && (!self.wall || (2..=5).contains(&(previous & 15))) {
            previous
        } else {
            block | if self.wall { 2 } else { 0 }
        }
    }

    pub(super) fn tile(self, version: i64) -> (Tags, usize) {
        let id = if version >= 704 {
            "minecraft:banner"
        } else {
            "Banner"
        };
        (
            Tags::from([
                ("id".into(), Value::String(id.into())),
                ("Base".into(), Value::Int(self.base.into())),
            ]),
            128,
        )
    }

    pub(super) fn recolor(self, tags: &mut Tags) {
        // Keeping the original compound in its list preserves pattern order,
        // custom fields and element declarations inside nested empty lists.
        match tags.get_mut("Base") {
            Some(Value::Byte(v)) => *v = self.base as i8,
            Some(Value::Short(v)) => *v = self.base.into(),
            Some(Value::Int(v)) => *v = self.base.into(),
            Some(Value::Long(v)) => *v = self.base.into(),
            _ => unreachable!("only a known numeric banner can be recolored"),
        }
    }
}
