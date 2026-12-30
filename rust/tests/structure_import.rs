use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Edit, LinkScope, apply},
    query::get,
    region::{Reader, Writer, encode},
    sections::Sections,
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn fixture(path: &Path, incoming: bool, malformed: bool) -> Result<World> {
    let dir = path.join("region");
    fs::create_dir_all(&dir)?;
    let x = if incoming { 0 } else { -2 };
    let region = Region::at(x, 0).0;
    let mut file = Writer::create(&dir.join(region.name()))?;
    let bb = if malformed {
        nbt!([I;0,-12,0,5])
    } else {
        nbt!([I;0,-12,0,5,-8,5])
    };
    // Use genuine legacy / namespaced aliases so the merge must resolve
    // vanilla spellings while keeping the modded mineshaft separate.
    let starts = if incoming {
        nbt!({"Mineshaft":{"id":"Mineshaft","ChunkX":0,"ChunkZ":0,"BB":[I;0,-12,0,5,39,5],"Children":[
            {"id":"low","BB":bb,"Entrances":[[I;0,-11,0,5,-10,5]],
            "junctions":[{"source_x":1,"source_y":-10,"source_z":2}]},
            {"id":"unselected","BB":[I;1,37,1,4,39,4]}]},
            "Below":{"id":"INVALID"}})
    } else {
        nbt!({"Mineshaft":{"id":"Mineshaft","ChunkX":-2,"ChunkZ":0,"opaque":42,"BB":[I;-32,18,0,-26,53,6],"Children":[
            {"id":"replace","BB":[I;-32,18,0,-26,26,6]},
            {"id":"preserve","BB":[I;-32,49,0,-26,53,6]}]},
            "Village":{"id":"Village","BB":[I;-32,17,0,-30,24,2]},
            "Broken":{"id":"INVALID"}})
    };
    let refs = if incoming {
        nbt!({"minecraft:mineshaft":[L;0i64,777i64,0i64],"mod:Mineshaft":[L;0i64],"Below":[L;0i64]})
    } else {
        nbt!({"Mineshaft":[L;91i64],"minecraft:village":[L;4294967294i64,91i64]})
    };
    for i in 0..2 {
        let structures = if i == 0 {
            nbt!({"starts":starts.clone()})
        } else {
            nbt!({"References":refs.clone()})
        };
        let tag =
            nbt!({"DataVersion":3465,"xPos":(x+i),"zPos":0,"yPos":-4,"structures":structures});
        file.push(
            Region::at(x + i, 0).1,
            37,
            &encode(&fastnbt::to_bytes(&tag)?)?,
        )?;
    }
    file.finish()?;
    World::open(path)
}

fn merge(src: &World, dst: &World, path: &Path, selection: &Selection) -> Result<()> {
    let ranges = Sections::parse("-1", 2)?;
    apply(
        dst,
        selection,
        Edit::Paste {
            structure_links: None,
            source: src,
            overwrite: true,
            offset: (-2, 0),
            sections: Some(&ranges),
            destination: None,
        },
        path,
    )
}

fn read(path: &Path, i: usize) -> Result<Value> {
    let mut reader = Reader::open(&path.join("region"), Region(-1, 0))?;
    let mut data = vec![];
    reader.decode(i, &mut vec![], &mut data)?;
    let root: Value = fastnbt::from_bytes(&data)?;
    Ok(get(&root, "structures").unwrap().clone())
}
#[test]
fn merges_vertical_structure_pieces_and_prunes_missing_sources() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let src = fixture(&base.join("src"), true, false)?;
    let dst = fixture(&base.join("dst"), false, false)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = base.join("merged");
    merge(&src, &dst, &out, &all)?;
    let tag = read(&out, 30)?;
    let starts = get(&tag, "starts").unwrap();
    assert_eq!(get(starts, "Village"), None);
    assert_eq!(get(starts, "Below"), None);
    assert_eq!(get(starts, "Broken"), Some(&nbt!({"id":"INVALID"})));
    let mine = get(starts, "Mineshaft").unwrap();
    assert_eq!(get(mine, "opaque"), Some(&Value::Int(42)));
    assert_eq!(get(mine, "BB"), Some(&nbt!([I;-32,20,0,-26,53,6])));
    assert_eq!(
        get(mine, "Children"),
        Some(&nbt!([
            {"id":"preserve","BB":[I;-32,49,0,-26,53,6]},
            {"id":"low","BB":[I;-32,20,0,-27,24,5],"Entrances":[[I;-32,21,0,-27,22,5]],
            "junctions":[{"source_x":-31,"source_y":22,"source_z":2}]}
        ]))
    );
    let related = read(&out, 31)?;
    let refs = get(&related, "References").unwrap();
    assert_eq!(get(refs, "Mineshaft"), Some(&nbt!([L;91i64,4294967294i64])));
    assert_eq!(get(refs, "minecraft:mineshaft"), None);
    assert_eq!(
        get(refs, "mod:Mineshaft"),
        Some(&Value::LongArray(fastnbt::LongArray::new(vec![])))
    );
    assert_eq!(get(refs, "minecraft:village"), Some(&nbt!([L; 91i64])));
    let mut part = Selection::default();
    part.set(1, 0, true);
    let restricted = base.join("neighbor");
    merge(&src, &dst, &restricted, &part)?;
    assert_eq!(read(&restricted, 30)?, read(&dst.root, 30)?);
    let neighbor = read(&restricted, 31)?;
    let refs = get(&neighbor, "References").unwrap();
    assert_eq!(
        get(refs, "minecraft:village"),
        Some(&nbt!([L;4294967294i64,91i64]))
    );
    assert_eq!(get(refs, "Mineshaft"), Some(&nbt!([L; 91i64])));
    Ok(())
}

