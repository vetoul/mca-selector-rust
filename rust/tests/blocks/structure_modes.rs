//! Structure modes live in the block state and its block entity.
use super::*;
use fastnbt::ByteArray;

const MODES: [&str; 4] = ["save", "load", "corner", "data"];

fn rule(mode: &str) -> String {
    format!(
        r#"ReplaceBlocks="structure_block={{Name:structure_block,Properties:{{mode:{mode}}}}}""#
    )
}

fn record(x: i32, y: i32, mode: &str) -> Value {
    nbt!({"id":"minecraft:structure_block","x":x,"y":y,"z":0,"mode":mode,
        "name":"example:keep","metadata":"keep","posX":7,"sizeY":9,
        "seed":1234567890123i64,"custom":{"foo":"bar"}})
}

fn numeric(mode: i8, records: Vec<Value>) -> Value {
    numeric_with_roof(mode, records, false)
}

fn numeric_with_roof(mode: i8, records: Vec<Value>, roof: bool) -> Value {
    let mut ids = vec![0; 4096];
    let mut data = vec![0; 2048];
    let mut add = vec![0; 2048];
    ids[..3].fill(-1);
    // Replacing an entire record also triggers a height scan. Put stone
    // above the modded neighbor for that case so its opacity is irrelevant.
    if roof {
        ids[256] = 1;
    }
    // A modded block shares the first data byte. The second vanilla
    // structure block occupies the low nibble of the next byte.
    add[0] = 1;
    data[0] = (mode << 4) | 7;
    data[1] = mode;
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"LightPopulated":1i8,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),
            "Data":ByteArray::new(data),"Add":ByteArray::new(add)}],
        "TileEntities":records,
        "TileTicks":[{"i":"minecraft:structure_block","x":-15,"y":48,"z":0,"p":3,"t":12}]}})
}

fn records(mode: &str) -> Vec<Value> {
    vec![
        record(-14, 48, mode),
        nbt!({"x":-16,"y":48,"z":0,"id":"mod:block","mode":"unrelated"}),
        record(-15, 48, &mode.to_ascii_uppercase()),
    ]
}

fn check(original: Value, mode: &str, expected: Value) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    let dst = tmp.path().join("output");
    let again = tmp.path().join("repeat");
    store(&src, "region", original.clone())?;
    let file = "region/r.-1.0.mca";
    let before = fs::read(src.join(file))?;
    edit(&src, &dst, &rule(mode))?;
    assert_eq!(fs::read(src.join(file))?, before);
    assert_eq!(read(&dst, "region")?, expected);
    edit(&dst, &again, &rule(mode))?;
    assert_eq!(fs::read(again.join(file))?, fs::read(dst.join(file))?);
    Ok(())
}

#[test]
fn metadata_and_records_change_together_across_all_modes() -> Result<()> {
    for (index, mode) in MODES.into_iter().enumerate() {
        let expected = numeric(index as i8, records(mode));
        check(numeric(0, records("save")), mode, expected.clone())?;
        check(numeric(index as i8, records("data")), mode, expected)?;
    }
    Ok(())
}

fn named(version: i32, mode: &str, saved: &str) -> Value {
    let mut values = vec![0; 256];
    values[0] = 0x10;
    let words = LongArray::new(values);
    let states = if version >= 5141 {
        nbt!([{"id":"minecraft:air"},
            {"id":"minecraft:structure_block","properties":{"mode":mode,"custom":"retained"}}])
    } else {
        nbt!([{"Name":"minecraft:air"},
            {"Name":"minecraft:structure_block","Properties":{"mode":mode,"custom":"retained"}}])
    };
    if version == 2730 {
        nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,"isLightOn":1i8,
            "Sections":[{"Y":3i8,"BlockStates":words,"Palette":states}],
            "TileEntities":[record(-15,48,saved)]}})
    } else {
        nbt!({"DataVersion":version,"xPos":-1,"zPos":0,"yPos":-4,"isLightOn":1i8,
            "sections":[{"Y":-1i8,"block_states":{"palette":states,"data":words}}],
            "block_ticks":[{"i":"minecraft:structure_block","x":-15,"y":-16,"z":0,"p":2,"t":8}],
            "block_entities":[record(-15,-16,saved)]})
    }
}

#[test]
fn changes_and_repairs_keep_custom_properties_and_negative_coords() -> Result<()> {
    for version in [2730, 3465, 5141] {
        let expected = named(version, "load", "LOAD");
        for old in ["save", "load"] {
            check(named(version, old, "SAVE"), "load", expected.clone())?;
        }
    }
    Ok(())
}

#[test]
fn invalid_or_missing_records_never_publish_a_copy() -> Result<()> {
    let block = record(-15, 48, "SAVE");
    for extra in [
        None,
        Some(block.clone()),
        Some(record(-14, 48, "unknown")),
        Some(record(2, 48, "SAVE")),
        Some(nbt!({"id":"mod:block","x":-14,"y":48,"z":0,"mode":"SAVE"})),
        Some(nbt!({"id":"Structure","x":-14,"y":48,"z":0})),
        Some(nbt!({"id":"Structure","x":-14,"y":48,"z":0,"mode":12})),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("input");
        let dst = tmp.path().join("out");
        let original = numeric(0, std::iter::once(block.clone()).chain(extra).collect());
        store(&src, "region", original.clone())?;
        let error = edit(&src, &dst, &rule("load")).unwrap_err();
        assert!(
            format!("{error:#}").contains("structure block"),
            "{error:#}"
        );
        assert!(!dst.exists());
        assert_eq!(read(&src, "region")?, original);
    }
    for bad in ["other", "LOAD", "load,other:skip"] {
        assert!(Changes::parse(&rule(bad), false).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn explicit_template_must_agree_with_the_requested_mode() -> Result<()> {
    let fields = |mode: &str| {
        format!(
            r#"ReplaceBlocks="structure_block={{Name:structure_block,Properties:{{mode:load}}}};{{id:structure_block,mode:{mode},name:replacement}}""#
        )
    };
    assert!(Changes::parse(&fields("SAVE"), false).is_err());
    for original in [
        numeric_with_roof(0, records("save"), true),
        named(3465, "save", "SAVE"),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("input");
        let dst = tmp.path().join("output");
        store(&src, "region", original.clone())?;
        edit(&src, &dst, &fields("LOAD"))?;
        let result = read(&dst, "region")?;
        let affected = if let Some(level) = get(&result, "Level") {
            let Value::ByteArray(data) = get(&list(level, "Sections")[0], "Data").unwrap() else {
                panic!("missing metadata")
            };
            assert_eq!(data[..2], [0x17, 1]);
            let entities = list(level, "TileEntities");
            assert_eq!(entities.len(), 3);
            assert_eq!(entities[0], records("save")[1]);
            &entities[1..]
        } else {
            list(&result, "block_entities")
        };
        assert!(!affected.is_empty());
        for tile in affected {
            assert_eq!(get(tile, "mode").and_then(Value::as_str), Some("LOAD"));
            assert_eq!(
                get(tile, "name").and_then(Value::as_str),
                Some("replacement")
            );
            assert!(get(tile, "metadata").is_none());
        }
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}
