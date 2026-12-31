use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Edit, apply},
    region::{LAYERS, Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

// Keep identity separate from position. Moving a chunk must not clone its mob.
fn record(layer: &str, cx: i32, id: i32) -> Value {
    let x = cx * 16 + 3;
    let current = i64::from(cx);
    match layer {
        "region" => nbt!({"DataVersion":3465, "xPos":cx, "zPos":0, "marker":id,
            "structures":{"References":{"fortress":[L;current,32i64,30i64]}},
            "block_entities":[{"id":"minecraft:chest", "x":x, "y":64, "z":2}]}),
        "entities" => nbt!({"DataVersion":3465, "Position":[I;cx,0],
            "Entities":[{"id":"minecraft:pig", "UUID":[I;id,-5,6,7], "Pos":[f64::from(x)+0.5,64.0,2.5]}]}),
        "poi" => nbt!({"DataVersion":3465, "Sections":{"4":{"Records":[
            {"type":"minecraft:home", "pos":[I;x,64,2], "free_tickets":1}]}}}),
        _ => unreachable!(),
    }
}

fn fixture(path: &Path, orphan: Option<&str>) -> Result<World> {
    for layer in LAYERS {
        let dir = path.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        for x in [30, 31] {
            let raw = encode(&fastnbt::to_bytes(&record(layer, x, x))?)?;
            if x == 31 && layer == "region" {
                writer.push(31, 131, &[0, 0, 0, 1, 130])?;
                fs::write(dir.join("c.31.0.mcc"), &raw[5..])?;
            } else {
                writer.push(x as usize, 100 + x as u32, &raw)?;
            }
        }
        writer.finish()?;
        if orphan == Some(layer) {
            let mut extra = Writer::create(&dir.join("r.1.0.mca"))?;
            extra.push(
                0,
                132,
                &encode(&fastnbt::to_bytes(&record(layer, 32, 32))?)?,
            )?;
            extra.finish()?;
        }
    }
    World::open(path)
}

fn hashes(path: &Path) -> Result<BTreeMap<PathBuf, [u8; 32]>> {
    let mut files = BTreeMap::new();
    for layer in LAYERS {
        for entry in fs::read_dir(path.join(layer))? {
            let file = entry?.path();
            let hash = Sha256::digest(fs::read(&file)?);
            files.insert(file, hash.into());
        }
    }
    Ok(files)
}

fn pair(a: i32, b: i32) -> Selection {
    let mut selection = Selection::default();
    selection.set(a, 0, true);
    selection.set(b, 0, true);
    selection
}

#[test]
fn move_to_a_missing_region_or_an_earlier_empty_slot_keeps_all_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let world = fixture(&src, None)?;
    let before = hashes(&src)?;
    // The same-region case encounters the empty slot first in selection order.
    for x in [32, 29] {
        let out = tmp.path().join(x.to_string());
        apply(&world, &pair(31, x), Edit::Swap, &out)?;
        assert_eq!(hashes(&src)?, before);
        assert_eq!(World::open(&out)?.count, 2);
        assert!(!out.join("region/c.31.0.mcc").exists());
        let (target, slot) = Region::at(x, 0);
        for layer in LAYERS {
            let mut original = Reader::open(&src.join(layer), Region(0, 0))?;
            let mut left = Reader::open(&out.join(layer), Region(0, 0))?;
            assert!(!left.mask.contains(31), "{layer} still at source");
            let (mut a, mut b) = (vec![], vec![]);
            original.raw(30, &mut a)?;
            left.raw(30, &mut b)?;
            assert_eq!(a, b, "{layer} neighbor changed");
            assert_eq!(left.slots[30].timestamp, 130);

            let mut right = Reader::open(&out.join(layer), target)?;
            let mut bytes = vec![];
            let codec = right.decode(slot, &mut vec![], &mut bytes)?;
            assert_eq!(codec, if layer == "region" { 130 } else { 2 });
            assert_eq!(right.slots[slot].timestamp, 131);
            assert_eq!(fastnbt::from_bytes::<Value>(&bytes)?, record(layer, x, 31));
        }
    }
    Ok(())
}

#[test]
fn external_payloads_and_late_terrain_block_an_apparently_empty_destination() -> Result<()> {
    for layer in LAYERS {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        fixture(&src, None)?;
        fs::write(src.join(layer).join("c.32.0.mcc"), b"unowned")?;
        let world = World::open(&src)?;
        let before = hashes(&src)?;
        let out = tmp.path().join("output");
        let error = apply(&world, &pair(31, 32), Edit::Swap, &out).unwrap_err();
        assert!(format!("{error:#}").contains("c.32.0.mcc"), "{error:#}");
        assert!(!out.exists());
        assert_eq!(hashes(&src)?, before);
    }

    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let world = fixture(&src, None)?;
    let mut writer = Writer::create(&src.join("region/r.1.0.mca"))?;
    writer.push(
        0,
        132,
        &encode(&fastnbt::to_bytes(&record("region", 32, 32))?)?,
    )?;
    writer.finish()?;
    let before = hashes(&src)?;
    let out = tmp.path().join("output");
    assert!(apply(&world, &pair(31, 32), Edit::Swap, &out).is_err());
    assert!(!out.exists());
    assert_eq!(hashes(&src)?, before);
    Ok(())
}

#[test]
fn only_an_explicit_pair_can_move_a_chunk_within_the_world_border() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let world = fixture(&src, None)?;
    let before = hashes(&src)?;
    let out = tmp.path().join("output");
    let mut three = pair(31, 32);
    three.set(33, 0, true);
    let mut inverted = pair(30, 32);
    inverted.inverted = true;
    for selection in [three, inverted, pair(31, 1_875_000), pair(31, -1_875_001)] {
        assert!(apply(&world, &selection, Edit::Swap, &out).is_err());
        assert!(!out.exists());
    }
    assert_eq!(hashes(&src)?, before);
    Ok(())
}

#[test]
fn two_empty_slots_or_an_orphaned_destination_cannot_publish_a_move() -> Result<()> {
    for orphan in [None, Some("entities"), Some("poi")] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let world = fixture(&src, orphan)?;
        let before = hashes(&src)?;
        let out = tmp.path().join("output");
        let selection = pair(if orphan.is_some() { 31 } else { 29 }, 32);
        assert!(
            apply(&world, &selection, Edit::Swap, &out).is_err(),
            "{orphan:?}"
        );
        assert!(!out.exists());
        assert_eq!(hashes(&src)?, before);
    }
    Ok(())
}
