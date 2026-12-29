use super::super::{Format, Records, Replacements, properties};
use anyhow::Result;
use fastnbt::{Value, nbt};

#[test]
fn partial_edits_preserve_mounts_connections_and_extensions() -> Result<()> {
    for (from, to, fields, old, expected) in [
        (
            "stone_button",
            "oak_button",
            "facing:north",
            nbt!({"face":"ceiling","facing":"east","powered":"true"}),
            nbt!({"face":"ceiling","facing":"north","powered":"true"}),
        ),
        (
            "lever",
            "lever",
            "powered:'false'",
            nbt!({"face":"floor","facing":"south","powered":"true","custom":"saved"}),
            nbt!({"face":"floor","facing":"south","powered":"false","custom":"saved"}),
        ),
        (
            "tripwire",
            "tripwire",
            "disarmed:'true'",
            nbt!({"attached":"true","powered":"true","disarmed":"false","north":"true","south":"true","west":"false","east":"false"}),
            nbt!({"attached":"true","powered":"true","disarmed":"true","north":"true","south":"true","west":"false","east":"false"}),
        ),
        (
            "tripwire_hook",
            "tripwire_hook",
            "attached:'true'",
            nbt!({"attached":"false","powered":"false","facing":"west"}),
            nbt!({"attached":"true","powered":"false","facing":"west"}),
        ),
    ] {
        let rules = Replacements::parse(&format!("{from}={{Name:{to},Properties:{{{fields}}}}}"))?;
        let id = format!("minecraft:{from}");
        let target = &rules.named[&id];
        let state = nbt!({"Name":id.clone(),"Properties":old});
        let output = target.value(Format::Classic, &state)?;
        assert_eq!(properties(&output), Some(&expected), "{from} -> {to}");
        assert!(!target.changes_properties(properties(&output)));
    }
    Ok(())
}

#[test]
fn reject_invalid_vanilla_settings_without_guessing_mod_layouts() -> Result<()> {
    for (name, fields) in [
        ("lever", "face:down"),
        ("oak_button", "facing:up"),
        ("polished_blackstone_button", "powered:on"),
        ("tripwire", "north:side"),
        ("tripwire_hook", "disarmed:'true'"),
        ("stone_pressure_plate", "power:'1'"),
        ("heavy_weighted_pressure_plate", "power:'16'"),
        ("light_weighted_pressure_plate", "power:'01'"),
    ] {
        let rule = format!("{name}={{Name:{name},Properties:{{{fields}}}}}");
        assert!(Replacements::parse(&rule).is_err(), "{rule}");
    }
    for (from, to) in [
        ("mod:oak_button", "mod:oak_button"),
        ("minecraft:custom_button", "minecraft:custom_button"),
        ("lever", "stone_button"),
        ("oak_pressure_plate", "heavy_weighted_pressure_plate"),
    ] {
        let rule = format!("'{from}'={{Name:'{to}',Properties:{{custom:value}}}}");
        let rules = Replacements::parse(&rule)?;
        assert!(!rules.named.values().next().unwrap().merges_properties());
    }
    Ok(())
}

#[test]
fn only_still_active_controls_inherit_their_own_pending_checks() -> Result<()> {
    let tick = |id: &str| nbt!({"x":-1,"y":-1,"z":-1,"i":id,"t":12,"p":-2,"custom":10i64});
    for (from, to, old, fields, keep) in [
        ("oak_button", "stone_button", "true", "facing:south", true),
        ("oak_button", "stone_button", "false", "face:wall", false),
        ("tripwire", "tripwire", "true", "disarmed:'true'", true),
        ("tripwire", "tripwire", "true", "powered:'false'", false),
        (
            "tripwire_hook",
            "tripwire_hook",
            "true",
            "attached:'false'",
            true,
        ),
        (
            "tripwire_hook",
            "tripwire_hook",
            "false",
            "powered:'true'",
            false,
        ),
        (
            "stone_pressure_plate",
            "oak_pressure_plate",
            "true",
            "powered:'false'",
            false,
        ),
        (
            "light_weighted_pressure_plate",
            "heavy_weighted_pressure_plate",
            "3",
            "power:'15'",
            true,
        ),
        (
            "light_weighted_pressure_plate",
            "heavy_weighted_pressure_plate",
            "3",
            "power:'0'",
            false,
        ),
        (
            "heavy_weighted_pressure_plate",
            "heavy_weighted_pressure_plate",
            "0",
            "power:'1'",
            false,
        ),
    ] {
        let key = if from.contains("_weighted_") {
            "power"
        } else {
            "powered"
        };
        let id = format!("minecraft:{from}");
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"id":id.clone(),
                "properties":{(key):old}}]}}],
            "block_ticks":[tick(&id),tick("minecraft:detector_rail")],
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse(&format!("{from}={{Name:{to},Properties:{{{fields}}}}}"))?;
        let apply = |block: &mut _| {
            rules.replace(block, 5141, (-1, -1), false, &mut Records::default(), None)
        };
        assert!(apply(&mut body)?);
        let expected = if keep {
            nbt!([tick(&format!("minecraft:{to}"))])
        } else {
            nbt!([])
        };
        assert_eq!(body["block_ticks"], expected, "{from} {fields}");
        let saved = body.clone();
        assert!(!apply(&mut body)?);
        assert_eq!(body, saved);
    }
    Ok(())
}
