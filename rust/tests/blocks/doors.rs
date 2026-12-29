use super::*;
use fastnbt::ByteArray;

fn numeric(top: i8, meta: u8, high: u8) -> Value {
    let section = |y: i8, slot: usize, id: i8, data: u8, high: u8| {
        let mut ids = vec![0i8; 4096];
        let mut bits = vec![0i8; 2048];
        let mut add = vec![0i8; 2048];
        // The even neighbor is an unrelated extended ID with the same low byte.
        ids[slot - 1] = 64;
        ids[slot] = id;
        if y == 4 {
            // A known opaque block makes the modded column height unambiguous.
            ids[256] = 1;
        } else {
            // The sunflower rule needs placement context in this section.
            // The other door half can still use the direct table.
            ids[4] = 175_u8 as i8;
            ids[260] = 175_u8 as i8;
            bits[130] = 10;
        }
        bits[slot / 2] = ((data << 4) | 6) as i8;
        add[slot / 2] = ((high << 4) | 1) as i8;
        nbt!({"Y":y,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(bits),"Add":ByteArray::new(add)})
    };
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[section(4,1,top,meta,high),section(3,3841,64,2,0)]}})
}

#[test]
fn numeric_door_overrides_use_the_correct_half_in_reversed_sections() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let original = numeric(64, 11, 0);
    store(&src, "region", original.clone())?;
    for (i, extra) in ["", ",sunflower=lilac"].iter().enumerate() {
        let dst = tmp.path().join(i.to_string());
        let fields = format!(
            r#"ReplaceBlocks="wooden_door={{Name:iron_door,Properties:{{open:'true',hinge:left}}}}{extra}""#
        );
        edit(&src, &dst, &fields)?;
        let new = read(&dst, "region")?;
        let sections = list(get(&new, "Level").unwrap(), "Sections");
        for (s, slot, expected) in [(0, 1, 0xa6), (1, 3841, 0x66)] {
            let Some(Value::ByteArray(ids)) = get(&sections[s], "Blocks") else {
                panic!()
            };
            let Some(Value::ByteArray(bits)) = get(&sections[s], "Data") else {
                panic!()
            };
            let Some(Value::ByteArray(add)) = get(&sections[s], "Add") else {
                panic!()
            };
            assert_eq!(&ids[slot - 1..=slot], &[64, 71]);
            assert_eq!(bits[slot / 2] as u8, expected);
            assert_eq!(add[slot / 2], 1);
            if s == 1 {
                assert_eq!((bits[2], bits[130]), (i as i8, 10));
            }
        }
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn incomplete_and_reserved_numeric_pairs_abort_without_publishing_a_copy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for (i, (id, data, high)) in [(0, 0, 0), (64, 8, 1), (64, 3, 0), (71, 8, 0), (64, 12, 0)]
        .into_iter()
        .enumerate()
    {
        let src = tmp.path().join(format!("source-{i}"));
        let dst = tmp.path().join(format!("output-{i}"));
        let original = numeric(id, data, high);
        store(&src, "region", original.clone())?;
        // Even two changes to the same destination must agree on the source.
        let fields = concat!(
            r#"ReplaceBlocks="oak_door={Name:birch_door,Properties:{hinge:right}},"#,
            r#"iron_door={Name:birch_door,Properties:{hinge:right}}""#
        );
        let error = edit(&src, &dst, fields).unwrap_err();
        assert!(format!("{error:#}").contains("door"), "{error:#}");
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn named_door_patch_keeps_extensions_and_does_not_disturb_a_noop() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let door = |half: &str, open: &str| {
        nbt!({"id":"minecraft:oak_door","custom":9i8,
        "properties":{"open":open,"half":half,"hinge":"right","powered":"false","facing":"north"}})
    };
    let fixture = |half: &str| {
        let mut words = vec![0i64; 256];
        words[0] = 1;
        words[16] = 2;
        nbt!({"DataVersion":5141,"xPos":-1,"zPos":0,"yPos":-4,
            "sections":[{"Y":-3i8,"block_states":{"data":LongArray::new(words),
                "palette":[{"":"minecraft:air"},door("lower","false"),door(half,"false"),door("unused","true")]}}],
            "block_ticks":[{"i":"minecraft:oak_door","x":-16,"y":-48,"z":0}]})
    };
    let old = fixture("upper");
    store(&src, "region", old.clone())?;
    let dst = tmp.path().join("same");
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="oak_door={Name:oak_door,Properties:{open:'false'}}""#,
    )?;
    assert_eq!(read(&dst, "region")?, old);
    let dst = tmp.path().join("opened");
    let fields = r#"ReplaceBlocks="oak_door={Name:oak_door,Properties:{open:'true'}}""#;
    edit(&src, &dst, fields)?;
    let new = read(&dst, "region")?;
    let section = &list(&new, "sections")[0];
    let palette = list(get(section, "block_states").unwrap(), "palette");
    for half in ["lower", "upper"] {
        assert!(palette.contains(&door(half, "true")));
    }
    assert_eq!(read(&src, "region")?, old);
    let broken = tmp.path().join("broken");
    store(&broken, "region", fixture("side"))?;
    let dst = tmp.path().join("invalid");
    assert!(edit(&broken, &dst, fields).is_err());
    assert!(!dst.exists());
    Ok(())
}

#[test]
fn only_vanilla_door_patches_require_door_properties() {
    for invalid in [
        "facing:up",
        "open:'yes'",
        "powered:'2'",
        "hinge:inner",
        "shape:straight",
    ] {
        let fields =
            format!(r#"ReplaceBlocks="oak_door={{Name:oak_door,Properties:{{{invalid}}}}}""#);
        assert!(Changes::parse(&fields, false).is_err(), "{invalid}");
    }
    for source in ["mod:oak_door", "oak_trapdoor", "stone"] {
        let fields =
            format!(r#"ReplaceBlocks="{source}={{Name:oak_door,Properties:{{custom:on}}}}""#);
        assert!(Changes::parse(&fields, false).is_ok(), "{source}");
    }
}
