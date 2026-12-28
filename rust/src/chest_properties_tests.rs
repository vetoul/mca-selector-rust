use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{Value, nbt};

#[test]
fn water_edits_keep_the_facing_and_half_across_materials() -> Result<()> {
    for (from, to) in [
        ("chest", "chest"),
        ("chest", "trapped_chest"),
        ("trapped_chest", "copper_chest"),
        ("oxidized_copper_chest", "waxed_oxidized_copper_chest"),
        ("waxed_copper_chest", "chest"),
    ] {
        let rules = Replacements::parse(&format!(
            "{from}={{Name:{to},Properties:{{waterlogged:'false'}}}}"
        ))?;
        let id = format!("minecraft:{from}");
        let rule = &rules.named[&id];
        for half in ["single", "left", "right"] {
            let old = nbt!({"facing":"east","type":half,"waterlogged":"true","extra":"keep"});
            let expected = nbt!({"facing":"east","type":half,"waterlogged":"false","extra":"keep"});
            for (fmt, original) in [
                (
                    Format::Classic,
                    nbt!({"Name":id.clone(),"Properties":old.clone()}),
                ),
                (
                    Format::Modern,
                    nbt!({"id":id.clone(),"properties":old.clone()}),
                ),
            ] {
                let changed = rule.value(fmt, &original)?;
                assert_eq!(properties(&changed), Some(&expected), "{from} -> {to}");
                assert!(!rule.changes_properties(properties(&changed)));
            }
        }
    }
    Ok(())
}

#[test]
fn reversing_a_pair_preserves_the_connection_in_both_axes() -> Result<()> {
    for (from, to, quarter) in [
        ("north", "south", "west"),
        ("south", "north", "east"),
        ("east", "west", "south"),
        ("west", "east", "north"),
    ] {
        let turn = |state: &Value, edit: &str| {
            let rules =
                Replacements::parse(&format!("chest={{Name:chest,Properties:{{{edit}}}}}"))?;
            rules.named["minecraft:chest"].value(Format::Classic, state)
        };
        for (side, reversed) in [("left", "right"), ("right", "left")] {
            let state = |face: &str, half: &str| {
                nbt!({
                    "Name":"minecraft:chest",
                    "Properties":{"facing":face,"waterlogged":"true","type":half}
                })
            };
            let original = state(from, side);
            let changed = turn(&original, &format!("facing:{to}"))?;
            assert_eq!(changed, state(to, reversed));
            assert_eq!(turn(&changed, &format!("facing:{to}"))?, changed);
            assert_eq!(turn(&changed, &format!("facing:{from}"))?, original);
            assert!(turn(&original, &format!("facing:{quarter}")).is_err());
            assert_eq!(
                turn(&original, &format!("facing:{quarter},type:single"))?,
                state(quarter, "single")
            );
        }
    }
    Ok(())
}

#[test]
fn chest_patches_keep_only_existing_water_ticks_on_wet_blocks() -> Result<()> {
    let water = nbt!({"x":-1,"y":-3,"z":-16,"i":"minecraft:water","p":-1,"t":7});
    let tile = nbt!({"x":-1,"y":-3,"z":-16,"id":"minecraft:chest",
        "LootTable":"minecraft:chests/ancient_city","LootTableSeed":123i64});
    for (wet, edit, keep) in [
        ("true", "facing:south", true),
        ("true", "waterlogged:'false'", false),
        ("true", "facing:north,waterlogged:'true'", true),
        ("false", "waterlogged:'true'", false),
    ] {
        let rules = Replacements::parse(&format!(
            "chest={{Name:trapped_chest,Properties:{{{edit}}}}}"
        ))?;
        let state = nbt!({"id":"minecraft:chest","properties":{"facing":"east","type":"single","waterlogged":wet}});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[state]}}],
            "block_entities":[tile.clone()], "fluid_ticks":[water.clone()]
        }) else {
            unreachable!()
        };
        assert!(rules.replace(
            &mut body,
            5141,
            (-1, -1),
            false,
            &mut Records::default(),
            None
        )?);
        let ticks = if keep { vec![water.clone()] } else { vec![] };
        assert_eq!(body["fluid_ticks"], Value::List(ticks));
        let Value::Compound(mut changed) = tile.clone() else {
            unreachable!()
        };
        changed.insert("id".into(), Value::String("minecraft:trapped_chest".into()));
        assert_eq!(
            body["block_entities"],
            Value::List(vec![Value::Compound(changed)])
        );
    }
    Ok(())
}

#[test]
fn chest_schema_is_limited_to_compatible_vanilla_blocks() -> Result<()> {
    for (name, props) in [
        ("chest", "type:top"),
        ("trapped_chest", "waterlogged:'1'"),
        ("copper_chest", "facing:up"),
        ("waxed_exposed_copper_chest", "open:'false'"),
        ("ender_chest", "type:left"),
    ] {
        let rule = format!("{name}={{Name:{name},Properties:{{{props}}}}}");
        assert!(Replacements::parse(&rule).is_err(), "{rule}");
    }
    for (from, to) in [
        ("mod:chest", "mod:chest"),
        ("mod:copper_chest", "minecraft:chest"),
        ("minecraft:chest", "minecraft:ender_chest"),
        ("minecraft:fake_copper_chest", "minecraft:fake_copper_chest"),
    ] {
        let rules = Replacements::parse(&format!(
            "'{from}'={{Name:'{to}',Properties:{{facing:east}}}}"
        ))?;
        let old = nbt!({"Name":from,"Properties":{"foreign":"value"}});
        let changed = rules.named[from].value(Format::Classic, &old)?;
        assert_eq!(properties(&changed), Some(&nbt!({"facing":"east"})));
    }
    let rules = Replacements::parse("ender_chest={Name:ender_chest,Properties:{facing:west}}")?;
    let old = nbt!({"Name":"minecraft:ender_chest","Properties":{"waterlogged":"true"}});
    let changed = rules.named["minecraft:ender_chest"].value(Format::Classic, &old)?;
    assert_eq!(
        properties(&changed),
        Some(&nbt!({"facing":"west","waterlogged":"true"}))
    );
    Ok(())
}
