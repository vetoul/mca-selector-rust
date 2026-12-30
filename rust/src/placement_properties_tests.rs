use super::super::{BlockPropertyError, Format, Replacements, properties};
use anyhow::Result;
use fastnbt::nbt;

#[test]
fn invalid_placement_edits_report_the_exact_field_or_value() {
    for (id, key, value, unknown) in [
        ("sea_pickle", "pickles", "5", false),
        ("lectern", "powerd", "true", true),
        ("chiseled_bookshelf", "slot_6_occupied", "true", true),
        ("crafter", "orientation", "up_up", false),
        ("player_head", "rotation", "16", false),
        ("dragon_wall_head", "facing", "up", false),
        ("skeleton_skull", "facing", "west", true),
        ("light", "level", "16", false),
        ("cave_vines", "age", "26", false),
        ("icicle", "vertical_direction", "north", false),
        ("brain_coral_wall_fan", "facing", "down", false),
        ("sculk_sensor", "facing", "east", true),
        ("dried_ghast", "hydration", "4", false),
        ("turtle_egg", "hatch", "3", false),
        ("mangrove_propagule", "stage", "2", false),
        ("trial_spawner", "trial_spawner_state", "ejecting", false),
        ("vault", "vault_state", "cooldown", false),
        ("jukebox", "playlist_mode", "yes", false),
        ("oak_log", "axis", "north", false),
        ("infested_deepslate", "axis", "yx", false),
        ("water", "level", "16", false),
        ("snow", "layers", "0", false),
        ("wheat", "age", "8", false),
        ("beetroots", "age", "4", false),
        ("sunflower", "half", "top", false),
        ("red_banner", "rotation", "-1", false),
        ("blue_wall_banner", "rotation", "1", true),
        ("nether_portal", "axis", "y", false),
        ("shulker_box", "facing", "north_up", false),
        ("heavy_core", "waterloged", "true", true),
        ("jigsaw", "orientation", "east_west", false),
    ] {
        let text = format!("stone=dirt,{id}={{id:{id},properties:{{{key}:'{value}'}}}}");
        let Err(error) = Replacements::parse(&text) else {
            panic!("accepted {text}")
        };
        let issue = error.downcast_ref::<BlockPropertyError>().unwrap();
        assert_eq!(issue.key, key);
        assert_eq!(issue.block, format!("minecraft:{id}"));
        let token = &text[issue.span().unwrap()];
        assert_eq!(
            token,
            if unknown {
                key.to_owned()
            } else {
                format!("'{value}'")
            }
        );
    }
}

#[test]
fn heart_edits_respect_the_encoding_in_each_palette() -> Result<()> {
    let key = "minecraft:creaking_heart";
    let formats = [
        ("creaking", "dormant", "active"),
        ("active", "false", "true"),
        ("creaking_heart_state", "uprooted", "awake"),
    ];
    for (field, before, after) in formats {
        let old = nbt!({"Name":key,"Properties":{"axis":"y","extra":"keep",field:before}});
        for (name, _, value) in formats {
            let rules = Replacements::parse(&format!(
                "creaking_heart={{Name:creaking_heart,Properties:{{axis:x,{name}:'{value}'}}}}"
            ))?;
            let patched = rules.named[key].value(Format::Classic, &old);
            if field != name {
                assert!(patched.is_err(), "{name} into {field}");
                continue;
            }
            let patched = patched?;
            let expected = nbt!({"axis":"x","extra":"keep",field:after});
            assert_eq!(properties(&patched), Some(&expected));
        }
    }
    for fields in [
        "creaking:active,natural:'true'",
        "active:'true',creaking_heart_state:awake",
    ] {
        assert!(
            Replacements::parse(&format!(
                "creaking_heart={{Name:creaking_heart,Properties:{{{fields}}}}}"
            ))
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn playlist_mode_is_unavailable_on_older_jukeboxes() -> Result<()> {
    let rules = Replacements::parse("jukebox={Name:jukebox,Properties:{playlist_mode:'true'}}")?;
    let rule = &rules.named["minecraft:jukebox"];
    assert!(rule.edit.check_version(5023).is_err());
    for version in [0, 5136, 5141] {
        rule.edit.check_version(version)?;
    }
    let input =
        nbt!({"id":"minecraft:jukebox","properties":{"has_record":"true","playlist_mode":"false"}});
    let changed = rule.value(Format::Modern, &input)?;
    assert_eq!(
        properties(&changed),
        Some(&nbt!({"has_record":"true","playlist_mode":"true"}))
    );
    Ok(())
}

#[test]
fn single_fields_keep_extensions_and_respect_saved_jigsaw_layouts() -> Result<()> {
    for (id, key, before, after) in [
        ("infested_deepslate", "axis", "x", "y"),
        ("red_banner", "rotation", "0", "15"),
        ("oak_sapling", "stage", "0", "1"),
        ("wheat", "age", "3", "7"),
        ("jigsaw", "facing", "north", "down"),
        ("jigsaw", "orientation", "north_up", "down_east"),
    ] {
        let name = format!("minecraft:{id}");
        let rule = format!("{id}={{Name:{id},Properties:{{{key}:'{after}'}}}}");
        let rules = Replacements::parse(&rule)?;
        let target = &rules.named[&name];
        let input = nbt!({"Name":&name, "Properties":{key:before, "extra":"kept"}});
        let changed = target.value(Format::Classic, &input)?;
        assert_eq!(
            properties(&changed),
            Some(&nbt!({key:after, "extra":"kept"}))
        );
        assert!(!target.changes_properties(properties(&changed)));
        if id == "jigsaw" {
            let other = if key == "facing" {
                "orientation"
            } else {
                "facing"
            };
            let wrong = nbt!({"Name":&name, "Properties":{other:"north"}});
            assert!(target.value(Format::Classic, &wrong).is_err());
        }
    }
    Ok(())
}

#[test]
fn literal_and_modded_placements_keep_arbitrary_properties() -> Result<()> {
    for (from, to) in [
        ("mod:lectern", "mod:lectern"),
        ("mod:tube_coral_wall_fan", "mod:tube_coral_wall_fan"),
        ("minecraft:custom_head", "minecraft:custom_head"),
        ("minecraft:custom_log", "minecraft:custom_log"),
        ("minecraft:custom_coral_fan", "minecraft:custom_coral_fan"),
        ("mod:oak_log", "mod:oak_log"),
        ("minecraft:dirt", "minecraft:wheat"),
        ("minecraft:stone", "minecraft:lectern"),
    ] {
        let rule = format!("'{from}'={{Name:'{to}',Properties:{{extra:yes}}}}");
        let rules = Replacements::parse(&rule)?;
        let target = rules.named.values().next().unwrap();
        let original = nbt!({"Name":from,"Properties":{"powered":"true"}});
        let changed = target.value(Format::Classic, &original)?;
        assert_eq!(properties(&changed), Some(&nbt!({"extra":"yes"})));
    }
    Ok(())
}
