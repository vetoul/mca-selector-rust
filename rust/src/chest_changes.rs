//! Preserve vanilla inventories when converting between regular and trapped chests.
use super::{Affected, Point};
use fastnbt::Value;

// Prior to Minecraft's DataVersion 1624 migration, both blocks used the
// same chest entity. In newer saves, track each destination by position
// so simultaneous swaps never rename a record twice.
#[derive(Default)]
pub(super) struct ChestChanges {
    plain: Affected,
    trapped: Affected,
}

impl ChestChanges {
    pub(super) fn mark(&mut self, y: i32, i: usize, trapped: bool, uniform: bool) {
        let target = if trapped {
            &mut self.trapped
        } else {
            &mut self.plain
        };
        let bits = target.0.entry(y).or_insert_with(|| [0; 64]);
        if uniform {
            bits.fill(u64::MAX);
        } else {
            bits[i / 64] |= 1 << (i % 64);
        }
    }

    pub(super) fn update(&self, chunk: Point, x: i32, y: i32, z: i32, rec: &mut Value) {
        if self.plain.is_empty() && self.trapped.is_empty() {
            return;
        }
        let Value::Compound(t) = rec else { return };
        let Some(Value::String(id)) = t.get_mut("id") else {
            return;
        };
        let target = match id.as_str() {
            "minecraft:chest" | "chest" if self.trapped.hit(chunk, x, y, z) => {
                "minecraft:trapped_chest"
            }
            "minecraft:trapped_chest" | "trapped_chest" if self.plain.hit(chunk, x, y, z) => {
                "minecraft:chest"
            }
            _ => return,
        };
        target.clone_into(id);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Records, Replacements, States, name, properties};
    use super::*;
    use fastnbt::{LongArray, nbt};

    #[test]
    fn numeric_chests_keep_metadata_without_touching_extended_ids() -> anyhow::Result<()> {
        let mut blocks = vec![0i8; 4096];
        blocks[..4].copy_from_slice(&[54, 146_u8 as i8, 54, 146_u8 as i8]);
        let mut metadata = vec![0_i8; 2048];
        metadata[..2].copy_from_slice(&[0x45, 0x23]);
        let mut add = vec![0_i8; 2048];
        add[1] = 0x11;
        let array = |raw| Value::ByteArray(fastnbt::ByteArray::new(raw));
        let tiles = Value::List((0..4).map(|x| nbt!({
            "id":"Chest","x":x,"y":0,"z":0,"Items":[{"Slot":1i8,"Count":9i8,"id":"minecraft:iron_ingot"}]
        })).collect());
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":array(blocks.clone()),"Data":array(metadata.clone()),"Add":array(add.clone())}],
            "TileEntities":tiles.clone(),
        }) else {
            unreachable!()
        };
        let rule = Replacements::parse("chest=trapped_chest,trapped_chest=chest")?;
        assert!(rule.replace(&mut body, 0, (0, 0), true, &mut Records::default(), None)?);
        blocks.swap(0, 1);
        assert_eq!(body["TileEntities"], tiles);
        assert_eq!(
            body["Sections"],
            nbt!([{"Y":0i8,"Blocks":array(blocks),"Data":array(metadata),"Add":array(add)}])
        );
        Ok(())
    }

    #[test]
    fn uniform_chests_keep_inventories_in_negative_sections() -> anyhow::Result<()> {
        let tile = nbt!({"id":"minecraft:chest","x":-1,"y":-1,"z":15,
            "Items":[{"Slot":9i8,"Count":37i8,"id":"minecraft:diamond"}]});
        let custom = nbt!({"id":"mod:chest","x":-16,"y":-16,"z":0,"custom":123i64});
        let other = nbt!({"id":"minecraft:chest","x":0,"y":-1,"z":15});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{
                "id":"minecraft:chest","properties":{"facing":"east","type":"right","waterlogged":"true"}
            }]}}],
            "block_entities":[tile.clone(),custom.clone(),other.clone()],
            "block_ticks":[tile.clone(),other.clone()]
        }) else {
            unreachable!()
        };
        let original = body["block_entities"].clone();
        for (rule, target) in [
            ("chest=trapped_chest", "minecraft:trapped_chest"),
            ("trapped_chest=chest", "minecraft:chest"),
        ] {
            assert!(Replacements::parse(rule)?.replace(
                &mut body,
                5000,
                (-1, 0),
                false,
                &mut Records::default(),
                None
            )?);
            let mut expected = tile.clone();
            let Value::Compound(t) = &mut expected else {
                unreachable!()
            };
            t.insert("id".into(), Value::String(target.into()));
            assert_eq!(
                body["block_entities"],
                nbt!([expected, custom.clone(), other.clone()])
            );
            assert_eq!(body["block_ticks"], nbt!([other.clone()]));
        }
        assert_eq!(body["block_entities"], original);
        Ok(())
    }

    #[test]
    fn simultaneous_chest_swaps_retag_only_after_the_entity_id_split() -> anyhow::Result<()> {
        let rule = Replacements::parse("chest=trapped_chest,trapped_chest=chest")?;
        for version in [1519, 1623, 1624, 1631, 2730] {
            let mut indices = vec![0_i64; 256];
            indices[0] = 0x21;
            let indices = Value::LongArray(LongArray::new(indices));
            let a = "minecraft:chest";
            let b = "minecraft:trapped_chest";
            let old = if version >= 1624 { b } else { a };
            let props = nbt!({"facing":"east","type":"single","waterlogged":"false"});
            let Value::Compound(mut body) = nbt!({
                "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:air"},
                    {"Name":a,"Properties":props.clone()},{"Name":b,"Properties":props.clone()}],
                    "BlockStates":indices}],
                "TileEntities":[{"id":a,"x":0,"y":0,"z":0,"label":"A"},
                                {"id":old,"x":1,"y":0,"z":0,"label":"B"}]
            }) else {
                unreachable!()
            };
            assert!(rule.replace(
                &mut body,
                version,
                (0, 0),
                true,
                &mut Records::default(),
                None
            )?);
            let Value::List(sections) = &body["Sections"] else {
                unreachable!()
            };
            let Value::Compound(section) = &sections[0] else {
                unreachable!()
            };
            let states = States::read(section)?.unwrap();
            for (i, id) in [b, a].into_iter().enumerate() {
                let state = &states.palette[states.index(i)?];
                assert_eq!(name(state), Some(id));
                assert_eq!(properties(state), Some(&props));
            }
            assert_eq!(
                body["TileEntities"],
                nbt!([{"id":old,"x":0,"y":0,"z":0,"label":"A"},
                                                  {"id":a,"x":1,"y":0,"z":0,"label":"B"}])
            );
        }
        Ok(())
    }
}
