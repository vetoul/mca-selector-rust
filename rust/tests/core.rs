use anyhow::Result;
use mca_selector::{
    fixture,
    query::Query,
    region::Reader,
    selection::{Mask, Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn csv_round_trip_and_negative_boundaries() -> Result<()> {
    let csv = b"inverted\r\n-1;-1;-1;-32\r\n1;2\r\n";
    let s = Selection::read(&csv[..])?;
    assert!(!s.contains(-1, -32));
    assert!(s.contains(-1, -33));
    assert!(!s.contains(63, 95));
    let mut buf = vec![];
    s.write(&mut buf)?;
    assert_eq!(s, Selection::read(&buf[..])?);
    assert!(Selection::read(&b"1;0;0;0"[..]).is_err());
    for z in -64..=64 {
        for x in -64..=64 {
            let (r, i) = Region::at(x, z);
            assert_eq!(r.chunk(i), (x, z));
        }
    }
    assert_eq!(
        Mask::FULL.indices().collect::<Vec<_>>(),
        (0..1024).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn generated_world_filters() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("world");
    fixture::generate(&dir, 1, false)?;
    let w = World::open(&dir)?;
    assert_eq!(w.count, 1024);
    for (expr, n) in [
        ("xPos=1 OR xPos=2 AND zPos>29", 34),
        ("!(xPos=1 OR xPos=2) AND zPos>29", 60),
        ("Circle contains \"0;0;2\"", 6),
        ("Palette contains sand", 256),
        ("Biome contains plains AND Status=full", 1024),
        ("Compression=ZLIB AND Timestamp>=1700001020", 4),
        ("InhabitedTime < \"1 second\"", 3),
    ] {
        let s = Query::parse(expr)?.run(&w, None)?;
        assert_eq!(w.count_selected(&s), n, "{expr}");
    }
    for bad in [
        "",
        "!",
        "(xPos = 1",
        "xPos contains 3",
        "xPos < 1 junk",
        "Palette contains \"sand",
    ] {
        assert!(Query::parse(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn rejects_overlapping_and_out_of_bounds_sectors() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pos = Region(0, 0);
    let mut data = vec![0; 12288];
    for loc in [
        [0, 0, 1, 1],
        [0, 0, 2, 2],
        [0, 0, 3, 1],
        [0, 0, 2, 0],
        [0, 0, 2, 1],
    ] {
        data[0..4].copy_from_slice(&[0, 0, 2, 1]);
        data[4..8].copy_from_slice(&loc);
        fs::write(temp.path().join(pos.name()), &data)?;
        assert!(Reader::open(temp.path(), pos).is_err());
    }
    Ok(())
}
