use anyhow::Result;
use mca_selector::{
    changes::fields::Current,
    operations::{Changes, Edit, apply},
    overlay::{Metric, Overlay, Statistics},
    query::Query,
    region::{LAYERS, Reader, Writer, encode_as},
    selection::{Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn signed_header_seconds_round_trip_across_all_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input");
    let stamps = [i32::MIN, i32::MIN + 1, -1, 0, 1, i32::MAX];
    let raw = encode_as(&fastnbt::to_bytes(&fastnbt::nbt!({"DataVersion":3465}))?, 2)?;
    let r = Region(0, 0);
    let mut originals = Vec::new();
    for name in LAYERS {
        fs::create_dir_all(src.join(name))?;
        let path = src.join(name).join(r.name());
        let mut file = Writer::create(&path)?;
        for i in [4, 0, 3, 2, 1, 5] {
            file.push(i, stamps[i] as u32, &raw)?;
        }
        file.finish()?;
        originals.push((path.clone(), fs::read(path)?));
    }
    let w = World::open(&src)?;
    let select = |xs: &[i32]| {
        let mut s = Selection::default();
        for &x in xs {
            s.set(x, 0, true);
        }
        s
    };
    let negative = select(&[0, 1, 2]);
    assert_eq!(Query::parse("Timestamp < 0")?.select(&w, None)?, negative);
    assert_eq!(
        Query::parse("Timestamp > 2147483646")?.run(&w, None)?,
        select(&[5])
    );
    for (x, stamp) in stamps.into_iter().enumerate() {
        let one = select(&[x as i32]);
        let value = stamp.to_string();
        assert_eq!(
            Query::parse(&format!("Timestamp = {value}"))?.run(&w, None)?,
            one
        );
        assert_eq!(
            Current::read(&w, &one)?.value("Timestamp"),
            Some(value.as_str())
        );
    }
    let overlay = Overlay::parse(Metric::Timestamp, "-2147483648", "2147483647", None)?;
    assert_eq!(
        overlay.statistics(&w, &negative, None)?,
        Statistics {
            sum: -4_294_967_296,
            min: -2_147_483_648,
            max: -1,
            count: 3
        }
    );
    for new in [i32::MIN, -1, 0, i32::MAX] {
        let target = tmp.path().join(format!("out{new}"));
        let edit = Changes::parse(&format!("Timestamp={new}"), false)?;
        apply(&w, &negative, Edit::Change(&edit), &target)?;
        for name in LAYERS {
            let mut reader = Reader::open(&target.join(name), r)?;
            let mut buf = Vec::new();
            for (i, old) in stamps.into_iter().enumerate() {
                let want = if old < 0 { new } else { old };
                assert_eq!(reader.slots[i].timestamp, want as u32);
                reader.raw(i, &mut buf)?;
                assert_eq!(buf[..raw.len()], raw[..]);
            }
        }
    }
    for (file, bytes) in originals {
        assert_eq!(fs::read(file)?, bytes);
    }
    Ok(())
}

#[test]
fn out_of_range_seconds_cannot_wrap_into_another_date() {
    for input in ["-2147483649", "2147483648", "1900-01-01", "2100-01-01"] {
        assert!(
            Changes::parse(&format!("Timestamp={input}"), false).is_err(),
            "{input}"
        );
        assert!(
            Query::parse(&format!("Timestamp < {input}")).is_err(),
            "{input}"
        );
        assert!(
            Overlay::parse(Metric::Timestamp, "-1", input, None).is_err(),
            "{input}"
        );
    }
}
