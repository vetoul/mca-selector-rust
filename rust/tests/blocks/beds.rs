use super::*;
use fastnbt::ByteArray;

#[test]
fn numeric_beds_track_each_half_and_respect_the_color_version_boundary() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    for version in [0, 1124, 1125, 1343] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("beds");
        let dst = temp.path().join("result");
        let mut ids = vec![0; 4096];
        ids[..5].copy_from_slice(&[26, 26, 26, 26, 1]);
        let mut bits = vec![0; 2048];
        bits[..2].copy_from_slice(&[0xf7u8 as i8, 0xb3u8 as i8]);
        let section = nbt!({"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(bits)});
        let tile = |x, c| nbt!({"id":"minecraft:bed","x":x,"y":16,"z":0,"color":c,"Extra":"keep"});
        let colored = version >= 1125;
        let mut original = nbt!({"Level":{"xPos":-1,"zPos":0,"Sections":[section.clone()]}});
        if let Value::Compound(root) = &mut original {
            if version != 0 {
                root.insert("DataVersion".into(), Value::Int(version));
            }
            if colored && let Some(Value::Compound(level)) = root.get_mut("Level") {
                level.insert(
                    "TileEntities".into(),
                    nbt!([tile(-16, 14i8), tile(-15, 0i8), tile(-14, 15i8)]),
                );
            }
        }
        store(&src, "region", original.clone())?;
        let world = World::open(&src)?;
        for (name, want) in [
            ("bed", 4),
            ("red_bed", if colored { 1 } else { 4 }),
            ("white_bed", i64::from(colored)),
            ("bed,black_bed", 4),
        ] {
            let values = Overlay::preset(Metric::Blocks)
                .with_data(name)?
                .read(&src, Region(-1, 0))?;
            assert_eq!(values[31], want, "{version} {name}");
        }
        let count = if colored { 3 } else { 0 };
        for suffix in ["".to_string(), format!(" AND #TileEntities = {count}")] {
            for (name, found) in [
                ("red_bed", true),
                ("black_bed", colored),
                ("blue_bed", false),
            ] {
                let q = Query::parse(&format!("Palette contains {name}{suffix}"))?;
                assert_eq!(
                    world.count_selected(&q.run(&world, None)?),
                    u64::from(found),
                    "{version} {name} {suffix}"
                );
            }
        }
        for rules in ["bed=air,red_bed=stone", "stone=blue_bed"] {
            assert!(edit(&src, &dst, &format!(r#"ReplaceBlocks="{rules}""#)).is_err());
            assert!(!dst.exists());
        }
        let change = edit(
            &src,
            &dst,
            r#"ReplaceBlocks="red_bed=light_blue_bed,black_bed=bed""#,
        );
        if colored {
            change?;
            let after = read(&dst, "region")?;
            let level = get(&after, "Level").unwrap();
            assert_eq!(list(level, "Sections"), [section]);
            assert_eq!(
                list(level, "TileEntities"),
                [tile(-16, 3i8), tile(-15, 0i8), tile(-14, 15i8)]
            );
        } else {
            assert!(change.is_err());
            assert!(!dst.exists());
            edit(&src, &dst, "ReplaceBlocks=red_bed=air")?;
            let after = read(&dst, "region")?;
            let level = get(&after, "Level").unwrap();
            let Some(Value::ByteArray(ids)) = get(&list(level, "Sections")[0], "Blocks") else {
                panic!()
            };
            assert_eq!(&ids[..5], &[0, 0, 0, 0, 1]);
            assert!(get(level, "TileEntities").is_none());
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

fn beds(version: i32, first: u8, second: u8, color: i8) -> Value {
    let mut ids = vec![0; 4096];
    ids[..4].fill(26);
    ids[4] = 1;
    let mut bits = vec![0; 2048];
    bits[..2].copy_from_slice(&[first as i8, second as i8]);
    let section = nbt!({"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(bits),
        "SkyLight":ByteArray::new(vec![15;2048]),"BlockLight":ByteArray::new(vec![1;2048])});
    let mut level = nbt!({"xPos":-1,"zPos":0,"Sections":[section],"LightPopulated":1i8,
        "HeightMap":fastnbt::IntArray::new(vec![25;256]),
        "TileTicks":[{"i":"minecraft:bed","x":-15,"y":16,"z":0,"p":1,"t":10}]});
    if version >= 1125 {
        let tile = |x, c| {
            nbt!({"id":"minecraft:bed","x":x,"y":16,"z":0,"color":c,
            "Extra":{"name":"keep","flags":[1,2]}})
        };
        let Value::Compound(body) = &mut level else {
            unreachable!()
        };
        body.insert(
            "TileEntities".into(),
            nbt!([
                tile(-13, 0i8),
                tile(-15, color),
                tile(-16, color),
                tile(-14, 0i8)
            ]),
        );
    }
    if version == 0 {
        nbt!({"Level":level})
    } else {
        nbt!({"DataVersion":version,"Level":level})
    }
}

#[test]
fn occupied_changes_only_matching_heads_and_survives_recoloring() -> Result<()> {
    // Two pairs facing in opposite directions. The low nibble of the first
    // byte has a nonstandard foot flag that an occupancy edit must ignore.
    for version in [0, 1124, 1125, 1343] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("source");
        let before = beds(version, 0xf7, 0x19, 14);
        store(&src, "region", before.clone())?;
        let mut cases = vec![
            (
                "bed={Name:bed,Properties:{occupied:'false'}}",
                0xb7,
                0x19,
                14,
            ),
            (
                "red_bed={Name:red_bed,Properties:{occupied:'true'}}",
                0xf7,
                if version < 1125 { 0x1d } else { 0x19 },
                14,
            ),
            (
                "bed={Name:bed,Properties:{occupied:'true'}}",
                0xf7,
                0x1d,
                14,
            ),
        ];
        if version >= 1125 {
            cases.push((
                "red_bed={Name:blue_bed,Properties:{occupied:'false'}}",
                0xb7,
                0x19,
                11,
            ));
        }
        for (i, (rule, first, second, color)) in cases.into_iter().enumerate() {
            let dst = temp.path().join(format!("result{i}"));
            edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#))?;
            assert_eq!(
                read(&dst, "region")?,
                beds(version, first, second, color),
                "{version} {rule}"
            );
        }
        assert_eq!(read(&src, "region")?, before);
    }
    Ok(())
}

#[test]
fn unsupported_bed_edits_leave_no_output() -> Result<()> {
    for version in [1124, 1343] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("source");
        let before = beds(version, 0xf7, 0x19, 14);
        store(&src, "region", before.clone())?;
        let dst = temp.path().join("result");
        let mut invalid = vec![
            "bed={Name:bed,Properties:{occupied:yes}}",
            "red_bed={Name:red_bed,Properties:{occupied:'false',part:head}}",
            "red_bed={Name:red_bed,Properties:{occupied:'true'}};{id:bed,color:0}",
            "stone={Name:red_bed,Properties:{occupied:'false'}}",
        ];
        if version < 1125 {
            invalid.push("red_bed={Name:blue_bed,Properties:{occupied:'false'}}");
        }
        for rule in invalid {
            assert!(
                edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#)).is_err(),
                "{rule}"
            );
            assert!(!dst.exists());
            assert_eq!(read(&src, "region")?, before);
        }
    }
    Ok(())
}

#[test]
fn adding_a_missing_color_record_keeps_the_scheduled_update() -> Result<()> {
    fn tiles(root: &mut Value) -> &mut Vec<Value> {
        let Value::Compound(tags) = root else {
            unreachable!()
        };
        let Some(Value::Compound(level)) = tags.get_mut("Level") else {
            unreachable!()
        };
        let Some(Value::List(records)) = level.get_mut("TileEntities") else {
            unreachable!()
        };
        records
    }

    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let mut before = beds(1343, 0xf7, 0x19, 14);
    tiles(&mut before).remove(1); // Head at x=-15
    store(&src, "region", before.clone())?;
    for (i, (rule, data)) in [
        ("bed=blue_bed", 0xf7),
        ("bed={Name:blue_bed,Properties:{occupied:'false'}}", 0xb7),
    ]
    .into_iter()
    .enumerate()
    {
        let dst = temp.path().join(format!("result{i}"));
        edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#))?;
        let mut expected = beds(1343, data, 0x19, 11);
        let records = tiles(&mut expected);
        records.remove(1);
        for rec in records.iter_mut() {
            let Value::Compound(tile) = rec else {
                unreachable!()
            };
            tile.insert("color".into(), Value::Byte(11));
        }
        records.push(nbt!({"id":"minecraft:bed","x":-15,"y":16,"z":0,"color":11}));
        assert_eq!(read(&dst, "region")?, expected);
    }
    assert_eq!(read(&src, "region")?, before);
    Ok(())
}
