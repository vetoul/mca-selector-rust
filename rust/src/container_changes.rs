//! Keep compatible container payloads at their original positions. Track
//! both ends of a swap so cycles cannot retag the same record twice.
use super::{Affected, Point};
use fastnbt::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Container {
    Chest,
    TrappedChest,
    Dispenser,
    Dropper,
    Furnace,
    BlastFurnace,
    Smoker,
}

pub(super) fn is_chest(id: &str) -> bool {
    matches!(
        Container::block(id),
        Some(Container::Chest | Container::TrappedChest)
    )
}

impl Container {
    fn block(id: &str) -> Option<Self> {
        Some(match id {
            "minecraft:chest" => Self::Chest,
            "minecraft:trapped_chest" => Self::TrappedChest,
            "minecraft:dispenser" => Self::Dispenser,
            "minecraft:dropper" => Self::Dropper,
            "minecraft:furnace" => Self::Furnace,
            "minecraft:blast_furnace" => Self::BlastFurnace,
            "minecraft:smoker" => Self::Smoker,
            // Wax and oxidation change the block, but the entity is a chest.
            _ if id.ends_with("copper_chest") && crate::heights::known_block(id) => Self::Chest,
            _ => return None,
        })
    }

    fn id(self) -> &'static str {
        match self {
            Self::Chest => "minecraft:chest",
            Self::TrappedChest => "minecraft:trapped_chest",
            Self::Dispenser => "minecraft:dispenser",
            Self::Dropper => "minecraft:dropper",
            Self::Furnace => "minecraft:furnace",
            Self::BlastFurnace => "minecraft:blast_furnace",
            Self::Smoker => "minecraft:smoker",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ContainerChange {
    source: Container,
    target: Container,
}

impl ContainerChange {
    pub(super) fn between(from: &str, to: &str) -> Option<Self> {
        use Container::*;
        let source = Container::block(from)?;
        let target = Container::block(to)?;
        match (source, target) {
            (Chest | TrappedChest, Chest | TrappedChest)
            | (Dispenser | Dropper, Dispenser | Dropper)
            | (Furnace | BlastFurnace | Smoker, Furnace | BlastFurnace | Smoker) => {
                Some(Self { source, target })
            }
            _ => None,
        }
    }

    fn replacement(self, id: &str) -> Option<&'static str> {
        // Pre-1.11 records use the original, case-sensitive device names.
        match (self.source, id) {
            (Container::Dispenser, "Trap") => Some("Dropper"),
            (Container::Dropper, "Dropper") => Some("Trap"),
            _ if self.source.id() == id
                || self.source.id().strip_prefix("minecraft:") == Some(id) =>
            {
                Some(self.target.id())
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct ContainerChanges(BTreeMap<ContainerChange, Affected>);

impl ContainerChanges {
    pub(super) fn mark(
        &mut self,
        y: i32,
        i: usize,
        change: ContainerChange,
        uniform: bool,
        version: i64,
    ) {
        // Both kinds of chest used a shared block entity until the 1624 migration.
        if change.source == change.target
            || (version < 1624
                && matches!(change.target, Container::Chest | Container::TrappedChest))
        {
            return;
        }
        let sites = self.0.entry(change).or_default();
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
        for (change, sites) in &self.0 {
            if sites.hit(chunk, x, y, z) {
                if let Some(new_id) = change.replacement(id) {
                    new_id.clone_into(id);
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Records, Replacements, States, name, properties};
    use super::*;
    use fastnbt::{LongArray, nbt};

    #[test]
    fn furnace_cycle_preserves_payloads_and_only_retags_the_matching_record() -> anyhow::Result<()>
    {
        let rules =
            Replacements::parse("furnace=smoker,smoker=blast_furnace,blast_furnace=furnace")?;
        let tile = |x: i32, id: &str| {
            nbt!({"x":x,"y":0,"z":0,"id":id,"CookTime":12i16,"BurnTime":37i16,
            "Items":[{"Slot":2i8,"id":"minecraft:diamond","Count":x+1}],
            "RecipesUsed":{"minecraft:iron_ingot":7},"custom":{"note":"銅"}})
        };
        let state = |name: &str| nbt!({"Name":name,"Properties":{"facing":"south","lit":"true"}});
        let mut words = vec![0_i64; 256];
        // Three normal records, one foreign record and one mismatched vanilla ID.
        words[0] = 0x21321;
        let data = Value::LongArray(LongArray::new(words));
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:air"},
                state("minecraft:furnace"),state("minecraft:smoker"),state("minecraft:blast_furnace")],
                "data":data}}],
            "block_entities":[tile(2,"minecraft:blast_furnace"),tile(1,"smoker"),tile(0,"minecraft:furnace"),
                tile(3,"mod:furnace"),tile(4,"minecraft:furnace")]
        }) else {
            unreachable!()
        };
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
            nbt!([
                tile(2, "minecraft:furnace"),
                tile(1, "minecraft:blast_furnace"),
                tile(0, "minecraft:smoker"),
                tile(3, "mod:furnace"),
                tile(4, "minecraft:furnace")
            ])
        );
        Ok(())
    }

    #[test]
    fn copper_chest_pairs_preserve_loot_and_use_the_shared_chest_id() -> anyhow::Result<()> {
        let props = nbt!({"facing":"east","waterlogged":"true","type":"left"});
        let tile = |id: &str| {
            nbt!({"x":-1,"y":-3,"z":-15,"id":id,"LootTable":"minecraft:chests/ancient_city",
                "LootTableSeed":42i64,"components":{"example:tag":"keep"}})
        };
        let state = |name: &str| nbt!({"Y":-1i8,"block_states":{"palette":[{"Name":name,"Properties":props.clone()}]}});
        let mut from = "minecraft:chest";
        let Value::Compound(mut body) = nbt!({
            "sections":[state(from)],"block_entities":[tile(from)]
        }) else {
            unreachable!()
        };
        for to in [
            "minecraft:copper_chest",
            "minecraft:waxed_oxidized_copper_chest",
            "minecraft:trapped_chest",
            "minecraft:weathered_copper_chest",
            "minecraft:chest",
        ] {
            let rules = Replacements::parse(&format!("{from}={to}"))?;
            assert!(rules.replace(
                &mut body,
                4554,
                (-1, -1),
                false,
                &mut Records::default(),
                None
            )?);
            let id = if to == "minecraft:trapped_chest" {
                to
            } else {
                "minecraft:chest"
            };
            assert_eq!(body["sections"], nbt!([state(to)]));
            assert_eq!(body["block_entities"], nbt!([tile(id)]));
            from = to;
        }
        Ok(())
    }

    #[test]
    fn storage_overrides_change_only_the_requested_state_or_entity() -> anyhow::Result<()> {
        for (from, to, original_id, target_id) in [
            ("trapped_chest", "copper_chest", "trapped_chest", "chest"),
            ("copper_chest", "waxed_copper_chest", "chest", "chest"),
            ("furnace", "smoker", "furnace", "smoker"),
            ("acacia_shelf", "oak_shelf", "shelf", "shelf"),
            ("campfire", "soul_campfire", "campfire", "campfire"),
            ("bee_nest", "beehive", "beehive", "beehive"),
            (
                "copper_golem_statue",
                "oxidized_copper_golem_statue",
                "copper_golem_statue",
                "copper_golem_statue",
            ),
        ] {
            for reset in [false, true] {
                let mut words = vec![0_i64; 256];
                words[0] = 1;
                let source = format!("minecraft:{from}");
                let entity = |id: &str, label: &str| nbt!({"x":0,"y":0,"z":0,"id":format!("minecraft:{id}"),"label":label});
                let Value::Compound(mut body) = nbt!({
                    "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:air"},
                        {"Name":source,"Properties":{"facing":"south"}}],
                        "data":LongArray::new(words)}}],
                    "block_entities":[entity(original_id,"saved")]
                }) else {
                    unreachable!()
                };
                let replacement = if reset {
                    format!("{from}={to};{{id:'minecraft:{target_id}',label:'new'}}")
                } else {
                    format!("{from}={{Name:'minecraft:{to}',Properties:{{facing:'east'}}}}")
                };
                assert!(Replacements::parse(&replacement)?.replace(
                    &mut body,
                    4554,
                    (0, 0),
                    false,
                    &mut Records::default(),
                    None,
                )?);
                let tile = entity(target_id, if reset { "new" } else { "saved" });
                assert_eq!(body["block_entities"], nbt!([tile]), "{replacement}");
                let Value::List(sections) = &body["sections"] else {
                    unreachable!()
                };
                let Value::Compound(section) = &sections[0] else {
                    unreachable!()
                };
                let states = States::read(section)?.unwrap();
                let state = &states.palette[states.index(0)?];
                let facing = if reset { "south" } else { "east" };
                assert_eq!(
                    properties(state),
                    Some(&nbt!({"facing":facing})),
                    "{replacement}"
                );
            }
        }
        Ok(())
    }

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
        blocks[..6].copy_from_slice(&[54, 146_u8 as i8, 54, 146_u8 as i8, 54, 146_u8 as i8]);
        let mut metadata = vec![0_i8; 2048];
        metadata[..3].copy_from_slice(&[0x45, 0x23, 0x10]);
        let mut add = vec![0_i8; 2048];
        add[1] = 0x11;
        let array = |raw| Value::ByteArray(fastnbt::ByteArray::new(raw));
        let tiles = Value::List((0..6).map(|x| nbt!({
            "id":"Chest","x":x,"y":0,"z":0,"Items":[{"Slot":1i8,"Count":9i8,"id":"minecraft:iron_ingot"}]
        })).collect());
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":array(blocks.clone()),"Data":array(metadata.clone()),"Add":array(add.clone())}],
            "TileEntities":tiles.clone(),
        }) else {
            unreachable!()
        };
        let rule =
            Replacements::parse("chest=trapped_chest,trapped_chest=chest,oak_stairs=brick_stairs")?;
        assert!(rule.replace(&mut body, 0, (0, 0), true, &mut Records::default(), None)?);
        blocks.swap(0, 1);
        blocks.swap(4, 5);
        metadata[2] = 0x22; // 1.12 reads chest facings 0 and 1 as north.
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
