//! Keep compatible container payloads at their original positions. Track
//! the target once per position so simultaneous swaps cannot retag twice.
use super::{Affected, Point};
use fastnbt::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Container {
    Chest,
    TrappedChest,
    Dispenser,
    Dropper,
}

#[derive(Default)]
pub(super) struct ContainerChanges(BTreeMap<Container, Affected>);

impl ContainerChanges {
    pub(super) fn mark(
        &mut self,
        y: i32,
        i: usize,
        target: Container,
        uniform: bool,
        version: i64,
    ) {
        // Both kinds of chest used a shared block entity until the 1624 migration.
        if version < 1624 && matches!(target, Container::Chest | Container::TrappedChest) {
            return;
        }
        let sites = self.0.entry(target).or_default();
        let bits = sites.0.entry(y).or_insert_with(|| [0; 64]);
        if uniform {
            bits.fill(u64::MAX);
        } else {
            bits[i / 64] |= 1 << (i % 64);
        }
    }

    pub(super) fn update(&self, chunk: Point, x: i32, y: i32, z: i32, rec: &mut Value) {
        if self.0.is_empty() {
            return;
        }
        let Value::Compound(t) = rec else { return };
        let Some(Value::String(id)) = t.get_mut("id") else {
            return;
        };
        // Match the source block entity as well as the physical block.
        // Keep the pre-1.11 spelling in chunks that still use it.
        let (target, new_id) = match id.as_str() {
            "minecraft:chest" | "chest" => (Container::TrappedChest, "minecraft:trapped_chest"),
            "minecraft:trapped_chest" | "trapped_chest" => (Container::Chest, "minecraft:chest"),
            "minecraft:dispenser" | "dispenser" => (Container::Dropper, "minecraft:dropper"),
            "minecraft:dropper" | "dropper" => (Container::Dispenser, "minecraft:dispenser"),
            "Trap" => (Container::Dropper, "Dropper"),
            "Dropper" => (Container::Dispenser, "Trap"),
            _ => return,
        };
        if self
            .0
            .get(&target)
            .is_some_and(|sites| sites.hit(chunk, x, y, z))
        {
            new_id.clone_into(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Records, Replacements, States, name, properties};
    use super::*;
    use fastnbt::{LongArray, nbt};

    #[test]
    fn numeric_devices_redirect_only_valid_vanilla_updates() -> anyhow::Result<()> {
        let mut blocks = vec![0i8; 4096];
        let dropper = 158_u8 as i8;
        // Active east, idle west, extended dispenser, reserved dropper facing.
        blocks[..4].copy_from_slice(&[23, dropper, 23, dropper]);
        let mut data = vec![0i8; 2048];
        data[..2].copy_from_slice(&[0x4d, 0x62]);
        let mut add = vec![0i8; 2048];
        add[1] = 1;
        let bytes = |v| Value::ByteArray(fastnbt::ByteArray::new(v));
        let tile = |x: i32, id: &str| {
            nbt!({"x":x,"y":0,"z":0,"id":id,
            "Items":[{"Slot":8i8,"Count":4i8,"id":"minecraft:diamond"}],"Lock":"工具"})
        };
        let tick = |x: i32, i: i32| nbt!({"x":x,"y":0,"z":0,"i":i,"t":3,"p":0});
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":bytes(blocks.clone()),"Data":bytes(data.clone()),"Add":bytes(add.clone())}],
            "TileEntities":[tile(0,"Trap"),tile(1,"Dropper"),tile(2,"Trap"),tile(3,"Dropper")],
            "TileTicks":[tick(0,23),tick(1,158),tick(2,23),tick(3,158),tick(0,158)]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse("dispenser=dropper,dropper=dispenser")?;
        assert!(rules.replace(&mut body, 0, (0, 0), true, &mut Records::default(), None)?);
        blocks.swap(0, 1);
        assert_eq!(
            body["Sections"],
            nbt!([{"Y":0i8,"Blocks":bytes(blocks),"Data":bytes(data),"Add":bytes(add)}])
        );
        assert_eq!(
            body["TileEntities"],
            nbt!([
                tile(0, "Dropper"),
                tile(1, "Trap"),
                tile(2, "Trap"),
                tile(3, "Dropper")
            ])
        );
        assert_eq!(
            body["TileTicks"],
            nbt!([tick(0, 158), tick(1, 23), tick(2, 23), tick(3, 158)])
        );
        Ok(())
    }

    #[test]
    fn uniform_dispenser_conversion_checks_ticks_and_tile_ids_at_negative_positions()
    -> anyhow::Result<()> {
        let tile = |x: i32, id: &str| {
            nbt!({"x":x,"y":-1,"z":15,"id":id,"LootTable":"minecraft:chests/simple_dungeon",
            "LootTableSeed":1234i64})
        };
        let tick = |x: i32, id: &str| nbt!({"x":x,"y":-1,"z":15,"i":id,"p":1,"t":9});
        let source = "minecraft:dispenser";
        let target = "minecraft:dropper";
        let props = nbt!({"facing":"up","triggered":"true"});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":source,"Properties":props.clone()}]}}],
            "block_entities":[tile(-1,source),tile(-2,"mod:dispenser"),tile(0,source)],
            "block_ticks":[tick(-1,source),tick(-1,target),tick(-1,"mod:dispenser"),tick(0,source)]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse("dispenser=dropper")?;
        assert!(rules.replace(
            &mut body,
            3465,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(
            body["sections"],
            nbt!([{"Y":-1i8,"block_states":{"palette":[{"Name":target,"Properties":props}]}}])
        );
        assert_eq!(
            body["block_entities"],
            nbt!([tile(-1, target), tile(-2, "mod:dispenser"), tile(0, source)])
        );
        assert_eq!(
            body["block_ticks"],
            nbt!([tick(-1, target), tick(0, source)])
        );
        Ok(())
    }

    #[test]
    fn explicit_device_state_and_inventory_override_defaults_independently() -> anyhow::Result<()> {
        let mut words = vec![0i64; 256];
        words[0] = 1;
        let Value::Compound(original) = nbt!({
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:air"},
                {"Name":"minecraft:dropper","Properties":{"facing":"up","triggered":"true"}}],
                "data":LongArray::new(words)}}],
            "block_entities":[{"id":"minecraft:dropper","x":0,"y":0,"z":0,"Lock":"old"}],
            "block_ticks":[{"x":0,"y":0,"z":0,"i":"minecraft:dropper","t":7,"p":0}]
        }) else {
            unreachable!()
        };
        let mut body = original.clone();
        let rules = Replacements::parse(
            "dropper={Name:'minecraft:dispenser',Properties:{facing:'west',triggered:'false'}}",
        )?;
        assert!(rules.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(
            body["block_entities"],
            nbt!([{"id":"minecraft:dispenser","x":0,"y":0,"z":0,"Lock":"old"}])
        );
        assert_eq!(body["block_ticks"], Value::List(Vec::new()));
        let mut body = original;
        let rules = Replacements::parse("dropper=dispenser;{id:'minecraft:dispenser',Lock:'new'}")?;
        assert!(rules.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(
            body["block_entities"],
            nbt!([{"id":"minecraft:dispenser","x":0,"y":0,"z":0,"Lock":"new"}])
        );
        Ok(())
    }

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
