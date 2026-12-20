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
fn selection_expansion_matches_exact_disc_across_region_edges() -> Result<()> {
    let mut sel = Selection::default();
    for z in -39..38 {
        for x in -40..47 {
            if (x * 23 + z * 7) % 41 == 0 || z == 5 {
                sel.set(x, z, true);
            }
        }
    }
    for radius in [1, 2, 5, 17] {
        let mut reference = Selection::default();
        for (&r, m) in &sel.regions {
            for i in m.indices() {
                let (x, z) = r.chunk(i);
                for dz in -radius..=radius {
                    for dx in -radius..=radius {
                        if (dx * dx + dz * dz) * 100 <= (radius * 10 + 3) * (radius * 10 + 3) {
                            reference.set(x + dx, z + dz, true);
                        }
                    }
                }
            }
        }
        assert_eq!(sel.expand(radius)?, reference);
    }
    let mut large = Selection::default();
    large.set_mask(Region(-1, 0), Mask::FULL);
    let expanded = large.expand(128)?;
    assert!(expanded.contains(-160, 0));
    assert!(!expanded.contains(-161, 0));
    assert!(!expanded.contains(-160, -160));
    for a in [false, true] {
        for b in [false, true] {
            let mut first = sel.clone();
            let mut second = large.clone();
            first.inverted = a;
            second.inverted = b;
            let mut clipped = first.clone();
            clipped.clip(&second);
            for z in -52..60 {
                for x in -52..60 {
                    assert_eq!(
                        clipped.contains(x, z),
                        first.contains(x, z) && second.contains(x, z)
                    );
                }
            }
        }
    }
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
        ("Circle contains \"0;0;2\"", 8),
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
