//! Block-state transitions for named palettes. Only known vanilla pairs
//! share a block entity. A suffix alone cannot establish compatibility.
use super::{Tags, properties};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;

#[derive(Clone, Copy, PartialEq)]
enum Family<'a> {
    Shulker,
    Bed,
    Banner,
    Sign,
    HangingSign,
    Head(&'a str),
}

fn family(id: &str) -> Option<(Family<'_>, bool)> {
    let name = id.strip_prefix("minecraft:")?;
    let kind = if name == "shulker_box" || name.ends_with("_shulker_box") {
        Family::Shulker
    } else if name.ends_with("_bed")
        && matches!(super::Variant::named(name), Some(super::Variant::Bed(_)))
    {
        Family::Bed
    } else if name.ends_with("_banner") {
        Family::Banner
    } else if name.ends_with("_hanging_sign") {
        Family::HangingSign
    } else if name == "sign" || name.ends_with("_sign") {
        Family::Sign
    } else {
        let stem = name
            .strip_suffix("_head")
            .or_else(|| name.strip_suffix("_skull"))?;
        Family::Head(stem.strip_suffix("_wall").unwrap_or(stem))
    };
    let wall = name == "wall_sign" || name.contains("_wall_");
    crate::heights::known_block(id).then_some((kind, wall))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BlockChange {
    Same,
    Compatible,
    Mount { wall: bool, hanging: bool },
    Replace,
}

impl BlockChange {
    pub(super) fn between(from: &str, to: &str) -> Self {
        if from == to {
            return Self::Same;
        }
        if let Some((kind, was_wall)) = family(from)
            && let Some((target, wall)) = family(to)
            && kind == target
        {
            if wall == was_wall {
                return Self::Compatible;
            }
            return Self::Mount {
                wall,
                hanging: kind == Family::HangingSign,
            };
        }
        Self::Replace
    }

    pub(super) fn inherited(self, original: &Value) -> Result<Option<Value>> {
        let Self::Mount { wall, hanging } = self else {
            return Ok(match self {
                Self::Compatible => properties(original).cloned(),
                _ => None,
            });
        };
        let mut props = match properties(original) {
            None => Tags::new(),
            Some(Value::Compound(t)) => t.clone(),
            _ => anyhow::bail!("invalid properties for a change of mount"),
        };
        // Numeric and named rotations both count clockwise from south.
        const DIRECTIONS: [&str; 4] = ["south", "west", "north", "east"];
        if wall {
            let rotation = match props.remove("rotation") {
                Some(value) => value
                    .as_str()
                    .and_then(|s| s.parse::<usize>().ok())
                    .context("invalid rotation for a change of mount")?,
                None => 0,
            };
            ensure!(rotation < 16, "rotation must be between 0 and 15");
            let facing = DIRECTIONS[(rotation + 2) / 4 % 4];
            props.insert("facing".into(), Value::String(facing.into()));
            if hanging {
                props.remove("attached");
            }
        } else {
            let facing = props.remove("facing");
            let facing = match &facing {
                Some(value) => value.as_str().context("invalid wall facing")?,
                None => "north",
            };
            let index = DIRECTIONS
                .iter()
                .position(|&d| facing == d)
                .context("invalid wall facing")?;
            props.insert("rotation".into(), Value::String((index * 4).to_string()));
            if hanging {
                props.insert("attached".into(), Value::String("false".into()));
            }
        }
        Ok(Some(Value::Compound(props)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn only_matching_vanilla_families_share_data() {
        for (a, b) in [
            ("minecraft:oak_sign", "mod:oak_sign"),
            ("minecraft:unknown_sign", "minecraft:birch_sign"),
            ("minecraft:oak_sign", "minecraft:oak_hanging_sign"),
            ("minecraft:oak_wall_sign", "minecraft:blue_wall_banner"),
            ("minecraft:player_head", "minecraft:dragon_wall_head"),
            ("minecraft:piston_head", "minecraft:player_head"),
            ("minecraft:straw_bed", "minecraft:white_bed"),
            ("minecraft:red_bed", "minecraft:red_banner"),
            ("minecraft:shulker_box", "minecraft:fake_shulker_box"),
        ] {
            assert_eq!(
                BlockChange::between(a, b),
                BlockChange::Replace,
                "{a} to {b}"
            );
        }
        for (a, b) in [
            ("sign", "wall_sign"),
            ("cherry_sign", "oak_wall_sign"),
            ("black_banner", "white_wall_banner"),
            ("player_head", "player_wall_head"),
            ("wither_skeleton_skull", "wither_skeleton_wall_skull"),
        ] {
            let change = BlockChange::between(&format!("minecraft:{a}"), &format!("minecraft:{b}"));
            assert_eq!(
                change,
                BlockChange::Mount {
                    wall: true,
                    hanging: false
                }
            );
        }
    }

    #[test]
    fn malformed_mounts_cannot_silently_choose_a_direction() {
        let to_wall = BlockChange::between("minecraft:oak_sign", "minecraft:oak_wall_sign");
        let standing = BlockChange::between("minecraft:oak_wall_sign", "minecraft:oak_sign");
        for props in [nbt!({"rotation":"16"}), nbt!({"rotation":0}), nbt!("bad")] {
            assert!(to_wall.inherited(&nbt!({"Properties":props})).is_err());
        }
        assert!(
            standing
                .inherited(&nbt!({"properties":{"facing":"up"}}))
                .is_err()
        );
    }
}
