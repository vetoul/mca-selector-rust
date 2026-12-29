//! All three command modes use one block entity. Treat the saved text as opaque data.
use super::*;
use fastnbt::ByteArray;

const MODES: [(&str, u8); 3] = [
    ("command_block", 137),
    ("repeating_command_block", 210),
    ("chain_command_block", 211),
];

fn entity(x: i32, y: i32, z: i32) -> Value {
    nbt!({
        "id":"minecraft:command_block", "x":x, "y":y, "z":z,
        "Command":format!("fixture {x} {z} 雪"), "auto":0i8, "powered":0i8,
        "conditionMet":1i8, "LastExecution":1234567890123i64, "SuccessCount":7,
        "TrackOutput":1i8, "CustomName":"kept", "Extra":{"flag":1i8}
    })
}

#[test]
fn named_swaps_keep_properties_and_the_original_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for compact in [false, true] {
        let dir = tmp.path().join(if compact { "compact" } else { "classic" });
        let src = dir.join("world");
        let state = |mode: &str, facing: &str, conditional: &str| {
            let name = format!("minecraft:{mode}");
            let props = nbt!({"facing":facing,"conditional":conditional});
            if compact {
                nbt!({"id":name,"properties":props})
            } else {
                nbt!({"Name":name,"Properties":props})
            }
        };
        let air = if compact {
            nbt!({"":"minecraft:air"})
        } else {
            nbt!({"Name":"minecraft:air"})
        };
        let blocks = vec![
            air.clone(),
            state("command_block", "east", "true"),
            state("repeating_command_block", "north", "false"),
            state("chain_command_block", "up", "true"),
        ];
        let mut data = vec![0i64; 256];
        data[0] = 0x321;
        let records: Vec<_> = (-16..-13).map(|x| entity(x, -16, 0)).collect();
        let original = nbt!({"DataVersion":if compact {5000} else {3465},"xPos":-1,"zPos":0,"yPos":-4,
            "sections":[{"Y":-1i8,"block_states":{"palette":blocks,"data":LongArray::new(data)}}],
            "block_entities":records.clone(),"block_ticks":[{"x":-16,"y":-16,"z":0,"i":"minecraft:command_block"}]});
        store(&src, "region", original.clone())?;
        let dst = dir.join("swap");
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="command_block=repeating_command_block,repeating_command_block=chain_command_block,chain_command_block=command_block""#,
        )?;
        let result = read(&dst, "region")?;
        assert_eq!(list(&result, "block_entities").len(), 3);
        assert_eq!(list(&result, "block_entities"), records);
        assert!(list(&result, "block_ticks").is_empty());
        let pal = get(&list(&result, "sections")[0], "block_states").unwrap();
        let expected = [
            state("repeating_command_block", "east", "true"),
            state("chain_command_block", "north", "false"),
            state("command_block", "up", "true"),
        ];
        let Some(Value::LongArray(packed)) = get(pal, "data") else {
            panic!("missing palette indices")
        };
        let palette = list(pal, "palette");
        assert_eq!(palette.len(), 4);
        for i in 0..4096 {
            let index = (packed[i / 16] >> (4 * (i % 16))) & 15;
            assert_eq!(
                &palette[index as usize],
                expected.get(i).unwrap_or(&air),
                "slot {i}"
            );
        }
        let patched = dir.join("patched");
        edit(
            &src,
            &patched,
            concat!(
                r#"ReplaceBlocks="command_block={Name:command_block,Properties:{facing:down}},"#,
                r#"repeating_command_block={Name:chain_command_block,Properties:{conditional:'true'}}""#
            ),
        )?;
        let result = read(&patched, "region")?;
        assert_eq!(list(&result, "block_entities"), records);
        assert_eq!(list(&result, "block_ticks"), list(&original, "block_ticks"));
        let pal = get(&list(&result, "sections")[0], "block_states").unwrap();
        let Some(Value::LongArray(packed)) = get(pal, "data") else {
            panic!("missing palette indices")
        };
        let palette = list(pal, "palette");
        let first = |shift: u32| &palette[((packed[0] >> shift) & 15) as usize];
        assert_eq!(first(0), &state("command_block", "down", "true"));
        assert_eq!(first(4), &state("chain_command_block", "north", "true"));
        assert_eq!(first(8), &state("chain_command_block", "up", "true"));
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn only_vanilla_mode_changes_without_a_template_reuse_commands() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("world");
    let dst = tmp.path().join("edit");
    let mut data = vec![0i64; 256];
    data[0] = 0x4321;
    let records: Vec<_> = (-16..-12).map(|x| entity(x, -16, 0)).collect();
    let original = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,
        "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:air"},
            {"Name":"minecraft:command_block"},{"Name":"mod:command_block"},
            {"Name":"minecraft:repeating_command_block"},{"Name":"minecraft:chain_command_block"}],
            "data":LongArray::new(data)}}],"block_entities":records.clone()});
    store(&src, "region", original.clone())?;
    edit(
        &src,
        &dst,
        concat!(
            r#"ReplaceBlocks="command_block=chain_command_block;{id:'minecraft:command_block',CustomName:'New'},"#,
            r#"mod:command_block=command_block,repeating_command_block=stone,chain_command_block={Name:command_block,Properties:{facing:west,conditional:'false'}}""#
        ),
    )?;
    let result = read(&dst, "region")?;
    let entities = list(&result, "block_entities");
    assert_eq!(entities.len(), 2);
    assert_eq!(entities[0], records[3]);
    assert_eq!(
        entities[1],
        nbt!({"id":"minecraft:command_block","CustomName":"New","x":-16,"y":-16,"z":0})
    );
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn numeric_overrides_retain_unspecified_bits_and_reject_reserved_directions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (meta, props, expected) in [
        (10, "facing:east", Some(13)),
        (13, "conditional:'false'", Some(5)),
        (13, "facing:invalid", None),
        (14, "", None),
        (14, "conditional:'false'", None),
        (14, "facing:up", Some(9)),
    ] {
        let case = tempfile::tempdir_in(tmp.path())?;
        let src = case.path().join("world");
        let dst = case.path().join("edited");
        let mut blocks = vec![0i8; 4096];
        blocks[0] = 137u8 as i8;
        let mut data = vec![0i8; 2048];
        data[0] = meta;
        let record =
            nbt!({"id":"Control","x":-16,"y":0,"z":0,"Command":"fixture","auto":1i8,"powered":1i8});
        let original = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(data)}],
            "TileEntities":[record.clone()]}});
        store(&src, "region", original.clone())?;
        let target = if props.is_empty() {
            "chain_command_block".to_owned()
        } else {
            format!("{{Name:chain_command_block,Properties:{{{props}}}}}")
        };
        let result = edit(
            &src,
            &dst,
            &format!(r#"ReplaceBlocks="command_block={target}""#),
        );
        if let Some(expected) = expected {
            result?;
            let output = read(&dst, "region")?;
            let level = get(&output, "Level").unwrap();
            assert_eq!(list(level, "TileEntities"), [record]);
            let section = &list(level, "Sections")[0];
            for (key, value) in [("Blocks", 211u8 as i8), ("Data", expected)] {
                let Some(Value::ByteArray(actual)) = get(section, key) else {
                    panic!("missing {key}")
                };
                assert_eq!(actual[0], value, "{meta} {props} {key}");
            }
        } else {
            let error = result.unwrap_err();
            let reason = if props == "facing:invalid" {
                // A bad property fails at rule parsing, before reading any
                // chunks. Reserved source bits require the numeric decoder.
                "invalid minecraft:chain_command_block facing"
            } else {
                "numeric blocks cannot store"
            };
            assert!(format!("{error:#}").contains(reason), "{error:#}");
            assert!(!dst.exists());
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn numeric_swaps_preserve_all_twelve_registered_states_per_mode() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (from, id) in MODES {
        let mut blocks = vec![0i8; 4096];
        let mut data = vec![0i8; 2048];
        let mut high = vec![0i8; 2048];
        let mut records = Vec::new();
        for meta in (0..6).chain(8..14) {
            blocks[meta] = id as i8;
            data[meta / 2] |= (meta << ((meta % 2) * 4)) as i8;
            records.push(entity(meta as i32 - 16, 0, 0));
        }
        // Same low byte, unrelated extended ID covered by a solid roof.
        blocks[15] = id as i8;
        high[7] = 0x10;
        blocks[271] = 1;
        records.push(entity(-1, 0, 0));
        let src = tmp.path().join(from);
        let original = nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks.clone()),"Data":ByteArray::new(data.clone()),"Add":ByteArray::new(high.clone())}],
            "TileEntities":records.clone()}});
        store(&src, "region", original.clone())?;
        for (to, target) in MODES {
            if id == target {
                continue;
            }
            let dst = tmp.path().join(format!("{from}-{to}"));
            edit(&src, &dst, &format!("ReplaceBlocks={from}={to}"))?;
            let result = read(&dst, "region")?;
            let level = get(&result, "Level").unwrap();
            assert_eq!(
                list(level, "TileEntities").len(),
                records.len(),
                "{from} -> {to}"
            );
            assert_eq!(list(level, "TileEntities"), records);
            let section = &list(level, "Sections")[0];
            let mut expected = blocks.clone();
            for meta in (0..6).chain(8..14) {
                expected[meta] = target as i8;
            }
            for (key, values) in [
                ("Blocks", expected),
                ("Data", data.clone()),
                ("Add", high.clone()),
            ] {
                assert_eq!(
                    get(section, key),
                    Some(&Value::ByteArray(ByteArray::new(values))),
                    "{from} -> {to} {key}"
                );
            }
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}
