use anyhow::Result;
use fastnbt::{ByteArray, IntArray, Value, nbt};
use mca_selector::{
    operations::{Changes, Edit, apply},
    query::Query,
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::path::Path;

fn write(path: &Path, values: &[Value]) -> Result<World> {
    let dir = path.join("region");
    std::fs::create_dir_all(&dir)?;
    let mut file = Writer::create(&dir.join("r.0.0.mca"))?;
    for (i, v) in values.iter().enumerate() {
        file.push(i, 9842, &encode(&fastnbt::to_bytes(v)?)?)?;
    }
    file.finish()?;
    World::open(path)
}

fn read(world: &World, i: usize) -> Result<Value> {
    let mut file = Reader::open(&world.layers.region, Region(0, 0))?;
    assert_eq!(file.slots[i].timestamp, 9842);
    let mut bytes = vec![];
    file.decode(i, &mut vec![], &mut bytes)?;
    Ok(fastnbt::from_bytes(&bytes)?)
}

fn palette(version: i32, name: &str) -> Value {
    let section = nbt!({"Y":0i8,"other":864i64,"biomes":{"palette":[name]}});
    if version < 2842 {
        nbt!({"DataVersion":version,"Level":{"Sections":[section]}})
    } else {
        nbt!({"DataVersion":version,"sections":[section]})
    }
}
fn numeric(id: i32) -> [Value; 2] {
    [
        nbt!({"DataVersion":1343,"Level":{"Biomes":ByteArray::new(vec![id as i8;256])}}),
        nbt!({"DataVersion":2730,"Level":{"Biomes":IntArray::new(vec![id;1024])}}),
    ]
}

#[test]
fn write_and_select_numeric_ids_across_the_palette_transition() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut original = numeric(1).to_vec();
    let versions = [2837, 2838, 2975, 4671];
    original.extend(versions.map(|v| palette(v, "minecraft:plains")));
    let world = write(&dir.path().join("src"), &original)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (input, id, old, current) in [
        ("3", 3, "mountains", "windswept_hills"),
        ("20", 20, "mountain_edge", "windswept_hills"),
        ("155", 155, "tall_birch_forest", "old_growth_birch_forest"),
        ("164", 164, "shattered_savanna_plateau", "windswept_savanna"),
        ("12", 12, "snowy_tundra", "snowy_plains"),
        ("18", 18, "wooded_hills", "forest"),
        (
            "old_growth_pine_taiga",
            32,
            "old_growth_pine_taiga",
            "old_growth_pine_taiga",
        ),
    ] {
        let out = dir.path().join(input);
        let changes = Changes::parse(&format!("Biome={input}"), false)?;
        apply(&world, &all, Edit::Change(&changes), &out)?;
        let edited = World::open(&out)?;
        let mut expected = numeric(id).to_vec();
        expected.extend(versions.map(|v| {
            palette(
                v,
                &format!("minecraft:{}", if v < 2838 { old } else { current }),
            )
        }));
        for (i, v) in expected.iter().enumerate() {
            assert_eq!(read(&edited, i)?, *v);
        }
        let q = Query::parse(&format!("Biome = {input}"))?.run(&edited, None)?;
        assert_eq!(edited.count_selected(&q), 6);
        if id == 3 {
            let alias = Query::parse(r#"Biome = "3,20""#)?.run(&edited, None)?;
            assert_eq!(edited.count_selected(&alias), 3);
        }
    }
    for (i, v) in original.iter().enumerate() {
        assert_eq!(read(&world, i)?, *v);
    }
    Ok(())
}

#[test]
fn unknown_numeric_biomes_cannot_publish_but_custom_palettes_stay_literal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let world = write(
        &dir.path().join("src"),
        &[palette(3465, "minecraft:plains")],
    )?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = dir.path().join("out");
    for bad in ["Biome=47", "Biome=-1", "Biome=245"] {
        let changes = Changes::parse(bad, false)?;
        assert!(apply(&world, &all, Edit::Change(&changes), &out).is_err());
        assert!(!out.exists());
    }
    let good = Changes::parse("Biome='example:mountains'", false)?;
    apply(&world, &all, Edit::Change(&good), &out)?;
    let edited = World::open(&out)?;
    assert_eq!(read(&edited, 0)?, palette(3465, "example:mountains"));
    assert!(
        Query::parse("Biome contains 3")?
            .run(&edited, None)?
            .regions
            .is_empty()
    );
    Ok(())
}
