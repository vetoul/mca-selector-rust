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
