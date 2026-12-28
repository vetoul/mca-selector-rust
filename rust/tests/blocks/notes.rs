//! A pitch or power change must preserve everything else at the same position.
use super::*;
use fastnbt::ByteArray;

const RETUNE: &str = r#"ReplaceBlocks="note_block={Name:note_block,Properties:{note:'24'}}""#;

fn numeric(tiles: Vec<Value>, extended: bool) -> Value {
    let mut blocks = vec![0i8; 4096];
    blocks[..4].copy_from_slice(&[25, 1, 25, 25]);
    let mut add = vec![0i8; 2048];
    if extended {
        add[1] = 0x10; // The fourth block is 281, not a third note block.
    } else {
        blocks[3] = 0;
    }
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"LightPopulated":1i8,
        "Sections":[{"Y":1i8,"Blocks":ByteArray::new(blocks),
            "Add":ByteArray::new(add),"Data":ByteArray::new(vec![0;2048])}],
        "TileEntities":tiles,
        "TileTicks":[{"i":"minecraft:noteblock","x":-16,"y":16,"z":0,"t":6,"p":1},
                     {"i":"minecraft:stone","x":-15,"y":16,"z":0,"t":3,"p":0}]}})
}

fn tile(id: &str, x: i32, pitch: i8, powered: i8) -> Value {
    nbt!({"id":id,"x":x,"y":16,"z":0,"note":pitch,"powered":powered,
        "custom":{"label":"kept","stamp":1234567890123i64}})
}

fn records(pitch: i8, powered: i8) -> Vec<Value> {
    vec![
        tile("minecraft:noteblock", -14, 24, powered),
        tile("mod:noteblock", -13, 9, 1),
        tile("Music", -16, pitch, 1),
    ]
}

#[test]
fn numeric_updates_only_requested_bytes_and_keep_ticks_and_extended_ids() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    let original = numeric(records(0, 0), true);
    store(&src, "region", original.clone())?;
    for (name, fields, expected) in [
        ("pitch", RETUNE, records(24, 0)),
        (
            "power",
            r#"ReplaceBlocks="noteblock={Name:note_block,Properties:{powered:'true'}}""#,
            records(0, 1),
        ),
        (
            "both",
            r#"ReplaceBlocks="note_block={Name:note_block,Properties:{powered:'true',note:'24'}}""#,
            records(24, 1),
        ),
    ] {
        let dst = tmp.path().join(name);
        edit(&src, &dst, fields)?;
        assert_eq!(read(&dst, "region")?, numeric(expected, true));
        let again = dst.with_extension("again");
        edit(&dst, &again, fields)?;
        assert_eq!(
            fs::read(dst.join("region/r.-1.0.mca"))?,
            fs::read(again.join("region/r.-1.0.mca"))?
        );
    }
    let dst = tmp.path().join("mixed");
    let mixed = r#"ReplaceBlocks="stone=dirt,note_block={Name:note_block,Properties:{note:'24'}}""#;
    // The terrain change does need height repair. Do not guess opacity
    // for the modded neighbor or publish a partially retuned chunk.
    let err = edit(&src, &dst, mixed).unwrap_err();
    assert!(err.is::<UnknownHeightBlock>(), "{err:#}");
    assert!(!dst.exists());
    let vanilla = tmp.path().join("vanilla");
    let mut tiles = records(0, 0);
    tiles.remove(1);
    store(&vanilla, "region", numeric(tiles, false))?;
    edit(&vanilla, &dst, mixed)?;
    let out = read(&dst, "region")?;
    let body = get(&out, "Level").unwrap();
    let mut expected = records(24, 0);
    expected.remove(1);
    assert_eq!(list(body, "TileEntities"), expected);
    assert_eq!(list(body, "TileTicks").len(), 1);
    assert_eq!(
        get(&list(body, "TileTicks")[0], "x"),
        Some(&Value::Int(-16))
    );
    assert!(get(body, "HeightMap").is_some());
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}

#[test]
fn missing_conflicting_and_malformed_records_do_not_publish_an_edit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for index in 0..5 {
        let mut tiles = records(0, 0);
        match index {
            0 => {
                tiles.pop();
            }
            1 => tiles.push(tiles[2].clone()),
            2 => tiles[2] = tile("mod:noteblock", -16, 3, 0),
            3 => tiles[2] = tile("Music", 0, 3, 0),
            _ => tiles[2] = nbt!({"id":"Music","x":-16,"y":16,"z":0,"note":3i32}),
        }
        let src = tmp.path().join(index.to_string());
        let dst = src.with_extension("edited");
        let input = numeric(tiles, true);
        store(&src, "region", input.clone())?;
        let error = edit(&src, &dst, RETUNE).unwrap_err();
        assert!(format!("{error:#}").contains("note block"), "{error:#}");
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, input);
    }
    Ok(())
}

#[test]
fn numeric_properties_reject_invalid_pitch_and_nonstored_values() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    store(&src, "region", numeric(records(0, 0), true))?;
    let dst = tmp.path().join("edited");
    for prop in [
        "note:'-1'",
        "note:'25'",
        "note:'01'",
        "powered:'1'",
        "instrument:flute",
        "pitch:'7'",
    ] {
        let fields =
            format!(r#"ReplaceBlocks="note_block={{Name:note_block,Properties:{{{prop}}}}}""#);
        assert!(edit(&src, &dst, &fields).is_err(), "{prop}");
        assert!(!dst.exists());
    }
    let template = r#"ReplaceBlocks="note_block={Name:note_block,Properties:{note:'9'}};{id:noteblock,note:3b}""#;
    assert!(edit(&src, &dst, template).is_err());
    assert!(!dst.exists());
    Ok(())
}

#[test]
fn named_patch_keeps_instrument_extension_data_lighting_and_ticks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for compact in [false, true] {
        let src = tmp.path().join(format!("world-{compact}"));
        let chunk = |pitch: &str| {
            let props = nbt!({"note":pitch,"instrument":"flute","powered":"true","custom":"red"});
            let entry = if compact {
                nbt!({"id":"minecraft:note_block","properties":props,"extra":5i64})
            } else {
                nbt!({"Name":"minecraft:note_block","Properties":props,"extra":5i64})
            };
            nbt!({"DataVersion":if compact {5141} else {3465},"xPos":-1,"zPos":0,"yPos":-4,
                "isLightOn":1i8, "sections":[{"Y":-1i8,"block_states":{"palette":[entry]}}],
                "block_ticks":[{"i":"minecraft:note_block","x":-1,"y":-16,"z":0,"p":1,"t":8}]})
        };
        store(&src, "region", chunk("0"))?;
        let dst = src.with_extension("edited");
        edit(&src, &dst, RETUNE)?;
        assert_eq!(read(&dst, "region")?, chunk("24"));
        assert_eq!(read(&src, "region")?, chunk("0"));
    }
    Ok(())
}
