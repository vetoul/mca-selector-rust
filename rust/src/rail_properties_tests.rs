use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{ByteArray, LongArray, Value, nbt};

#[test]
fn conversions_translate_placement_before_overriding_properties() -> Result<()> {
    let bend = nbt!({"shape":"south_west","waterlogged":"true"});
    let slope = nbt!({"shape":"ascending_west","waterlogged":"true","powered":"true"});
    for (from, to, fields, old, expected) in [
        (
            "rail",
            "rail",
            "waterlogged:'false'",
            &bend,
            nbt!({"shape":"south_west","waterlogged":"false"}),
        ),
        (
            "rail",
            "powered_rail",
            "powered:'true'",
            &bend,
            nbt!({"shape":"north_south","powered":"true","waterlogged":"true"}),
        ),
        (
            "rail",
            "activator_rail",
            "shape:ascending_west,powered:'true'",
            &bend,
            slope.clone(),
        ),
        (
            "detector_rail",
            "rail",
            "shape:south_west",
            &slope,
            bend.clone(),
        ),
        (
            "powered_rail",
            "activator_rail",
            "waterlogged:'false'",
            &slope,
            nbt!({"shape":"ascending_west","powered":"true","waterlogged":"false"}),
        ),
        (
            "powered_rail",
            "detector_rail",
            "waterlogged:'false'",
            &slope,
            nbt!({"shape":"ascending_west","powered":"false","waterlogged":"false"}),
        ),
        (
            "detector_rail",
            "powered_rail",
            "shape:east_west",
            &slope,
            nbt!({"shape":"east_west","powered":"false","waterlogged":"true"}),
        ),
    ] {
        let rules = Replacements::parse(&format!("{from}={{Name:{to},Properties:{{{fields}}}}}"))?;
        let id = format!("minecraft:{from}");
        let state = nbt!({"Name":id.clone(),"Properties":old.clone()});
        let output = rules.named[&id].value(Format::Classic, &state)?;
        assert_eq!(properties(&output), Some(&expected), "{from} -> {to}");
    }
    Ok(())
}

#[test]
fn validate_only_compatible_vanilla_rail_patches() -> Result<()> {
    for (name, fields) in [
        ("rail", "powered:'false'"),
        ("rail", "shape:northeast"),
        ("powered_rail", "shape:north_east"),
        ("activator_rail", "powered:'1'"),
        ("detector_rail", "waterlogged:on"),
    ] {
        let rule = format!("rail={{Name:{name},Properties:{{{fields}}}}}");
        assert!(Replacements::parse(&rule).is_err(), "{rule}");
    }
    for (from, to) in [
        ("mod:rail", "mod:rail"),
        ("stone", "rail"),
        ("rail", "mod:rail"),
    ] {
        let rule = format!("'{from}'={{Name:'{to}',Properties:{{shape:custom}}}}");
        let rules = Replacements::parse(&rule)?;
        assert!(!rules.named.values().next().unwrap().merges_properties());
    }
    Ok(())
}

#[test]
fn waterlogging_is_version_checked_only_for_placed_rails() -> Result<()> {
    let rules = Replacements::parse("rail={Name:rail,Properties:{waterlogged:'true'}}")?;
    let apply = |version, used| {
        let mut words = vec![0; 256];
        if used {
            words[0] = 1;
        }
        let Value::Compound(mut body) = nbt!({"Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:air"},
            {"Name":"minecraft:rail","Properties":{"shape":"east_west"}}],"BlockStates":LongArray::new(words)}]})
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
    assert!(!apply(2680, false)?);
    assert!(
        apply(2680, true)
            .unwrap_err()
            .to_string()
            .contains("waterlogging")
    );
    assert!(apply(2681, true)?);
    Ok(())
}

#[test]
fn detector_and_water_updates_follow_independent_state_changes() -> Result<()> {
    let tick = |id: &str| nbt!({"x":-1,"y":-1,"z":-1,"i":id,"t":8,"p":-1,"custom":10i64});
    let detector = tick("minecraft:detector_rail");
    let water = tick("minecraft:water");
    for (on, target, fields, keep_cart, keep_water) in [
        ("true", "detector_rail", "shape:east_west", true, true),
        ("true", "detector_rail", "waterlogged:'false'", true, false),
        ("true", "detector_rail", "powered:'false'", false, true),
        ("false", "detector_rail", "powered:'true'", false, true),
        ("true", "powered_rail", "powered:'true'", false, true),
    ] {
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"id":"minecraft:detector_rail",
                "properties":{"shape":"ascending_east","powered":on,"waterlogged":"true"}}]}}],
            "block_ticks":[detector.clone(),tick("minecraft:stone_button")],
            "fluid_ticks":[water.clone(),tick("minecraft:lava")]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse(&format!(
            "detector_rail={{Name:{target},Properties:{{{fields}}}}}"
        ))?;
        let apply = |block: &mut _| {
            rules.replace(block, 5141, (-1, -1), false, &mut Records::default(), None)
        };
        assert!(apply(&mut body)?);
        assert_eq!(
            body["block_ticks"],
            if keep_cart {
                nbt!([detector.clone()])
            } else {
                nbt!([])
            }
        );
        assert_eq!(
            body["fluid_ticks"],
            if keep_water {
                nbt!([water.clone()])
            } else {
                nbt!([])
            }
        );
        let saved = body.clone();
        assert!(!apply(&mut body)?);
        assert_eq!(body, saved);
    }
    Ok(())
}

#[test]
fn numeric_detector_updates_require_matching_id_and_continuous_power() -> Result<()> {
    let tick = |x: i32, id: i32| nbt!({"x":x,"y":0,"z":0,"i":id,"t":12,"p":2});
    let mut data = vec![0; 2048];
    data[0] = 0x19;
    let Value::Compound(mut body) = nbt!({
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(vec![28;4096]),"Data":ByteArray::new(data)}],
        "TileTicks":[tick(0,28),tick(0,27),tick(1,28)]
    }) else {
        unreachable!()
    };
    for (fields, ticks) in [
        ("shape:ascending_north", nbt!([tick(0, 28)])),
        ("powered:'false'", nbt!([])),
    ] {
        let rules = Replacements::parse(&format!(
            "detector_rail={{Name:detector_rail,Properties:{{{fields}}}}}"
        ))?;
        assert!(rules.replace(&mut body, 1343, (0, 0), true, &mut Records::default(), None)?);
        assert_eq!(body["TileTicks"], ticks);
    }
    Ok(())
}
