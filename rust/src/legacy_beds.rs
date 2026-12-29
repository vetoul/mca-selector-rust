//! Bed halves share block ID 26. From 17w15a until flattening each
//! half stores its own wool color, in the opposite order to banner dyes.
use super::{Stored, Tags, Tile, Variant, integer};
use fastnbt::Value;

pub(super) const ID: u8 = 26;
pub(super) const FIRST_COLORED: i64 = 1125;
pub(super) const RED: Stored = Stored {
    variant: Some(Variant::Bed(Bed(14))),
    ordinal: None,
    rotation: None,
};

const NAMES: [&str; 16] = [
    "white_bed",
    "orange_bed",
    "magenta_bed",
    "light_blue_bed",
    "yellow_bed",
    "lime_bed",
    "pink_bed",
    "gray_bed",
    "light_gray_bed",
    "cyan_bed",
    "purple_bed",
    "blue_bed",
    "brown_bed",
    "green_bed",
    "red_bed",
    "black_bed",
];

/// The head stores occupancy in bit 2. The foot derives it from the
/// adjacent head at runtime and must keep its exact metadata.
#[derive(Clone, Copy)]
pub(crate) struct Occupancy(bool);

impl Occupancy {
    pub(crate) fn parse(from: &str, to: &str, props: Option<&Value>) -> Option<Self> {
        let Value::Compound(props) = props? else {
            return None;
        };
        let is_bed = |name: &str| {
            let name = super::canonical(name);
            name == "bed" || Bed::named(name).is_some()
        };
        if props.len() != 1 || !is_bed(from) || !is_bed(to) {
            return None;
        }
        props.get("occupied")?.as_str()?.parse().ok().map(Self)
    }

    pub(crate) fn apply(self, state: u16) -> u16 {
        debug_assert!(super::is_bed(state));
        if state & 8 == 0 {
            state
        } else {
            (state & !4) | (u16::from(self.0) << 2)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Bed(u8);

impl Bed {
    pub(super) fn read(tile: &Tile) -> Option<Self> {
        let color = u8::try_from(integer(tile.color.as_ref()?)?).ok()?;
        NAMES.get(usize::from(color))?;
        Some(Self(color))
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        name.strip_suffix("_bed")?;
        NAMES.iter().position(|&n| n == name).map(|i| Self(i as u8))
    }

    pub(super) fn name(self) -> &'static str {
        NAMES[usize::from(self.0)]
    }

    pub(super) fn tile(self) -> (Tags, usize) {
        (
            Tags::from([
                ("id".into(), Value::String("minecraft:bed".into())),
                ("color".into(), Value::Int(self.0.into())),
            ]),
            128,
        )
    }

    pub(super) fn recolor(self, tags: &mut Tags) {
        super::set_color(tags, "color", self.0);
    }
}
