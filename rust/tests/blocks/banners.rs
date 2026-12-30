use super::*;
use fastnbt::ByteArray;

#[test]
fn numeric_banners_keep_custom_fields_and_create_new_records() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
    };
    for (version, id) in [(169, "Banner"), (1343, "minecraft:banner")] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("banners");
        let dst = temp.path().join("result");
        let mut ids = vec![0i8; 4096];
        ids[..4].copy_from_slice(&[-80, -79, 1, -79]);
        let mut data = vec![0i8; 2048];
        data[..2].copy_from_slice(&[0x5d, 0x40]);
        let banner = |x, base| {
            nbt!({"id":id,"x":x,"y":16,"z":0,"Base":base,
            "CustomName":"Original","Patterns":[{"Color":1,"Pattern":"cre"}]})
        };
        let original = nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,
            "Sections":[{"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}],
            "TileEntities":[banner(-16,1i16),banner(-15,4i16)],
            "TileTicks":[{"x":-16,"y":16,"z":0},{"x":-15,"y":16,"z":0},{"x":-13,"y":16,"z":0}]
        }});
        store(&src, "region", original.clone())?;
        let world = World::open(&src)?;
        for (id, count) in [
            ("red_banner", 1),
            ("red_wall_banner", 0),
            ("blue_wall_banner", 1),
            ("standing_banner", 1),
            ("wall_banner", 2),
            ("blue_wall_banner,wall_banner", 2),
            ("white_wall_banner", 0),
        ] {
            let counts = Overlay::preset(Metric::Blocks)
                .with_data(id)?
                .read(&src, Region(-1, 0))?;
            assert_eq!(counts[31], count, "{id}");
        }
        for suffix in ["", " AND #TileEntities = 2"] {
            let q = Query::parse(&format!(
                r#"Palette = "air,stone,red_banner,wall_banner"{suffix}"#
            ))?;
            assert_eq!(world.count_selected(&q.run(&world, None)?), 1);
        }
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="red_banner=light_blue_banner,blue_wall_banner=white_banner,stone=red_wall_banner""#,
        )?;
        let after = read(&dst, "region")?;
        let level = get(&after, "Level").unwrap();
        let section = &list(level, "Sections")[0];
        let Some(Value::ByteArray(ids)) = get(section, "Blocks") else {
            panic!()
        };
        let Some(Value::ByteArray(bits)) = get(section, "Data") else {
            panic!()
        };
        assert_eq!(&ids[..4], &[-80, -80, -79, -79]);
        assert_eq!(&bits[..2], &[0x0d, 0x42]);
        assert_eq!(
            list(level, "TileEntities"),
            [
                banner(-16, 12i16),
                banner(-15, 15i16),
                nbt!({"id":id,"x":-14,"y":16,"z":0,"Base":1})
            ]
        );
        // Recoloring keeps the tick. Changing mounts replaces the numeric block.
        assert_eq!(
            list(level, "TileTicks"),
            [nbt!({"x":-16,"y":16,"z":0}), nbt!({"x":-13,"y":16,"z":0})]
        );
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

fn banner(i: i32, base: i16, id: &str) -> Value {
    nbt!({"id":id, "x":i-16, "y":16, "z":0, "Base":base, "CustomName":"Original",
        "Patterns":[{"Color":1,"Pattern":"cre"},{"Color":3,"Pattern":"bs"}],
        "extra":{"value":123i64,"list":[]}})
}

fn sample(version: i32, id: &str) -> Value {
    let mut ids = vec![0i8; 4096];
    let mut data = vec![0i8; 2048];
    let mut add = vec![0i8; 2048];
    // Two pairs with different colors, two missing records, then extended
    // IDs with matching low bytes and banner data that must stay untouched.
    ids[..8].copy_from_slice(&[-80, -79, -80, -79, -80, -79, -80, -79]);
    data[..4].copy_from_slice(&[0x53, 0x2f, 0x38, 0x4a]);
    add[3] = 0x11;
    ids[262..264].fill(1);
    nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":1i8, "Blocks":ByteArray::new(ids),
            "Data":ByteArray::new(data),"Add":ByteArray::new(add)}],
        "TileEntities":[banner(0,1,id),banner(1,4,id),banner(2,4,id),banner(3,1,id),
                        banner(6,1,id),banner(7,4,id)],
        "TileTicks":[{"x":-14,"y":16,"z":0},{"x":-10,"y":16,"z":0}]
    }})
}

