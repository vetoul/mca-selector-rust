use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Edit, apply},
    region::{Reader, Writer, encode_as},
    selection::{Region, Selection},
    world::World,
};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

type Coord = (i32, i32);

fn packed((x, z): Coord) -> i64 {
    (i64::from(z) << 32) | i64::from(x as u32)
}

fn fixture(root: &Path, chunks: &[(Coord, Value)], external: Option<Coord>) -> Result<World> {
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let mut files = BTreeMap::new();
    for &(at @ (x, z), ref value) in chunks {
        let (r, i) = Region::at(x, z);
        let file = match files.entry(r) {
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(Writer::create(&dir.join(r.name()))?)
            }
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
        };
        let raw = encode_as(&fastnbt::to_bytes(value)?, 2)?;
        if external == Some(at) {
            fs::write(dir.join(format!("c.{x}.{z}.mcc")), &raw[5..])?;
            file.push(i, 100 + i as u32, &[0, 0, 0, 1, 130])?;
        } else {
            file.push(i, 100 + i as u32, &raw)?;
        }
    }
    for file in files.into_values() {
        file.finish()?;
    }
    World::open(root)
}

fn selection(a: Coord, b: Coord) -> Selection {
    let mut s = Selection::default();
    for (x, z) in [a, b] {
        s.set(x, z, true);
    }
    s
}

fn read(root: &Path, (x, z): Coord) -> Result<(u8, u32, Value)> {
    let (r, i) = Region::at(x, z);
    let mut reader = Reader::open(&root.join("region"), r)?;
    let mut bytes = Vec::new();
    let codec = reader.decode(i, &mut Vec::new(), &mut bytes)?;
    Ok((
        codec,
        reader.slots[i].timestamp,
        fastnbt::from_bytes(&bytes)?,
    ))
}

fn raw(root: &Path, (x, z): Coord) -> Result<Vec<u8>> {
    let (r, i) = Region::at(x, z);
    let mut data = Vec::new();
    Reader::open(&root.join("region"), r)?.raw(i, &mut data)?;
    Ok(data)
}

