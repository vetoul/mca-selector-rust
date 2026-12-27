use super::*;
use fastnbt::ByteArray;

fn fixture(ids: [i8; 4], meta: [u8; 2]) -> Value {
    let mut blocks = vec![0i8; 4096];
    let mut data = vec![0i8; 2048];
    blocks[..4].copy_from_slice(&ids);
    data[..2].copy_from_slice(&meta.map(|v| v as i8));
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,
        "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(data)}],
        "TileEntities":[{"id":"minecraft:piston","x":-13,"y":0,"z":0,
            "blockId":1,"blockData":0,"facing":5,"progress":0.5f32,"extending":1i8}]}})
}

#[test]
fn bases_keep_their_facing_and_extension_without_editing_other_parts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    // Extended east-facing base, matching head, retracted sticky base and moving block.
    let original = fixture([33, 34, 29, 36], [0x5d, 0x52]);
    store(&src, "region", original.clone())?;
    for (name, rules, expected) in [
        (
            "bases",
            "piston=sticky_piston,sticky_piston=piston",
            [0x5d, 0x52],
        ),
        (
            "parts",
            "piston=sticky_piston,piston_head={Name:piston_head,Properties:{type:sticky}},sticky_piston={Name:piston,Properties:{facing:up}}",
            [0xdd, 0x51],
        ),
    ] {
        let dst = tmp.path().join(name);
        edit(&src, &dst, &format!(r#"ReplaceBlocks="{rules}""#))?;
        let output = read(&dst, "region")?;
        let want = fixture([29, 34, 33, 36], expected);
        for field in ["Sections", "TileEntities"] {
            assert_eq!(
                list(get(&output, "Level").unwrap(), field),
                list(get(&want, "Level").unwrap(), field)
            );
        }
    }
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn reserved_direction_requires_an_explicit_repair() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    let dst = tmp.path().join("output");
    let original = fixture([33, 29, 34, 36], [0x76, 0x52]);
    store(&src, "region", original.clone())?;
    for rule in [
        "piston=sticky_piston",
        "sticky_piston={Name:piston,Properties:{extended:'true'}}",
    ] {
        let error = edit(&src, &dst, &format!(r#"ReplaceBlocks="{rule}""#)).unwrap_err();
        assert!(
            format!("{error:#}").contains("numeric blocks cannot store"),
            "{error:#}"
        );
        assert!(!dst.exists());
    }
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="piston={Name:sticky_piston,Properties:{facing:west}},sticky_piston={Name:piston,Properties:{facing:up}}""#,
    )?;
    let output = read(&dst, "region")?;
    let expected = fixture([29, 33, 34, 36], [0x14, 0x52]);
    assert_eq!(
        list(get(&output, "Level").unwrap(), "Sections"),
        list(get(&expected, "Level").unwrap(), "Sections")
    );
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}
