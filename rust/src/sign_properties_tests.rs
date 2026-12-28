//! A partial edit must keep text, placement and the fluid's pending update.
use super::super::{Format, Records, Replacements, id, properties};
use anyhow::Result;
use fastnbt::{Value, nbt};

#[test]
fn partial_sign_edits_convert_the_mount_before_applying_changes() -> Result<()> {
    for (old, new, patch, before, after) in [
        (
            "sign",
            "wall_sign",
            "waterlogged:'true'",
            nbt!({"rotation":"10","waterlogged":"false"}),
            nbt!({"facing":"east","waterlogged":"true"}),
        ),
        (
            "oak_sign",
            "birch_sign",
            "waterlogged:'false'",
            nbt!({"rotation":"7","waterlogged":"true"}),
            nbt!({"rotation":"7","waterlogged":"false"}),
        ),
        (
            "oak_wall_sign",
            "birch_sign",
            "waterlogged:'true'",
            nbt!({"facing":"west","waterlogged":"false"}),
            nbt!({"rotation":"4","waterlogged":"true"}),
        ),
        (
            "oak_wall_sign",
            "oak_wall_sign",
            "facing:south",
            nbt!({"facing":"west","waterlogged":"true"}),
            nbt!({"facing":"south","waterlogged":"true"}),
        ),
        (
            "oak_hanging_sign",
            "birch_hanging_sign",
            "attached:'false'",
            nbt!({"rotation":"3","attached":"true","waterlogged":"true"}),
            nbt!({"rotation":"3","attached":"false","waterlogged":"true"}),
        ),
        (
            "cherry_hanging_sign",
            "spruce_wall_hanging_sign",
            "waterlogged:'false'",
            nbt!({"rotation":"6","attached":"true","waterlogged":"true"}),
            nbt!({"facing":"north","waterlogged":"false"}),
        ),
        (
            "spruce_wall_hanging_sign",
            "oak_hanging_sign",
            "attached:'true'",
            nbt!({"facing":"east","waterlogged":"true"}),
            nbt!({"rotation":"12","attached":"true","waterlogged":"true"}),
        ),
        (
            "cherry_wall_hanging_sign",
            "cherry_hanging_sign",
            "rotation:'15'",
            nbt!({"facing":"up","waterlogged":"true"}),
            nbt!({"rotation":"15","attached":"false","waterlogged":"true"}),
        ),
    ] {
        let rules = Replacements::parse(&format!("{old}={{Name:{new},Properties:{{{patch}}}}}"))?;
        let source = id(old)?;
        let rule = &rules.named[&source];
        for (format, original) in [
            (
                Format::Classic,
                nbt!({"Name":source.clone(),"Properties":before.clone()}),
            ),
            (
                Format::Modern,
                nbt!({"id":source.clone(),"properties":before.clone()}),
            ),
        ] {
            let state = rule.value(format, &original)?;
            assert_eq!(properties(&state), Some(&after), "{old} -> {new}");
        }
    }
    Ok(())
}

#[test]
fn sign_property_validation_depends_on_the_target_mount() -> Result<()> {
    for (old, new, patch) in [
        ("oak_sign", "oak_sign", "rotation:'16'"),
        ("oak_sign", "birch_sign", "rotation:'01'"),
        ("oak_sign", "oak_sign", "attached:'false'"),
        ("oak_wall_sign", "oak_sign", "facing:north"),
        ("oak_sign", "oak_wall_sign", "rotation:'8'"),
        ("oak_wall_sign", "oak_wall_sign", "waterlogged:yes"),
        (
            "oak_hanging_sign",
            "oak_wall_hanging_sign",
            "attached:'true'",
        ),
        (
            "oak_wall_hanging_sign",
            "oak_wall_hanging_sign",
            "facing:down",
        ),
        ("oak_hanging_sign", "cherry_hanging_sign", "attached:no"),
    ] {
        let rule = format!("{old}={{Name:{new},Properties:{{{patch}}}}}");
        assert!(Replacements::parse(&rule).is_err(), "{rule}");
    }
    for old in ["mod:oak_sign", "unknown_sign", "stone"] {
        let rule = format!("{old}={{Name:'{old}',Properties:{{custom:'ok'}}}}");
        let parsed = Replacements::parse(&rule)?;
        let original = nbt!({"Name":id(old)?,"Properties":{"rotation":"2"}});
        let state = parsed.named[&id(old)?].value(Format::Classic, &original)?;
        assert_eq!(properties(&state), Some(&nbt!({"custom":"ok"})));
    }
    Ok(())
}

#[test]
fn rotating_a_wet_sign_keeps_the_water_tick_and_text_until_drained() -> Result<()> {
    let water = nbt!({"i":"minecraft:water","x":0,"y":0,"z":0,"t":9,"p":2});
    let sign =
        nbt!({"id":"minecraft:sign","x":0,"y":0,"z":0,"front_text":{"messages":["a","b","c","d"]}});
    let Value::Compound(mut body) = nbt!({
        "sections":[{"Y":0i8,"block_states":{"palette":[
            {"Name":"minecraft:oak_sign","Properties":{"rotation":"11","waterlogged":"true"}}
        ]}}],
        "block_entities":[sign.clone()],
        "fluid_ticks":[water.clone()]
    }) else {
        unreachable!()
    };
    for (edit, wet) in [
        (
            "oak_sign={Name:oak_wall_sign,Properties:{facing:east}}",
            true,
        ),
        (
            "oak_wall_sign={Name:oak_wall_sign,Properties:{waterlogged:'false'}}",
            false,
        ),
    ] {
        let rules = Replacements::parse(edit)?;
        assert!(rules.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_entities"], nbt!([sign.clone()]));
        assert_eq!(
            body["fluid_ticks"],
            if wet {
                nbt!([water.clone()])
            } else {
                Value::List(vec![])
            }
        );
    }
    Ok(())
}
