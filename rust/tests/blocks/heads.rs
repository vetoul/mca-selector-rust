use super::*;
use fastnbt::ByteArray;

fn player(x: i32, rot: i8) -> Value {
    nbt!({"id":"minecraft:skull", "x":x, "y":16, "z":0, "SkullType":3i8, "Rot":rot,
          "Owner":{"Name":"Test","Properties":{"textures":[{"Value":"skin","Signature":"sig"}]}},
          "Extra":{"data":123i64}})
}

fn source() -> Value {
    let mut ids = vec![0; 4096];
    ids[..7].fill(144u8 as i8);
    ids[5] = 1;
    let mut data = vec![0; 2048];
    data[..4].copy_from_slice(&[0x09, 0x5b, 0x04, 0x01]);
    let mut missing = player(-15, 0);
    if let Value::Compound(tag) = &mut missing {
        tag.remove("Rot");
    }
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":1i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data)}],
        "TileEntities":[player(-16, 7),missing,player(-14, 11),player(-13, 6),
            {"id":"minecraft:skull","x":-12,"y":16,"z":0,"SkullType":4i8,"Rot":9i8},
            player(-10, 0)],
        "TileTicks":[{"x":-16,"y":16,"z":0},{"x":-13,"y":16,"z":0},{"x":-10,"y":16,"z":0}]
    }})
}

#[test]
fn explicit_orientations_preserve_skins_drop_flags_and_unchanged_ticks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("edited");
    let original = source();
    store(&src, "region", original.clone())?;
    let rules = concat!(
        r#"ReplaceBlocks="player_head={Name:player_head,Properties:{rotation:'0'}},"#,
        "player_wall_head={Name:player_wall_head,Properties:{facing:east}},",
        "creeper_wall_head={Name:dragon_head,Properties:{rotation:'15'}},",
        r#"stone={Name:skeleton_wall_skull,Properties:{facing:south}}""#
    );
    edit(&src, &dst, rules)?;
    let result = read(&dst, "region")?;
    let level = get(&result, "Level").unwrap();
    let section = &list(level, "Sections")[0];
    let Some(Value::ByteArray(bits)) = get(section, "Data") else {
        panic!()
    };
    assert_eq!(&bits[..4], &[0x09, 0x5d, 0x31, 0x01]);
    assert_eq!(
        list(level, "TileEntities"),
        [
            player(-16, 0),
            player(-15, 0),
            player(-14, 11),
            player(-13, 6),
            player(-10, 0),
            nbt!({"id":"minecraft:skull","x":-12,"y":16,"z":0,"SkullType":5i8,"Rot":15i8}),
            nbt!({"id":"minecraft:skull","x":-11,"y":16,"z":0,"SkullType":0i8,"Rot":0i8})
        ]
    );
    assert_eq!(
        list(level, "TileTicks"),
        list(get(&original, "Level").unwrap(), "TileTicks")
    );
    assert_eq!(read(&src, "region")?, original);
    let repeat = temp.path().join("repeat");
    edit(&dst, &repeat, rules)?;
    assert_eq!(read(&repeat, "region")?, result);
    Ok(())
}

#[test]
fn invalid_or_ambiguous_orientation_leaves_no_output() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("edited");
    let original = source();
    store(&src, "region", original.clone())?;
    for (target, props) in [
        ("player_head", "rotation:'16'"),
        ("player_head", "rotation:'-1'"),
        ("player_head", "rotation:'01'"),
        ("dragon_head", "facing:east"),
        ("player_wall_head", "facing:up"),
        ("wither_skeleton_wall_skull", "rotation:'2'"),
        ("zombie_wall_head", "facing:west,rotation:'5'"),
        ("skull", "rotation:'0'"),
    ] {
        let rule = format!(
            r#"ReplaceBlocks="stone=air,player_head={{Name:{target},Properties:{{{props}}}}}""#
        );
        let err = edit(&src, &dst, &rule).unwrap_err();
        // Same-block rotation errors are now caught at rule parsing,
        // before the numeric chunk or its block entities are inspected.
        if target == "player_head" {
            let issue = err
                .downcast_ref::<mca_selector::changes::BlockPropertyError>()
                .expect("invalid rotation should identify the property");
            assert_eq!(issue.block, "minecraft:player_head");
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
    let conflict = r#"ReplaceBlocks="player_head={Name:player_head,Properties:{rotation:'1'}};{id:'minecraft:skull',SkullType:3b,Rot:5b}""#;
    let err = edit(&src, &dst, conflict).unwrap_err();
    assert!(
        format!("{err:#}").contains("numeric blocks cannot store"),
        "{err:#}"
    );
    assert!(!dst.exists());
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn broad_source_can_remount_known_skulls_without_copying_other_owners() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input");
    let dst = temp.path().join("edited");
    let original = source();
    store(&src, "region", original.clone())?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="skull={Name:player_head,Properties:{rotation:'2'}}""#,
    )?;
    let result = read(&dst, "region")?;
    let level = get(&result, "Level").unwrap();
    let Some(Value::ByteArray(bits)) = get(&list(level, "Sections")[0], "Data") else {
        panic!()
    };
    assert_eq!(&bits[..4], &[0x09, 0x19, 0x01, 0x01]);
    assert_eq!(
        list(level, "TileEntities"),
        [
            player(-16, 2),
            player(-15, 2),
            player(-14, 2),
            player(-13, 2),
            player(-10, 2),
            nbt!({"id":"minecraft:skull","x":-12,"y":16,"z":0,"SkullType":3i8,"Rot":2i8})
        ]
    );
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}
