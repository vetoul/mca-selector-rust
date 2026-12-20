use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    query::Query,
    region::{Writer, encode},
    selection::Region,
    structures,
    world::World,
};

#[test]
fn reference_footprints_and_start_points_are_distinct_across_versions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    std::fs::create_dir(&dir)?;
    let region = Region(-1, 0);
    let original = nbt!({"DataVersion":3465,"structures":{
        "starts":{"minecraft:village_desert":{"id":"minecraft:village","Children":[{"BB":[I;1,2,3,4,5,6]}]},
              "minecraft:mineshaft":{"id":"INVALID"},"example:rose":{"id":"example:rose"}},
        "References":{"minecraft:village_desert":[L;4294967295i64],"minecraft:mineshaft":fastnbt::LongArray::new(vec![])}}});
    let neighbor = nbt!({"DataVersion":3465,"structures":{
        "References":{"minecraft:village_desert":[L;4294967295i64],"example:rose":[L;0i64]}}});
    let legacy = nbt!({"DataVersion":2230,"Level":{"Structures":{
        "Starts":{"some_old_key":{"id":"Mineshaft","ChunkX":-3},"Temple":{"id":"INVALID"}},
        "References":{"Mineshaft":[L;4294967293i64]}}}});
    let absent = nbt!({"DataVersion":1343,"Level":{}});
    let mut file = Writer::create(&dir.join(region.name()))?;
    for (i, tag) in [absent, legacy, neighbor, original].into_iter().enumerate() {
        let bytes = fastnbt::to_bytes::<Value>(&tag)?;
        file.push(28 + i, 1234, &encode(&bytes)?)?;
    }
    file.finish()?;
    let markers = structures::read(tmp.path(), region)?;
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[&29], ["mineshaft"]);
    assert_eq!(markers[&31], ["example:rose", "village_desert"]);
    let world = World::open(tmp.path())?;
    for (expr, expected) in [
        ("Structures contains minecraft:village_desert", vec![-2, -1]),
        ("StructureStarts contains village_desert", vec![-1]),
        ("Structures contains mineshaft", vec![-3]),
        (
            "Structures intersects \"Mineshaft,example:rose\"",
            vec![-3, -2],
        ),
        (
            "StructureStarts contains mineshaft AND Structures contains Mineshaft",
            vec![-3],
        ),
        (
            "Structures contains example:rose OR StructureStarts contains example:rose",
            vec![-2, -1],
        ),
        (
            "DataVersion < 3000 AND Structures !contains mineshaft",
            vec![-4],
        ),
        ("xPos = -1 OR Structures contains mineshaft", vec![-3, -1]),
    ] {
        let selected = Query::parse(expr)?.run(&world, None)?;
        let actual: Vec<_> = (-4..0).filter(|x| selected.contains(*x, 0)).collect();
        assert_eq!(actual, expected, "{expr}");
    }
    let negative = Query::parse("Structures !contains mineshaft")?;
    assert_eq!(negative.run(&world, None)?.mask(region).len(), 3);
    assert_eq!(negative.select(&world, None)?.mask(region).len(), 1023);
    let positive = Query::parse("Structures contains mineshaft")?.select(&world, None)?;
    assert_eq!(
        negative.select(&world, Some(&positive))?.mask(region).len(),
        0
    );
    let circle = Query::parse("Circle contains \"-16;16;2\" AND Structures !contains mineshaft")?;
    assert!(circle.select(&world, None)?.contains(-16, 16));
    assert!(!circle.run(&world, None)?.contains(-16, 16));
    Ok(())
}

#[test]
fn repair_only_repoints_out_of_range_references_on_selected_records() -> Result<()> {
    use fastnbt::LongArray;
    use mca_selector::{
        operations::{Changes, Edit, apply},
        region::Reader,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let dir = src.join("region");
    std::fs::create_dir_all(&dir)?;
    let r = Region(-1, -1);
    let packed = |x: i32, z: i32| ((z as i64) << 32) | (x as u32 as i64);
    let slot = |x| Region::at(x, -1).1;
    let mut file = Writer::create(&dir.join(r.name()))?;
    let make = |x: i32, fix: bool| {
        let here = packed(x, -1);
        let mut ids = vec![
            packed(x - 8, -9),
            packed(x + 8, 7),
            here,
            packed(x + 9, -1),
            packed(x, -10),
            packed(i32::MAX, i32::MIN),
        ];
        if fix {
            ids[3..].fill(here);
        }
        let refs = nbt!({"Mineshaft": LongArray::new(ids), "empty":LongArray::new(vec![]), "mod:opaque":45i16});
        if x == -2 {
            nbt!({"DataVersion":2230,"Level":{"xPos":x,"zPos":-1,"Structures":{"References":refs}}})
        } else {
            nbt!({"DataVersion":3465,"xPos":x,"zPos":-1,"structures":{"References":refs,
                 "starts":{"keep":{"id":"Mineshaft","ChunkX":99,"ChunkZ":-90}}}})
        }
    };
    for x in -3..0 {
        file.push(slot(x), 345, &encode(&fastnbt::to_bytes(&make(x, false))?)?)?;
    }
    file.finish()?;
    let world = World::open(&src)?;
    let sel = Query::parse("xPos >= -2")?.run(&world, None)?;
    let change = Changes::parse("FixStructureReferences=true", false)?;
    let out = tmp.path().join("out");
    apply(&world, &sel, Edit::Change(&change), &out)?;
    for (dir, changed) in [(&src, false), (&out, true)] {
        let mut reader = Reader::open(&dir.join("region"), r)?;
        for x in -3..0 {
            let i = slot(x);
            let mut data = vec![];
            reader.decode(i, &mut vec![], &mut data)?;
            assert_eq!(
                fastnbt::from_bytes::<Value>(&data)?,
                make(x, changed && x != -3)
            );
            assert_eq!(reader.slots[i].timestamp, 345);
        }
    }
    Ok(())
}
