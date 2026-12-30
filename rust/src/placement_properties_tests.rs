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
        ("cauldron", "level", "4", false),
        ("water_cauldron", "level", "0", false),
        ("powder_snow_cauldron", "levels", "1", true),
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
fn cauldron_levels_preserve_extensions_only_on_the_same_block() -> Result<()> {
    for (id, level, version) in [
        ("cauldron", "0", 2586),
        ("water_cauldron", "1", 2681),
        ("powder_snow_cauldron", "2", 2682),
    ] {
        let key = format!("minecraft:{id}");
        let old = nbt!({"Name":key.as_str(),"Properties":{"level":"3","extra":"keep"}});
        let rule = format!("{id}={{Name:{id},Properties:{{level:'{level}'}}}}");
        let rules = Replacements::parse(&rule)?;
        let target = &rules.named[&key];
        target.check_version(version)?;
        let output = target.value(Format::Classic, &old)?;
        assert_eq!(
            properties(&output),
            Some(&nbt!({"level":level,"extra":"keep"}))
        );
    }
    let rules = Replacements::parse("water={Name:water_cauldron,Properties:{level:'2'}}")?;
    let water = nbt!({"Name":"minecraft:water","Properties":{"level":"9","extra":"drop"}});
    let filled = rules.named["minecraft:water"].value(Format::Classic, &water)?;
    assert_eq!(properties(&filled), Some(&nbt!({"level":"2"})));
    for rule in [
        "stone={Name:water_cauldron,Properties:{level:'0'}}",
        "water_cauldron={Name:lava_cauldron,Properties:{level:'2'}}",
        "powder_snow_cauldron={Name:cauldron,Properties:{level:'4'}}",
    ] {
        assert!(Replacements::parse(rule).is_err(), "{rule}");
    }
    Ok(())
}

#[test]
fn palette_version_checks_follow_placed_blocks_only() -> Result<()> {
    use super::super::Records;
    use fastnbt::{LongArray, Value};

    for (target, first, last) in [
        ("smooth_stone_slab", 1802, i64::MAX),
        (
            "{Name:smooth_stone_slab,Properties:{type:top}}",
            1802,
            i64::MAX,
        ),
        ("cauldron", 0, i64::MAX),
        ("{Name:cauldron,Properties:{level:'2'}}", 0, 2680),
        ("water_cauldron", 2681, i64::MAX),
        (
            "{Name:water_cauldron,Properties:{level:'1'}}",
            2681,
            i64::MAX,
        ),
        ("lava_cauldron", 2681, i64::MAX),
        ("powder_snow_cauldron", 2682, i64::MAX),
    ] {
        let rules = Replacements::parse(&format!("stone={target}"))?;
        for version in [0, 1631, 1801, 1802, 2586, 2680, 2681, 2682, 5141] {
            for used in [false, true] {
                let mut words = vec![0; 256];
                words[0] = i64::from(used);
                let Value::Compound(mut body) = nbt!({"Sections":[{"Y":0i8,"Palette":[
                    {"Name":"minecraft:air"},{"Name":"minecraft:stone"}
                ],"BlockStates":LongArray::new(words)}]}) else {
                    unreachable!()
                };
                let result = rules.replace(
                    &mut body,
                    version,
                    (0, 0),
                    true,
                    &mut Records::default(),
                    None,
                );
                if used && version != 0 && !(first..=last).contains(&version) {
                    let error = result.unwrap_err().to_string();
                    let name = if first == 1802 {
                        "smooth_stone_slab"
                    } else {
                        "cauldron"
                    };
                    assert!(
                        error.contains(name) && error.contains(&version.to_string()),
                        "{error}"
                    );
                } else {
                    assert_eq!(result?, used, "{target} at {version}");
                }
            }
        }
    }
    Ok(())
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
fn placement_limits_apply_to_the_edited_field_only() -> Result<()> {
    for (name, field, unaffected, first, added) in [
        ("bell", "powered:'true'", "facing:east", 2203, true),
        (
            "soul_lantern",
            "waterlogged:'true'",
            "hanging:'true'",
            2572,
            true,
        ),
        ("chain", "axis:x", "waterlogged:'false'", 2573, true),
        (
            "lightning_rod",
            "waterlogged:'false'",
            "powered:'true'",
            2703,
            true,
        ),
        ("small_dripleaf", "facing:east", "half:lower", 2703, true),
        ("amethyst_cluster", "lit:'true'", "facing:up", 2712, false),
        ("decorated_pot", "cracked:'true'", "facing:west", 3442, true),
        ("torchflower_crop", "age:'2'", "age:'1'", 3443, false),
        ("player_head", "powered:'true'", "rotation:'8'", 3571, true),
        (
            "zombie_wall_head",
            "powered:'false'",
            "facing:west",
            3571,
            true,
        ),
    ] {
        for key in [field, unaffected] {
            let rule = format!("{name}={{Name:{name},Properties:{{{key}}}}}");
            let rules = Replacements::parse(&rule)?;
            let target = rules.named.values().next().unwrap();
            for version in [0, first - 1, first] {
                let ok = version == 0 || key == unaffected || (version >= first) == added;
                assert_eq!(
                    target.check_version(version).is_ok(),
                    ok,
                    "{rule} at {version}"
                );
            }
        }
    }
    let rules = Replacements::parse("lantern={Name:soul_lantern,Properties:{waterlogged:'true'}}")?;
    assert!(
        rules.named["minecraft:lantern"]
            .check_version(2571)
            .is_err()
    );
    for name in ["mod:bell", "mod:player_head", "minecraft:custom_head"] {
        let rules = Replacements::parse(&format!(
            "'{name}'={{Name:'{name}',Properties:{{powered:'true'}}}}"
        ))?;
        rules.named[name].check_version(2000)?;
    }
    Ok(())
}

#[test]
fn compact_placements_do_not_need_keys_to_identify_the_schema() -> Result<()> {
    for (name, fields, range) in [
        ("jigsaw", "facing:east", 0..2520),
        ("jigsaw", "orientation:east_up", 2520..i64::MAX),
        ("creaking_heart", "creaking:active", 0..4174),
        ("creaking_heart", "natural:'true'", 4174..i64::MAX),
        (
            "creaking_heart",
            "active:'true',natural:'false'",
            4174..4298,
        ),
        (
            "creaking_heart",
            "creaking_heart_state:awake",
            4298..i64::MAX,
        ),
    ] {
        let rule = format!("{name}={{Name:{name},Properties:{{{fields}}}}}");
        let rules = Replacements::parse(&rule)?;
        let target = rules.named.values().next().unwrap();
        for version in [2515, 2520, 4082, 4174, 4189, 4298] {
            assert_eq!(
                target.check_version(version).is_ok(),
                range.contains(&version),
                "{rule} at {version}"
            );
        }
    }
    Ok(())
}

#[test]
fn playlist_mode_is_unavailable_on_older_jukeboxes() -> Result<()> {
    let rules = Replacements::parse("jukebox={Name:jukebox,Properties:{playlist_mode:'true'}}")?;
    let rule = &rules.named["minecraft:jukebox"];
    for version in [5023, 5119, 5122] {
        assert!(rule.check_version(version).is_err());
    }
    for version in [0, 5124, 5136, 5141] {
        rule.check_version(version)?;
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
        ("mod:cauldron", "mod:cauldron"),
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