#[test]
fn linked_swap_crosses_regions_and_keeps_stationary_links_and_unknown_tags() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let out = tmp.path().join("out");
    let a = (-1, -1);
    let b = (63, 31);
    let (from, to, stationary) = (packed(a), packed(b), packed((-2, -1)));
    let chunks = [
        (
            a,
            nbt!({"xPos":-1,"zPos":-1,"structures":{
            "starts":{"minecraft:village":{"id":"minecraft:village","ChunkX":-1,"ChunkZ":-1},
                      "mine":{"id":"INVALID"}},
            "References":{"Village":[L;from,stationary],"mine":[L;from]}}}),
        ),
        (b, nbt!({"xPos":63,"zPos":31,"owner":"b"})),
        (
            (0, 0),
            nbt!({"xPos":0,"zPos":0,"opaque":"unchanged","structures":{"References":{
            "Village":[L;from,from,stationary],"mine":[L;from],"mod:Village":[L;from]}}}),
        ),
        (
            (64, 32),
            nbt!({"xPos":64,"zPos":32,"structures":{"references":{"minecraft:village":[L;13i64]}}}),
        ),
        (
            (7, 7),
            nbt!({"structures":{"References":{"Village":[L;from]}}}),
        ),
        ((71, 39), nbt!({"Level":{"xPos":71,"zPos":39}})),
        (
            (8, 7),
            nbt!({"structures":{"References":{"Village":[L;from]}}}),
        ),
        (
            (-2, -2),
            nbt!({"structures":{"References":{"Village":[L;from]}}}),
        ),
    ];
    let world = fixture(&src, &chunks, Some((0, 0)))?;
    let before = fs::read(src.join("region/c.0.0.mcc"))?;
    let pair = selection(a, b);
    apply(&world, &pair, Edit::SwapLinked, &out)?;
    assert_eq!(World::open(&out)?.count, world.count);
    assert_eq!(
        read(&out, a)?.2,
        nbt!({"xPos":-1,"zPos":-1,"owner":"b","structures":{"References":{
        "Village":[L;stationary],"mine":[L;from]}}})
    );
    assert_eq!(
        read(&out, b)?.2,
        nbt!({"xPos":63,"zPos":31,"structures":{
        "starts":{"minecraft:village":{"id":"minecraft:village","ChunkX":63,"ChunkZ":31},
            "mine":{"id":"INVALID"}},
        "References":{"Village":[L;to]}}})
    );
    assert_eq!(
        read(&out, (0, 0))?,
        (
            130,
            100,
            nbt!({"xPos":0,"zPos":0,"opaque":"unchanged",
        "structures":{"References":{"Village":[L;stationary],"mine":[L;from],"mod:Village":[L;from]}}})
        )
    );
    assert_eq!(
        read(&out, (64, 32))?.2,
        nbt!({"xPos":64,"zPos":32,
        "structures":{"references":{"minecraft:village":[L;13i64,to]}}})
    );
    assert_eq!(
        read(&out, (71, 39))?.2,
        nbt!({"Level":{"xPos":71,"zPos":39,
        "Structures":{"References":{"Village":[L;to]}}}})
    );
    for at in [(7, 7), (-2, -2)] {
        assert_eq!(
            read(&out, at)?.2,
            nbt!({"structures":{"References":{"Village":fastnbt::LongArray::new(vec![])}}})
        );
    }
    assert_eq!(raw(&out, (8, 7))?, raw(&src, (8, 7))?);
    assert_eq!(fs::read(src.join("region/c.0.0.mcc"))?, before);
    let plain = tmp.path().join("ordinary");
    apply(&world, &pair, Edit::Swap, &plain)?;
    assert_eq!(fs::read(plain.join("region/c.0.0.mcc"))?, before);
    assert_eq!(raw(&plain, (64, 32))?, raw(&src, (64, 32))?);
    Ok(())
}

#[test]
fn overlapping_footprints_move_once_in_both_directions_through_the_cli() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let start = |x: i32| {
        nbt!({"xPos":x,"zPos":0,"structures":{
        "starts":{"ruin":{"id":"ruin","ChunkX":x,"ChunkZ":0}},
        "References":{"ruin":[L;x as i64]}}})
    };
    let linked = |x: i32, ids: Vec<i64>| {
        nbt!({"xPos":x,"zPos":0,
        "structures":{"References":{"ruin":fastnbt::LongArray::new(ids)}}})
    };
    fixture(
        &src,
        &[
            ((0, 0), start(0)),
            ((2, 0), start(2)),
            ((1, 0), linked(1, vec![0, 2, 7])),
            ((3, 0), linked(3, vec![2])),
            ((-1, 0), linked(-1, vec![0])),
        ],
        None,
    )?;
    let original = fs::read(src.join("region/r.0.0.mca"))?;
    let csv = tmp.path().join("pair.csv");
    fs::write(&csv, "0;0;0;0\n0;0;2;0\n")?;
    for mode in ["delete", "select", "swap"] {
        let out = tmp.path().join(mode);
        let result = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", mode, "--move-structure-references", "-s"])
            .arg(&csv)
            .arg("-w")
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .output()?;
        assert_eq!(
            result.status.success(),
            mode == "swap",
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        if mode == "swap" {
            assert_eq!(read(&out, (1, 0))?.2, linked(1, vec![7, 2, 0]));
            assert_eq!(read(&out, (3, 0))?.2, linked(3, vec![2]));
            assert_eq!(read(&out, (-1, 0))?.2, linked(-1, vec![0]));
            for x in [0, 2] {
                assert_eq!(read(&out, (x, 0))?.2, start(x));
            }
        } else {
            assert!(!out.exists());
            assert!(String::from_utf8_lossy(&result.stderr).contains("requires swap mode"));
        }
    }
    assert_eq!(fs::read(src.join("region/r.0.0.mca"))?, original);
    Ok(())
}

