use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{LongArray, Value, nbt};

#[test]
fn mechanism_patches_keep_unspecified_fields_in_both_palette_formats() -> Result<()> {
    for (source, target, edits, before, expected) in [
        (
            "piston",
            "sticky_piston",
            "extended:'false'",
            nbt!({"facing":"south","extended":"true"}),
            nbt!({"facing":"south","extended":"false"}),
        ),
        (
            "sticky_piston",
            "piston",
            "facing:up",
            nbt!({"facing":"north","extended":"true"}),
            nbt!({"facing":"up","extended":"true"}),
        ),
        (
            "piston_head",
            "piston_head",
            "type:sticky",
            nbt!({"type":"normal","facing":"down","short":"true","custom":"x"}),
            nbt!({"type":"sticky","facing":"down","short":"true","custom":"x"}),
        ),
        (
            "end_portal_frame",
            "end_portal_frame",
            "eye:'true'",
            nbt!({"eye":"false","facing":"west"}),
            nbt!({"eye":"true","facing":"west"}),
        ),
        (
            "cocoa",
            "cocoa",
            "facing:north",
            nbt!({"age":"2","facing":"east"}),
            nbt!({"age":"2","facing":"north"}),
        ),
        (
            "daylight_detector",
            "daylight_detector",
            "inverted:'true'",
            nbt!({"inverted":"false","power":"12"}),
            nbt!({"inverted":"true","power":"12"}),
        ),
        (
            "redstone_wire",
            "redstone_wire",
            "west:up,power:'0'",
            nbt!({"west":"side","east":"none","south":"up","north":"side","power":"15"}),
            nbt!({"west":"up","east":"none","south":"up","north":"side","power":"0"}),
        ),
        (
            "redstone_wall_torch",
            "redstone_wall_torch",
            "lit:'false'",
            nbt!({"lit":"true","facing":"south"}),
            nbt!({"lit":"false","facing":"south"}),
        ),
        (
            "redstone_wall_torch",
            "redstone_wall_torch",
            "facing:west",
            nbt!({"lit":"false","facing":"south"}),
            nbt!({"lit":"false","facing":"west"}),
        ),
        (
            "wall_torch",
            "redstone_wall_torch",
            "lit:'false'",
            nbt!({"facing":"south","extra":"ignore"}),
            nbt!({"lit":"false","facing":"south"}),
        ),
        (
            "soul_wall_torch",
            "redstone_wall_torch",
            "facing:east",
            nbt!({"facing":"broken"}),
            nbt!({"lit":"true","facing":"east"}),
        ),
    ] {
        let id = format!("minecraft:{source}");
        let rules = Replacements::parse(&format!(
            "{source}={{Name:{target},Properties:{{{edits}}}}}"
        ))?;
        let rule = &rules.named[&id];
        assert!(rule.changes_properties(Some(&before)));
        for (format, input) in [
            (
                Format::Classic,
                nbt!({"Name":id.clone(),"Properties":before.clone()}),
            ),
            (
                Format::Modern,
                nbt!({"id":id.clone(),"properties":before.clone()}),
            ),
        ] {
            let result = rule.value(format, &input)?;
            assert_eq!(properties(&result), Some(&expected), "{source} -> {target}");
            assert!(!rule.changes_properties(properties(&result)));
        }
    }
    Ok(())
}

#[test]
fn mechanism_patches_validate_fields_only_for_compatible_vanilla_blocks() -> Result<()> {
    for (source, target, field) in [
        ("piston", "sticky_piston", "extended:on"),
        ("sticky_piston", "sticky_piston", "facing:floor"),
        ("piston_head", "piston_head", "short:'1'"),
        ("piston_head", "piston_head", "type:default"),
        ("cocoa", "cocoa", "age:'3'"),
        ("end_portal_frame", "end_portal_frame", "facing:up"),
        ("daylight_detector", "daylight_detector", "power:'16'"),
        ("redstone_wire", "redstone_wire", "north:down"),
        ("redstone_wire", "redstone_wire", "facing:east"),
        ("wall_torch", "redstone_wall_torch", "facing:up"),
        ("redstone_wall_torch", "redstone_wall_torch", "lit:yes"),
    ] {
        let cmd = format!("{source}={{Name:{target},Properties:{{{field}}}}}");
        assert!(Replacements::parse(&cmd).is_err(), "{cmd}");
    }
    for (source, target) in [
        ("mod:piston", "mod:piston"),
        ("cocoa", "piston"),
        ("piston", "piston_head"),
    ] {
        let rule = format!("'{source}'={{Name:'{target}',Properties:{{custom:added}}}}");
        let changes = Replacements::parse(&rule)?;
        let change = changes.named.values().next().unwrap();
        let old = nbt!({"Name":source,"Properties":{"facing":"down"}});
        let updated = change.value(Format::Classic, &old)?;
        assert_eq!(properties(&updated), Some(&nbt!({"custom":"added"})));
    }
    let change =
        Replacements::parse("wall_torch={Name:redstone_wall_torch,Properties:{lit:'true'}}")?;
    let old = nbt!({"Name":"minecraft:wall_torch","Properties":{"facing":"up"}});
    assert!(
        change.named["minecraft:wall_torch"]
            .value(Format::Classic, &old)
            .is_err()
    );
    Ok(())
}

#[test]
fn changing_settings_keeps_updates_and_detector_data_next_to_removed_controls() -> Result<()> {
    let mut indices = vec![0; 256];
    indices[0] = 0x210;
    let tick = |x: i32, id: &str| nbt!({"x":x,"y":0,"z":0,"i":id,"p":-1,"t":17});
    let torch = tick(-16, "minecraft:redstone_wall_torch");
    let detector = tick(-15, "minecraft:daylight_detector");
    let entities = nbt!([{"id":"minecraft:daylight_detector","x":-15,"y":0,"z":0,"extra":7}]);
    let Value::Compound(mut body) = nbt!({
        "sections":[{"Y":0i8,"block_states":{"palette":[
            {"Name":"minecraft:redstone_wall_torch","Properties":{"facing":"north","lit":"false"}},
            {"Name":"minecraft:daylight_detector","Properties":{"inverted":"true","power":"12"}},
            {"Name":"minecraft:stone_button","Properties":{"powered":"true","face":"floor","facing":"east"}}
        ],"data":LongArray::new(indices)}}],
        "block_ticks":[torch.clone(),detector.clone(),tick(-14,"minecraft:stone_button")],
        "block_entities":entities.clone()
    }) else {
        unreachable!()
    };
    let rules = Replacements::parse(concat!(
        "redstone_wall_torch={Name:redstone_wall_torch,Properties:{facing:east}},",
        "daylight_detector={Name:daylight_detector,Properties:{power:'0'}},",
        "stone_button=stone",
    ))?;
    let apply =
        |chunk: &mut _| rules.replace(chunk, 3465, (-1, 0), false, &mut Records::default(), None);
    assert!(apply(&mut body)?);
    assert_eq!(body["block_ticks"], nbt!([torch, detector]));
    assert_eq!(body["block_entities"], entities);
    let saved = body.clone();
    assert!(!apply(&mut body)?);
    assert_eq!(body, saved);
    Ok(())
}
