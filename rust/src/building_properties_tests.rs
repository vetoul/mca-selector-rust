use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{Value, nbt};

#[test]
fn partial_edits_keep_placement_across_compatible_materials() -> Result<()> {
    for (from, to, key, value, rest) in [
        (
            "oak_stairs",
            "brick_stairs",
            "half",
            "top",
            nbt!({"shape":"outer_right","facing":"north","waterlogged":"true"}),
        ),
        (
            "stone_slab",
            "quartz_slab",
            "waterlogged",
            "false",
            nbt!({"type":"double"}),
        ),
        (
            "oak_trapdoor",
            "iron_trapdoor",
            "open",
            "true",
            nbt!({"powered":"false","half":"top","facing":"east","waterlogged":"true"}),
        ),
        (
            "oak_fence_gate",
            "spruce_fence_gate",
            "in_wall",
            "false",
            nbt!({"open":"true","powered":"true","facing":"west"}),
        ),
        (
            "oak_fence",
            "oak_fence",
            "north",
            "true",
            nbt!({"south":"true","west":"false","east":"false","waterlogged":"true"}),
        ),
        (
            "glass_pane",
            "red_stained_glass_pane",
            "south",
            "false",
            nbt!({"north":"true","west":"false","east":"true","waterlogged":"true"}),
        ),
        (
            "iron_bars",
            "waxed_copper_bars",
            "west",
            "true",
            nbt!({"north":"false","south":"false","east":"true","waterlogged":"false"}),
        ),
        (
            "brick_wall",
            "stone_brick_wall",
            "up",
            "false",
            nbt!({"north":"low","south":"none","west":"tall","east":"low","waterlogged":"true"}),
        ),
    ] {
        let rules = Replacements::parse(&format!(
            "{from}={{Name:{to},Properties:{{{key}:'{value}'}}}}"
        ))?;
        let id = format!("minecraft:{from}");
        let rule = &rules.named[&id];
        let Value::Compound(mut before) = rest else {
            unreachable!()
        };
        before.insert("extra".into(), Value::String("keep".into()));
        let mut expected = before.clone();
        expected.insert(key.into(), Value::String(value.into()));
        for (fmt, original) in [
            (
                Format::Classic,
                nbt!({"Name":id.clone(),"Properties":Value::Compound(before.clone())}),
            ),
            (
                Format::Modern,
                nbt!({"id":id.clone(),"properties":Value::Compound(before.clone())}),
            ),
        ] {
            let written = rule.value(fmt, &original)?;
            assert_eq!(
                properties(&written),
                Some(&Value::Compound(expected.clone())),
                "{from} -> {to}"
            );
            assert!(!rule.changes_properties(properties(&written)));
        }
    }
    Ok(())
}

#[test]
fn wall_edits_check_the_chunk_version_only_at_occupied_positions() -> Result<()> {
    let edit = |version, side: &str, occupied| -> Result<bool> {
        let rules = Replacements::parse(&format!(
            "brick_wall={{Name:brick_wall,Properties:{{east:'{side}'}}}}"
        ))?;
        let old = if version < 2503 { "false" } else { "none" };
        let wall =
            nbt!({"Name":"minecraft:brick_wall","Properties":{"east":old,"north":old,"up":"true"}});
        let mut words = vec![0i64; 256];
        if occupied {
            words[0] = 1;
        }
        let Value::Compound(mut body) = nbt!({"Sections":[{"Y":0i8,
            "Palette":[{"Name":"minecraft:air"},wall],"BlockStates":fastnbt::LongArray::new(words)}]})
        else {
            unreachable!()
        };
        rules.replace(
            &mut body,
            version,
            (0, 0),
            true,
            &mut Records::default(),
            None,
        )
    };
    for (version, valid, invalid) in [(2502, "true", "low"), (2503, "tall", "true")] {
        assert!(edit(version, valid, true)?);
        assert!(
            edit(version, invalid, true)
                .unwrap_err()
                .to_string()
                .contains("wall sides")
        );
        assert!(!edit(version, invalid, false)?);
    }
    Ok(())
}

#[test]
fn disallow_invalid_placements_without_applying_vanilla_rules_to_custom_blocks() -> Result<()> {
    for (name, fields) in [
        ("oak_slab", "type:upper"),
        ("oak_stairs", "shape:inner"),
        ("oak_stairs", "facing:up"),
        ("iron_trapdoor", "half:lower"),
        ("spruce_fence_gate", "waterlogged:'true'"),
        ("glass_pane", "up:'false'"),
        ("iron_bars", "east:low"),
        ("brick_wall", "east:low,south:'false'"),
        ("brick_wall", "up:low"),
    ] {
        let rule = format!("{name}={{Name:{name},Properties:{{{fields}}}}}");
        let Err(error) = Replacements::parse(&rule) else {
            panic!("accepted {rule}")
        };
        assert!(
            error.to_string().contains(&format!("minecraft:{name}")),
            "{rule} failed for {error}"
        );
    }
    for (from, to) in [
        ("mod:oak_stairs", "mod:oak_stairs"),
        ("fake_stairs", "fake_stairs"),
        ("mod:oak_stairs", "oak_stairs"),
        ("oak_stairs", "oak_slab"),
        ("stone", "oak_stairs"),
    ] {
        let rules = Replacements::parse(&format!(
            "{from}={{Name:'{to}',Properties:{{custom:'yes'}}}}"
        ))?;
        let id = super::super::id(from)?;
        let result = rules.named[&id].value(
            Format::Classic,
            &nbt!({"Name":id.clone(),"Properties":{"waterlogged":"true"}}),
        )?;
        assert_eq!(properties(&result), Some(&nbt!({"custom":"yes"})));
    }
    Ok(())
}