#[test]
fn malformed_neighbor_aborts_only_when_a_start_requires_scanning_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for valid in [true, false] {
        let src = tmp.path().join(format!("src-{valid}"));
        let out = tmp.path().join(format!("out-{valid}"));
        let id = if valid { "fort" } else { "INVALID" };
        let world = fixture(
            &src,
            &[
                (
                    (0, 0),
                    nbt!({"xPos":0,"zPos":0,"structures":{"starts":{"fort":{"id":id}}}}),
                ),
                ((1, 0), nbt!({"xPos":1,"zPos":0})),
                ((2, 0), nbt!({"structures":{"References":{"fort":[I;0]}}})),
            ],
            None,
        )?;
        let before = fs::read(src.join("region/r.0.0.mca"))?;
        let result = apply(&world, &selection((0, 0), (1, 0)), Edit::SwapLinked, &out);
        assert_eq!(result.is_err(), valid);
        assert_eq!(out.exists(), !valid);
        assert_eq!(before, fs::read(src.join("region/r.0.0.mca"))?);
    }
    Ok(())
}

#[test]
fn prune_only_links_to_deleted_terrain_in_range() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    let removed = packed((-1, -1));
    let missing = packed((2, 2));
    let other = packed((0, 1));
    let legacy = |ids: Vec<i64>| {
        nbt!({"Level":{"Structures":{
        "References":{"village": fastnbt::LongArray::new(ids)},
        "Starts":{"mod:ruin":{"id":"mod:ruin"}}
    },"populated":1i8}})
    };
    let chunks = [
        (
            (-1, -1),
            nbt!({"structures":{"starts":{"village":{"id":"village"}}}}),
        ),
        (
            (0, 0),
            nbt!({"opaque":"keep","structures":{"references":{
                "village":[L;removed,other,removed,missing], "mod:ruin":[L;removed]
            }}}),
        ),
        ((0, 1), nbt!({"xPos":0,"zPos":1})),
        ((7, 7), legacy(vec![removed, other, other])),
        ((8, 7), legacy(vec![removed])),
    ];
    fixture(&src, &chunks, Some((0, 0)))?;
    for layer in ["poi", "entities"] {
        fs::create_dir(src.join(layer))?;
        fs::copy(
            src.join("region/r.0.0.mca"),
            src.join(layer).join("r.0.0.mca"),
        )?;
        fs::copy(
            src.join("region/c.0.0.mcc"),
            src.join(layer).join("c.0.0.mcc"),
        )?;
    }
    let world = World::open(&src)?;
    let before = fs::read(src.join("region/c.0.0.mcc"))?;
    let selected = selection((-1, -1), (2, 2));
    let plain = tmp.path().join("ordinary");
    apply(&world, &selected, Edit::Delete, &plain)?;
    assert_eq!(fs::read(plain.join("region/c.0.0.mcc"))?, before);
    let out = tmp.path().join("pruned");
    apply(&world, &selected, Edit::DeleteLinked, &out)?;
    assert_eq!(World::open(&out)?.count, 4);
    assert!(!out.join("region/r.-1.-1.mca").exists());
    assert_eq!(
        read(&out, (0, 0))?,
        (
            130,
            100,
            nbt!({"opaque":"keep","structures":{"references":{
                "village":[L;other,missing],"mod:ruin":fastnbt::LongArray::new(vec![])
            }}})
        )
    );
    assert_eq!(read(&out, (7, 7))?, (2, 331, legacy(vec![other, other])));
    for at in [(8, 7), (0, 1)] {
        assert_eq!(raw(&out, at)?, raw(&src, at)?);
    }
    for layer in ["poi", "entities"] {
        for name in ["r.0.0.mca", "c.0.0.mcc"] {
            assert_eq!(
                fs::read(src.join(layer).join(name))?,
                fs::read(out.join(layer).join(name))?
            );
        }
    }
    assert_eq!(fs::read(src.join("region/c.0.0.mcc"))?, before);
    assert_eq!(read(&src, (-1, -1))?.2, chunks[0].1);
    Ok(())
}

