//! Pre-flattening skulls share block ID 144. The low bits in the block
//! metadata encode mounting direction. SkullType identifies the type of head.
use super::{Tags, Tile, integer};
use fastnbt::Value;

pub(super) const ID: u8 = 144;

const NAMES: [[&str; 2]; 6] = [
    ["skeleton_skull", "skeleton_wall_skull"],
    ["wither_skeleton_skull", "wither_skeleton_wall_skull"],
    ["zombie_head", "zombie_wall_head"],
    ["player_head", "player_wall_head"],
    ["creeper_head", "creeper_wall_head"],
    ["dragon_head", "dragon_wall_head"],
];

#[derive(Clone, Copy)]
pub(crate) struct Head {
    kind: usize,
    pub(crate) wall: bool,
    // Requested direction only. Floor rotation is stored in Rot, wall
    // facing in the metadata. A plain name inherits the old orientation.
    orientation: Option<u16>,
}

impl Head {
    pub(super) fn read(tile: &Tile, state: u16) -> Option<Self> {
        let kind = usize::try_from(integer(tile.skull_type.as_ref()?)?).ok()?;
        NAMES.get(kind)?;
        let wall = match state & 7 {
            0 | 1 => false,
            2..=5 => true,
            _ => return None,
        };
        Some(Self {
            kind,
            wall,
            orientation: None,
        })
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        if !name.ends_with("_head") && !name.ends_with("_skull") {
            return None;
        }
        let wall = name.contains("_wall_");
        let kind = NAMES
            .iter()
            .position(|pair| pair[usize::from(wall)] == name)?;
        Some(Self {
            kind,
            wall,
            orientation: None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        NAMES[self.kind][usize::from(self.wall)]
    }

    pub(super) fn same_type(self, old: Self) -> bool {
        self.kind == old.kind
    }

    pub(crate) fn oriented(self, value: u16) -> Self {
        Self {
            orientation: Some(value),
            ..self
        }
    }

    pub(super) fn rotation(self) -> Option<i8> {
        self.orientation.filter(|_| !self.wall).map(|r| r as i8)
    }

    pub(crate) fn state(self, previous: u16) -> u16 {
        let id = u16::from(ID) << 4;
        let old = (previous & !15 == id).then_some(previous & 15);
        let facing = old.map(|meta| meta & 7);
        let direction = if self.wall {
            self.orientation
                .or_else(|| facing.filter(|f| (2..=5).contains(f)))
                .unwrap_or(2)
        } else {
            facing.filter(|&f| f <= 1).unwrap_or(1)
        };
        // Only another skull can supply the no-drop flag.
        id | (old.unwrap_or(0) & 8) | direction
    }

    pub(super) fn tile(self, version: i64, rotation: i8) -> (Tags, usize) {
        let id = if version >= 704 {
            "minecraft:skull"
        } else {
            "Skull"
        };
        let tags = Tags::from([
            ("id".into(), Value::String(id.into())),
            ("SkullType".into(), Value::Byte(self.kind as i8)),
            (
                "Rot".into(),
                Value::Byte(self.rotation().unwrap_or(rotation)),
            ),
        ]);
        (tags, 128)
    }
}