fn check_section(level: &Value, ids: [i8; 6], meta: [u8; 3]) {
    let section = &list(level, "Sections")[0];
    let Some(Value::ByteArray(blocks)) = get(section, "Blocks") else {
        panic!()
    };
    let Some(Value::ByteArray(data)) = get(section, "Data") else {
        panic!()
    };
    let Some(Value::ByteArray(add)) = get(section, "Add") else {
        panic!()
    };
    assert_eq!(&blocks[..6], &ids);
    assert_eq!(&data[..3], &meta.map(|m| m as i8));
    assert_eq!(&blocks[6..8], &[-80, -79]);
    assert_eq!(data[3], 0x4a);
    assert_eq!(add[3], 0x11);
}

#[test]
fn explicit_turns_recolors_and_identity_edits_preserve_pattern_data() -> Result<()> {
    for (version, id) in [(169, "Banner"), (1343, "minecraft:banner")] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("input");
        let dst = temp.path().join("edited");
        let original = sample(version, id);
        store(&src, "region", original.clone())?;
        // Turn red, turn and recolor blue on the wall, leave blue standing
        // unchanged, and recolor the other wall banner without turning it.
        edit(
            &src,
            &dst,
            concat!(
                "ReplaceBlocks=\"red_banner={Name:red_banner,Properties:{rotation:'12'}},",
                "blue_wall_banner={Name:yellow_wall_banner,Properties:{facing:west}},",
                "blue_banner={Name:blue_banner,Properties:{rotation:'15'}},",
                "red_wall_banner={Name:black_wall_banner,Properties:{facing:north}}\"",
            ),
        )?;
        let after = read(&dst, "region")?;
        let level = get(&after, "Level").unwrap();
        check_section(level, [-80, -79, -80, -79, -80, -79], [0x4c, 0x2f, 0x38]);
        assert_eq!(
            list(level, "TileEntities"),
            [
                banner(0, 1, id),
                banner(1, 11, id),
                banner(2, 4, id),
                banner(3, 0, id),
                banner(6, 1, id),
                banner(7, 4, id)
            ]
        );
        assert_eq!(
            list(level, "TileTicks"),
            list(get(&original, "Level").unwrap(), "TileTicks")
        );
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn generic_sources_can_change_mount_or_restore_a_missing_color_record() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("edited");
    let id = "minecraft:banner";
    let original = sample(1343, id);
    store(&src, "region", original.clone())?;
    // Existing colors follow a mount change. Slot five already faces south
    // but needs a banner record to store the requested color.
    edit(
        &src,
        &dst,
        concat!(
            "ReplaceBlocks=\"standing_banner={Name:wall_banner,Properties:{facing:east}},",
            "wall_banner={Name:red_wall_banner,Properties:{facing:south}}\"",
        ),
    )?;
    let after = read(&dst, "region")?;
    let level = get(&after, "Level").unwrap();
    check_section(level, [-79; 6], [0x35; 3]);
    assert_eq!(
        list(level, "TileEntities"),
        [
            banner(0, 1, id),
            banner(1, 1, id),
            banner(2, 4, id),
            banner(3, 1, id),
            banner(6, 1, id),
            banner(7, 4, id),
            nbt!({"id":id,"Base":15,"x":-12,"y":16,"z":0}),
            nbt!({"id":id,"Base":1,"x":-11,"y":16,"z":0}),
        ]
    );
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn invalid_orientations_abort_before_publishing() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("edited");
    let original = sample(1343, "minecraft:banner");
    store(&src, "region", original.clone())?;
    for (target, props) in [
        ("red_banner", "rotation:'16'"),
        ("standing_banner", "rotation:'-1'"),
        ("blue_banner", "facing:east"),
        ("red_wall_banner", "facing:up"),
        ("wall_banner", "rotation:'2'"),
        ("blue_wall_banner", "facing:west,waterlogged:'true'"),
    ] {
        let rule =
            format!(r#"ReplaceBlocks="red_banner={{Name:{target},Properties:{{{props}}}}}""#);
        let err = edit(&src, &dst, &rule).unwrap_err();
        if target == "red_banner" {
            let issue = err
                .downcast_ref::<mca_selector::changes::BlockPropertyError>()
                .expect("the same-block rule should fail before reading metadata");
            assert_eq!(issue.block, "minecraft:red_banner");
            assert_eq!(issue.key, "rotation");
            assert!(matches!(
                issue.problem,
                mca_selector::changes::PropertyProblem::Value(_)
            ));
        } else {
            assert!(
                format!("{err:#}").contains("numeric blocks cannot store"),
                "{err:#}"
            );
        }
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}