#[test]
fn prune_cli_requires_delete_and_respects_inverted_selection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    fixture(
        &src,
        &[
            ((0, 0), nbt!({"xPos":0})),
            (
                (1, 0),
                nbt!({"structures":{"References":{"Fortress":[L;0i64,1i64]}}}),
            ),
        ],
        None,
    )?;
    let mut keep = Selection {
        inverted: true,
        ..Default::default()
    };
    keep.set(1, 0, false);
    let csv = tmp.path().join("selection.csv");
    keep.write(fs::File::create(&csv)?)?;
    for mode in ["delete", "swap", "select"] {
        let out = tmp.path().join(mode);
        let result = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", mode, "--prune-structure-references", "-s"])
            .arg(&csv)
            .arg("-w")
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .output()?;
        assert_eq!(
            result.status.success(),
            mode == "delete",
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        if mode == "delete" {
            assert_eq!(World::open(&out)?.count, 1);
            assert_eq!(
                read(&out, (1, 0))?.2,
                nbt!({"structures":{"References":{"Fortress":[L;1i64]}}})
            );
        } else {
            assert!(!out.exists());
            assert!(String::from_utf8_lossy(&result.stderr).contains("requires delete mode"));
        }
    }
    Ok(())
}

#[test]
fn malformed_references_only_block_linked_deletion_inside_the_boundary() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for z in [8, 9] {
        let src = tmp.path().join(format!("src-{z}"));
        let out = tmp.path().join(format!("out-{z}"));
        let world = fixture(
            &src,
            &[
                ((0, 0), nbt!({})),
                ((0, z), nbt!({"structures":{"References":{"fort":[I;0]}}})),
            ],
            None,
        )?;
        let before = fs::read(src.join("region/r.0.0.mca"))?;
        let one = selection((0, 0), (0, 0));
        let result = apply(&world, &one, Edit::DeleteLinked, &out);
        assert_eq!(result.is_err(), z == 8);
        assert_eq!(out.exists(), z == 9);
        apply(
            &world,
            &one,
            Edit::Delete,
            &tmp.path().join(format!("plain-{z}")),
        )?;
        assert_eq!(before, fs::read(src.join("region/r.0.0.mca"))?);
    }
    Ok(())
}

