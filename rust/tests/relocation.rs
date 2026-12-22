use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Edit, apply},
    region::{LAYERS, Reader, Writer, encode_as},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn data(layer: &str, cx: i32, cz: i32, id: i32) -> Value {
    let (x, z) = (cx * 16 + 1, cz * 16 + 2);
    let reference = ((cz as i64) << 32) | cx as u32 as i64;
    match layer {
        "region" => nbt!({
            "xPos": cx, "zPos": cz, "DataVersion": 3465, "InhabitedTime": i64::from(id),
            "mod:opaque": {"x": 88, "z": -22},
            "block_entities": [{"x":x, "y":64, "z":z, "Command":"tp @p 1 2 3"}],
            "fluid_ticks": [{"x": x, "y": 64, "z": z}],
            "structures": {
                "References": {"minecraft:village": [L; reference]},
                "starts": {"village":{"ChunkX":cx,"ChunkZ":cz,"Children":[{"BB":[I;x,64,z,x+5,69,z+8]}]}}
            }
        }),
        "entities" => nbt!({"Position":[I;cx,cz], "Entities":[{
            "Pos":[x as f64+0.5,64.0,z as f64+0.25], "Motion":[0.01,0.1,0.0],
            "Passengers":[{"Pos":[x as f64,65.0,z as f64],"Leash":{"X":x,"Y":63,"Z":z}}],
            "Brain":{"memories":{"minecraft:home":{"value":{"pos":[I;x,64,z]}}}}
        }]}),
        "poi" => nbt!({"Sections":{"4":{"Records":[{"pos":[I;x,64,z],"free_tickets":id}]}}}),
        _ => unreachable!(),
    }
}
fn fixture(path: &Path) -> Result<World> {
    for layer in LAYERS {
        let dir = path.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        for x in 0..2 {
            let raw = encode_as(&fastnbt::to_bytes(&data(layer, x, 0, x))?, 2)?;
            if layer == "region" && x == 0 {
                writer.push(0, 100, &[0, 0, 0, 1, 130])?;
                fs::write(dir.join("c.0.0.mcc"), &raw[5..])?;
            } else {
                writer.push(x as usize, 100 + x as u32, &raw)?;
            }
        }
        writer.finish()?;
    }
    World::open(path)
}
fn verify(path: &Path, x: i32, z: i32, id: i32) -> Result<()> {
    let (r, i) = Region::at(x, z);
    for layer in LAYERS {
        let mut reader = Reader::open(&path.join(layer), r)?;
        let mut raw = Vec::new();
        let codec = reader.decode(i, &mut Vec::new(), &mut raw)?;
        assert_eq!(codec, if layer == "region" && id == 0 { 130 } else { 2 });
        assert_eq!(reader.slots[i].timestamp, 100 + id as u32);
        assert_eq!(fastnbt::from_bytes::<Value>(&raw)?, data(layer, x, z, id));
    }
    Ok(())
}

#[test]
fn negative_offsets_cross_regions_and_preserve_external_chunks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().join("base");
    let w = fixture(&base)?;
    let mut s = Selection::default();
    s.set(0, 0, true);
    s.set(1, 0, true);
    let out = tmp.path().join("out");
    apply(
        &w,
        &s,
        Edit::Paste {
            structure_links: false,
            source: &w,
            sections: None,
            destination: None,
            overwrite: false,
            offset: (-1, 32),
        },
        &out,
    )?;
    assert_eq!(World::open(&out)?.count, 4);
    let clipped = tmp.path().join("restricted");
    let mut destination = Selection::default();
    destination.set(-1, 32, true);
    apply(
        &w,
        &s,
        Edit::Paste {
            structure_links: false,
            source: &w,
            sections: None,
            overwrite: false,
            offset: (-1, 32),
            destination: Some(&destination),
        },
        &clipped,
    )?;
    assert_eq!(World::open(&clipped)?.count, 3);
    verify(&clipped, -1, 32, 0)?;
    verify(&out, -1, 32, 0)?;
    verify(&out, 0, 32, 1)?;
    verify(&out, 0, 0, 0)?;
    verify(&base, 0, 0, 0)?;
    assert!(out.join("region/c.-1.32.mcc").is_file());
    Ok(())
}

#[test]
fn overwrite_requires_opt_in_and_swap_requires_a_pair() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().join("base");
    let w = fixture(&base)?;
    let mut s = Selection::default();
    s.set(0, 0, true);
    let swap = tmp.path().join("swap");
    assert!(apply(&w, &s, Edit::Swap, &swap).is_err());
    assert!(!swap.exists());
    for overwrite in [true, false] {
        let out = tmp.path().join(overwrite.to_string());
        apply(
            &w,
            &s,
            Edit::Paste {
                structure_links: false,
                source: &w,
                sections: None,
                destination: None,
                overwrite,
                offset: (1, 0),
            },
            &out,
        )?;
        verify(&out, 1, 0, if overwrite { 0 } else { 1 })?;
    }
    s.set(1, 0, true);
    apply(&w, &s, Edit::Swap, &swap)?;
    verify(&swap, 1, 0, 0)?;
    verify(&swap, 0, 0, 1)?;
    verify(&base, 0, 0, 0)?;
    verify(&base, 1, 0, 1)?;
    Ok(())
}

#[test]
fn swapping_references_remaps_only_the_two_moved_start_positions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dir = src.join("region");
    fs::create_dir_all(&dir)?;
    let pair = [(-1, -1), (0, 0)];
    let mut selected = Selection::default();
    for (x, z) in pair {
        selected.set(x, z, true);
    }
    // Packed starts (-1,-1) and (0,0) trade places. The third start at
    // (1,0) stays where it was, as do all bytes of that unselected record.
    let references = [-1i64, 0, 1];
    let chunk = |x: i32, z: i32, legacy: bool, ids: [i64; 3]| {
        let refs = nbt!({"village":fastnbt::LongArray::new(ids.to_vec())});
        let starts = nbt!({"village":{"id":"minecraft:village","ChunkX":x,"ChunkZ":z}});
        if legacy {
            nbt!({"DataVersion":2230,"Level":{"xPos":x,"zPos":z,
                "Structures":{"References":refs,"Starts":starts}}})
        } else {
            nbt!({"DataVersion":3465,"xPos":x,"zPos":z,
                "structures":{"references":refs,"starts":starts}})
        }
    };
    let neighbor = encode_as(&fastnbt::to_bytes(&chunk(1, 0, false, references))?, 2)?;
    for (x, z) in pair {
        let (r, slot) = Region::at(x, z);
        let mut file = Writer::create(&dir.join(r.name()))?;
        let raw = fastnbt::to_bytes(&chunk(x, z, x < 0, references))?;
        file.push(slot, 23, &encode_as(&raw, 2)?)?;
        if x == 0 {
            file.push(1, 24, &neighbor)?;
        }
        file.finish()?;
    }

    let dst = tmp.path().join("swapped");
    apply(&World::open(&src)?, &selected, Edit::Swap, &dst)?;
    for (x, z) in pair {
        let (r, slot) = Region::at(x, z);
        let mut reader = Reader::open(&dst.join("region"), r)?;
        let mut bytes = Vec::new();
        reader.decode(slot, &mut Vec::new(), &mut bytes)?;
        assert_eq!(
            fastnbt::from_bytes::<Value>(&bytes)?,
            chunk(x, z, x == 0, [0, -1, 1])
        );
        if x == 0 {
            reader.raw(1, &mut bytes)?;
            assert_eq!(&bytes[..neighbor.len()], &neighbor);
            assert_eq!(reader.slots[1].timestamp, 24);
        }
    }
    Ok(())
}