#[test]
fn shifted_open_range_keeps_edge_starts_and_references_across_regions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pair = |name: &str, x: i32| -> Result<World> {
        let path = temp.path().join(name);
        let dir = path.join("region");
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join(Region::at(x, 0).0.name()))?;
        for i in x..x + 2 {
            let structures = match i {
                -2 => nbt!({"starts":{"Village":{"id":"Village","BB":[I;-32,1,0,-30,4,2]}}}),
                -1 => nbt!({"References":{"Village":[L;4294967294i64]}}),
                _ => nbt!({"starts":{}}),
            };
            let chunk = nbt!({"DataVersion":3465,"yPos":0,"xPos":i,"zPos":0,
                "PostProcessing":[[],[],[]],"sections":[{"Y":0i8,"biomes":{"palette":["minecraft:plains"]}}],
                "structures":structures});
            writer.push(
                Region::at(i, 0).1,
                37,
                &encode(&fastnbt::to_bytes(&chunk)?)?,
            )?;
        }
        writer.finish()?;
        World::open(&path)
    };
    let src = pair("src", 0)?;
    let dst = pair("dst", -2)?;
    let selected = Selection {
        inverted: true,
        ..Default::default()
    };
    let slice = Sections::parse(":0", 1)?;
    let out = temp.path().join("out");
    apply(
        &dst,
        &selected,
        Edit::Paste {
            source: &src,
            overwrite: true,
            offset: (-2, 0),
            destination: None,
            sections: Some(&slice),
            structure_links: Some(LinkScope::Nearby),
        },
        &out,
    )?;
    for slot in [30, 31] {
        let before = read(&dst.root, slot)?;
        let after = read(&out, slot)?;
        let key = if slot == 30 { "starts" } else { "References" };
        assert_eq!(get(&after, key), get(&before, key));
    }
    Ok(())
}

#[test]
fn broken_structure_aborts_without_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let src = fixture(&base.join("src"), true, true)?;
    let dst = fixture(&base.join("dst"), false, false)?;
    let out = base.join("result");
    let path = dst.root.join("region/r.-1.0.mca");
    let original = fs::read(&path)?;
    let err = merge(
        &src,
        &dst,
        &out,
        &Selection {
            inverted: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("bounding box"));
    assert!(!out.exists());
    assert_eq!(original, fs::read(path)?);
    Ok(())
}

#[test]
fn update_neighbors_only_for_pieces_that_survive_the_section_cut() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let src = fixture(&base.join("src"), true, false)?;
    let dst = fixture(&base.join("dst"), false, false)?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    for (section, shift, moved, removed) in [
        ("-1", 2, true, true),
        ("2", 0, true, false),
        ("0", 0, false, false),
    ] {
        let out = base.join(format!("slice{section}"));
        let ranges = Sections::parse(section, shift)?;
        apply(
            &dst,
            &selection,
            Edit::Paste {
                source: &src,
                overwrite: true,
                structure_links: Some(LinkScope::Nearby),
                offset: (-2, 0),
                sections: Some(&ranges),
                destination: None,
            },
            &out,
        )?;
        let tag = read(&out, 31)?;
        let refs = get(&tag, "References").unwrap();
        let start = 4294967294i64;
        let mines = if moved {
            nbt!([L;91i64,start])
        } else {
            nbt!([L; 91i64])
        };
        let villages = if removed {
            nbt!([L; 91i64])
        } else {
            nbt!([L;start,91i64])
        };
        assert_eq!(
            *refs,
            nbt!({"Mineshaft":mines, "minecraft:village":villages})
        );
    }
    Ok(())
}