#[test]
fn linked_import_reconciles_both_sides_after_clipping_and_across_regions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("base");
    let from = (-1, -1);
    let to = (63, 31);
    let dest_neighbor = (64, 32);
    let id = packed(from);
    let other = packed((0, 0));
    let moved = packed(to);
    let stationary = packed(dest_neighbor);
    let incoming = fixture(
        &src,
        &[
            (
                from,
                nbt!({"xPos":-1,"zPos":-1,"owner":"imported","structures":{
            "starts":{"Village":{"id":"minecraft:village","ChunkX":-1,"ChunkZ":-1},
                      "mine":{"id":"INVALID"}},
            "References":{"Village":[L;id,other],"mine":[L;id],"other":[L;other]}}}),
            ),
            (
                (0, 0),
                nbt!({"xPos":0,"zPos":0,"structures":{
            "starts":{"Village":{"id":"minecraft:village","ChunkX":0,"ChunkZ":0}},
            "References":{"minecraft:village":[L;id,id,other],"mine":[L;id],"mod:Village":[L;id]}}}),
            ),
            (
                (7, 7),
                nbt!({"structures":{"References":{"Village":[L;id]}}}),
            ),
            (
                (8, 8),
                nbt!({"structures":{"References":{"Village":[L;id]}}}),
            ),
        ],
        Some((0, 0)),
    )?;
    let original = fixture(
        &dst,
        &[
            (
                to,
                nbt!({"xPos":63,"zPos":31,"structures":{
            "starts":{"ruin":{"id":"ruin"}},
            "References":{"ruin":[L;moved],"minecraft:village":[L;stationary]}}}),
            ),
            (
                dest_neighbor,
                nbt!({"xPos":64,"zPos":32,"owner":"stay","structures":{
            "starts":{"Village":{"id":"minecraft:village","ChunkX":64,"ChunkZ":32}},
            "References":{"Village":[L;stationary],"ruin":[L;moved]}}}),
            ),
            ((71, 39), nbt!({"Level":{"custom":13}})),
            ((72, 40), nbt!({"custom":"out of range"})),
            (
                (62, 30),
                nbt!({"structures":{"References":{"ruin":[L;moved]}}}),
            ),
        ],
        Some(dest_neighbor),
    )?;
    let source_selection = selection(from, (0, 0));
    let clip = selection(to, to);
    let old_source = fs::read(src.join("region/c.0.0.mcc"))?;
    let old_destination = fs::read(dst.join("region/c.64.32.mcc"))?;
    for (name, overwrite, structure_links) in [
        ("protected", false, true),
        ("normal", true, false),
        ("linked", true, true),
    ] {
        let out = tmp.path().join(name);
        apply(
            &original,
            &source_selection,
            Edit::Paste {
                source: &incoming,
                overwrite,
                structure_links,
                offset: (64, 32),
                destination: Some(&clip),
                sections: None,
            },
            &out,
        )?;
        assert_eq!(raw(&out, (72, 40))?, raw(&dst, (72, 40))?);
        if !overwrite || !structure_links {
            assert_eq!(read(&out, dest_neighbor)?, read(&dst, dest_neighbor)?);
            assert_eq!(raw(&out, (62, 30))?, raw(&dst, (62, 30))?);
            if !overwrite {
                assert_eq!(raw(&out, to)?, raw(&dst, to)?);
            }
            continue;
        }
        assert_eq!(
            read(&out, to)?.2,
            nbt!({"xPos":63,"zPos":31,"owner":"imported","structures":{
            "starts":{"Village":{"id":"minecraft:village","ChunkX":63,"ChunkZ":31},"mine":{"id":"INVALID"}},
            "References":{"Village":[L;moved,stationary],"mine":fastnbt::LongArray::new(vec![]),"other":fastnbt::LongArray::new(vec![])}}})
        );
        assert!(out.join("region/c.64.32.mcc").is_file());
        assert_ne!(fs::read(out.join("region/c.64.32.mcc"))?, old_destination);
        assert_eq!(
            read(&out, dest_neighbor)?,
            (
                130,
                100,
                nbt!({"xPos":64,"zPos":32,"owner":"stay","structures":{
            "starts":{"Village":{"id":"minecraft:village","ChunkX":64,"ChunkZ":32}},
            "References":{"Village":[L;stationary,moved],"ruin":fastnbt::LongArray::new(vec![])}}})
            )
        );
        assert_eq!(
            read(&out, (71, 39))?.2,
            nbt!({"Level":{"custom":13,"Structures":{"References":{"Village":[L;moved]}}}})
        );
        assert_eq!(
            read(&out, (62, 30))?.2,
            nbt!({"structures":{"References":{"ruin":fastnbt::LongArray::new(vec![])}}})
        );
    }
    assert_eq!(fs::read(src.join("region/c.0.0.mcc"))?, old_source);
    assert_eq!(fs::read(dst.join("region/c.64.32.mcc"))?, old_destination);
    Ok(())
}

