use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{LongArray, Value, nbt};

#[test]
fn palette_changes_keep_omitted_leaf_settings_in_each_era() -> Result<()> {
    for (version, edits, old, expected) in [
        (
            1496,
            "decayable:'false'",
            nbt!({"decayable":"true","check_decay":"true"}),
            nbt!({"decayable":"false","check_decay":"true"}),
        ),
        (
            1497,
            "persistent:'true'",
            nbt!({"distance":"3","persistent":"false"}),
            nbt!({"distance":"3","persistent":"true"}),
        ),
        (
            3082,
            "distance:'1'",
            nbt!({"distance":"7","persistent":"true","waterlogged":"true","extra":"tag"}),
            nbt!({"distance":"1","persistent":"true","waterlogged":"true","extra":"tag"}),
        ),
        (
            5141,
            "waterlogged:'false'",
            nbt!({"distance":"6","waterlogged":"true"}),
            nbt!({"distance":"6","waterlogged":"false"}),
        ),
    ] {
        let rule = format!("oak_leaves={{Name:birch_leaves,Properties:{{{edits}}}}}");
        let parsed = Replacements::parse(&rule)?;
        let target = &parsed.named["minecraft:oak_leaves"];
        target.edit.check_version(version)?;
        let state = nbt!({"Name":"minecraft:oak_leaves","Properties":old});
        let output = target.value(Format::Classic, &state)?;
        assert_eq!(properties(&output), Some(&expected), "{rule}");
        assert!(!target.changes_properties(properties(&output)));
    }
    Ok(())
}

#[test]
fn validate_known_species_and_placed_blocks_only() -> Result<()> {
    for fields in [
        "distance:'0'",
        "distance:'8'",
        "distance:'03'",
        "distance:4",
        "persistent:yes",
        "check_decay:on",
        "waterlogged:'1'",
        "persistent:'true',decayable:'false'",
        "check_decay:'true',distance:'2'",
    ] {
        let rule = format!("oak_leaves={{Name:oak_leaves,Properties:{{{fields}}}}}");
        assert!(Replacements::parse(&rule).is_err(), "{rule}");
    }
    for name in ["mod:oak_leaves", "minecraft:strange_leaves"] {
        let rule = format!("'{name}'={{Name:'{name}',Properties:{{custom:ok}}}}");
        let rules = Replacements::parse(&rule)?;
        assert!(!rules.named[name].merges_properties());
    }
    for (fields, version, valid) in [
        ("decayable:'false'", 1496, true),
        ("check_decay:'true'", 1497, false),
        ("persistent:'false'", 1496, false),
        ("distance:'2'", 1497, true),
        ("waterlogged:'false'", 3081, false),
        ("waterlogged:'true'", 3082, true),
    ] {
        let rule = format!("oak_leaves={{Name:birch_leaves,Properties:{{{fields}}}}}");
        let parsed = Replacements::parse(&rule)?;
        for used in [false, true] {
            let mut data = vec![0; 256];
            data[0] = i64::from(used);
            let Value::Compound(mut body) = nbt!({"Sections":[{"Y":0i8,
                "Palette":[{"Name":"minecraft:air"},{"Name":"minecraft:oak_leaves"}],
                "BlockStates":LongArray::new(data)}]})
            else {
                unreachable!()
            };
            let result = parsed.replace(
                &mut body,
                version,
                (0, 0),
                true,
                &mut Records::default(),
                None,
            );
            if !valid && used {
                assert!(
                    result.unwrap_err().to_string().contains("DataVersion"),
                    "{rule}"
                );
            } else {
                assert_eq!(result?, used, "{rule}");
            }
        }
    }
    Ok(())
}

#[test]
fn leaf_and_water_updates_follow_their_own_block_and_fluid() -> Result<()> {
    let tick = |id: &str| nbt!({"x":-1,"y":-1,"z":-1,"i":id,"t":1,"p":-2,"extra":41i64});
    let water = tick("minecraft:water");
    for (target, keep_leaf, keep_water, keep_light) in [
        ("birch_leaves", Some("birch_leaves"), true, false),
        (
            "{Name:birch_leaves,Properties:{persistent:'false'}}",
            Some("birch_leaves"),
            true,
            false,
        ),
        (
            "{Name:oak_leaves,Properties:{distance:'1'}}",
            Some("oak_leaves"),
            true,
            true,
        ),
        (
            "{Name:oak_leaves,Properties:{waterlogged:'false'}}",
            Some("oak_leaves"),
            false,
            false,
        ),
        ("oak_log", None, false, false),
    ] {
        let Value::Compound(mut body) = nbt!({
            "isLightOn":1i8,
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"id":"minecraft:oak_leaves",
                "properties":{"distance":"4","persistent":"true","waterlogged":"true"}}]}}],
            "block_ticks":[tick("oak_leaves"),tick("minecraft:birch_leaves"),tick("custom:oak_leaves")],
            "fluid_ticks":[water.clone(),tick("minecraft:lava")]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse(&format!("oak_leaves={target}"))?;
        let apply = |body: &mut _| {
            rules.replace(body, 5141, (-1, -1), false, &mut Records::default(), None)
        };
        assert!(apply(&mut body)?);
        let block = keep_leaf.map(|name| tick(&format!("minecraft:{name}")));
        assert_eq!(
            body["block_ticks"],
            Value::List(block.into_iter().collect()),
            "{target}"
        );
        assert_eq!(
            body["fluid_ticks"],
            Value::List(keep_water.then(|| water.clone()).into_iter().collect()),
            "{target}"
        );
        assert_eq!(
            body.get("isLightOn") == Some(&Value::Byte(1)),
            keep_light,
            "{target}"
        );
        let saved = body.clone();
        assert!(!apply(&mut body)?);
        assert_eq!(body, saved);
    }
    Ok(())
}
