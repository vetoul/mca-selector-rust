use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Changes, Edit, apply},
    query::Query,
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn light_flag_tracks_version_and_preserves_unrelated_tags() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("world");
    let dir = src.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    let examples = [
        (
            nbt!({"Level":{"LightPopulated":1i8}}),
            Some("LightPopulated"),
        ),
        (
            nbt!({"DataVersion":1465,"Level":{"LightPopulated":1i8,"isLightOn":0i8}}),
            Some("LightPopulated"),
        ),
        (
            nbt!({"DataVersion":1466,"Level":{"LightPopulated":1i8}}),
            None,
        ),
        (nbt!({"DataVersion":1920,"Level":{"isLightOn":1i8}}), None),
        (
            nbt!({"DataVersion":1921,"Level":{"isLightOn":1i8}}),
            Some("isLightOn"),
        ),
        (
            nbt!({"Level":{"DataVersion":2730,"isLightOn":1i8}}),
            Some("isLightOn"),
        ),
        (
            nbt!({"DataVersion":3465,"LightPopulated":0i8,"isLightOn":1i8}),
            Some("isLightOn"),
        ),
    ];
    for (i, (root, _)) in examples.iter().enumerate() {
        writer.push(i, 10, &encode(&fastnbt::to_bytes(root)?)?)?;
    }
    writer.finish()?;
    let world = World::open(&src)?;
    let query = Query::parse("LightPopulated = 1")?;
    let hits = query.run(&world, None)?;
    for (i, (_, name)) in examples.iter().enumerate() {
        assert_eq!(hits.contains(i as i32, 0), name.is_some(), "slot {i}");
    }
    let out = tmp.path().join("changed");
    let changes = Changes::parse("LightPopulated=0", true)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    apply(&world, &all, Edit::Change(&changes), &out)?;
    let mut reader = Reader::open(&out.join("region"), Region(0, 0))?;
    for (i, (root, name)) in examples.iter().enumerate() {
        let mut bytes = vec![];
        reader.decode(i, &mut vec![], &mut bytes)?;
        let actual: Value = fastnbt::from_bytes(&bytes)?;
        let mut expected = root.clone();
        if let Some(name) = name {
            let Value::Compound(root) = &mut expected else {
                unreachable!()
            };
            let body = if let Some(Value::Compound(level)) = root.get_mut("Level") {
                level
            } else {
                root
            };
            body.insert((*name).to_owned(), Value::Byte(0));
        }
        assert_eq!(actual, expected, "slot {i}");
    }
    assert!(query.run(&World::open(&out)?, None)?.regions.is_empty());
    Ok(())
}