#[test]
fn linked_import_rejects_malformed_neighbors_and_never_publishes_a_partial_copy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("base");
    let center = (0, 0);
    let next = (1, 0);
    let source = fixture(
        &src,
        &[
            (
                center,
                nbt!({"structures":{"starts":{"mine":{"id":"mine"}}}}),
            ),
            (next, nbt!({"structures":{"References":{"mine":"broken"}}})),
        ],
        None,
    )?;
    let world = fixture(&dst, &[(next, nbt!({"keep":1}))], None)?;
    let out = tmp.path().join("out");
    let original = raw(&dst, next)?;
    let selected = selection(center, center);
    let edit = |structure_links| Edit::Paste {
        source: &source,
        overwrite: false,
        structure_links,
        offset: (0, 0),
        destination: None,
        sections: None,
    };
    let err = apply(&world, &selected, edit(true), &out).unwrap_err();
    assert!(
        format!("{err:#}").contains("reference long array"),
        "{err:#}"
    );
    assert!(!out.exists());
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    assert_eq!(raw(&dst, next)?, original);
    apply(&world, &selected, edit(false), &out)?;
    assert_eq!(raw(&out, next)?, original);
    Ok(())
}

#[test]
fn zero_offset_import_keeps_both_entity_remaps_and_stationary_links() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (src, dst, out) = (
        tmp.path().join("source"),
        tmp.path().join("base"),
        tmp.path().join("copy"),
    );
    let at = (31, 0);
    let neighbor = (32, 0);
    let entity = nbt!({"UUIDMost":-1i64,"UUIDLeast":2i64,"Pos":[497.,62.,1.]});
    let original = nbt!({"DataVersion":1343,"Level":{"xPos":31,"zPos":0,
        "Entities":[entity.clone()],"Structures":{"Starts":{"Mine":{"id":"Mine"}},
        "References":{"Mine":[L;31i64],"Ruins":[L;32i64]}}}});
    let source = fixture(
        &src,
        &[
            (at, original.clone()),
            (
                neighbor,
                nbt!({"Level":{"Structures":{"References":{"Mine":[L;31i64]}}}}),
            ),
        ],
        None,
    )?;
    let base = fixture(
        &dst,
        &[
            (
                at,
                nbt!({"Level":{"Structures":{"References":{"Village":[L;32i64]}}}}),
            ),
            (
                neighbor,
                nbt!({"Level":{"Structures":{"Starts":{"Village":{"id":"Village"}}}}}),
            ),
        ],
        None,
    )?;
    apply(
        &base,
        &selection(at, at),
        Edit::Paste {
            source: &source,
            overwrite: true,
            structure_links: true,
            offset: (0, 0),
            destination: None,
            sections: None,
        },
        &out,
    )?;
    let copied = read(&out, at)?.2;
    use mca_selector::query::get;
    let level = get(&copied, "Level").unwrap();
    let Some(Value::List(entities)) = get(level, "Entities") else {
        panic!("Expected entities")
    };
    assert_eq!(entities.len(), 1);
    let uuid = |value: &Value| {
        (
            get(value, "UUIDMost").cloned(),
            get(value, "UUIDLeast").cloned(),
        )
    };
    let remapped = uuid(&entities[0]);
    assert!(matches!(
        remapped,
        (Some(Value::Long(_)), Some(Value::Long(_)))
    ));
    assert_ne!(remapped, uuid(&entity));
    assert_eq!(get(&entities[0], "Pos"), get(&entity, "Pos"));
    assert_eq!(
        get(level, "Structures"),
        Some(&nbt!({"Starts":{"Mine":{"id":"Mine"}},
        "References":{"Mine":[L;31i64],"Ruins":fastnbt::LongArray::new(vec![]),"Village":[L;32i64]}}))
    );
    assert_eq!(
        read(&out, neighbor)?.2,
        nbt!({"Level":{"Structures":{
        "Starts":{"Village":{"id":"Village"}},"References":{"Mine":[L;31i64]}}}})
    );
    assert_eq!(read(&src, at)?.2, original);
    Ok(())
}
