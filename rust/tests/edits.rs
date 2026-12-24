use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Changes, Edit, apply, apply_with_writers},
    query::Query,
    region::{LAYERS, Reader, Writer},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn record(path: &Path, layer: &str, i: usize) -> Result<(Vec<u8>, u32)> {
    let mut reader = Reader::open(&path.join(layer), Region(0, 0))?;
    let mut raw = Vec::new();
    reader.raw(i, &mut raw)?;
    Ok((raw, reader.slots[i].timestamp))
}
#[test]
fn delete_entities_follows_terrain_version_and_preserves_other_layers() -> Result<()> {
    use fastnbt::{Value, nbt};
    use mca_selector::region::encode;

    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    // 20w45a introduced separate storage. The terrain layout changed in 21w43a.
    let versions = [2567, 2680, 2681, 2843, 2844, 3465, 4500];
    for layer in LAYERS {
        let dir = src.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        for (i, v) in versions.into_iter().enumerate() {
            let tag = match layer {
                "region" if v < 2844 => nbt!({"DataVersion":v,"Level":{
                    "Entities":[{"id":"pig"}],"entities":[{"id":"keep"}],"TileEntities":[{"id":"chest"}]}}),
                "region" => nbt!({"DataVersion":v,"Entities":[{"id":"keep"}],
                    "entities":[{"id":"pig"}],"block_entities":[{"id":"chest"}]}),
                // Even a modern sidecar can be stale beside an older terrain record.
                "entities" => nbt!({"DataVersion":3465,"Position":[I;i as i32,0],
                    "Entities":[{"id":"cow"}],"entities":[{"id":"keep"}]}),
                "poi" => nbt!({"Sections":{},"Entities":[{"id":"keep"}]}),
                _ => unreachable!(),
            };
            writer.push(i, 123, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        }
        writer.finish()?;
    }
    let world = World::open(&src)?;
    let mut selected = Selection::default();
    for i in 0..versions.len() - 1 {
        selected.set(i as i32, 0, true);
    }
    let load = |path: &Path, layer: &str, i| -> Result<Value> {
        let mut r = Reader::open(&path.join(layer), Region(0, 0))?;
        let mut bytes = Vec::new();
        r.decode(i, &mut Vec::new(), &mut bytes)?;
        Ok(fastnbt::from_bytes(&bytes)?)
    };
    for (case, fields) in [
        ("simple", "DeleteEntities=1"),
        (
            "mixed",
            r#"DeleteEntities=1,CustomPOI="poi.putInt(\"marker\",1)""#,
        ),
        (
            "inline",
            r#"DeleteEntities=1,Custom="region.putInt(\"count\",entities.getList(\"Entities\").size())""#,
        ),
    ] {
        let out = temp.path().join(case);
        let changes = Changes::parse(fields, false)?;
        apply(&world, &selected, Edit::Change(&changes), &out)?;
        for (i, v) in versions.into_iter().enumerate() {
            for layer in LAYERS {
                if i == versions.len() - 1
                    || (layer == "entities" && v < 2681)
                    || (layer == "poi" && case != "mixed")
                {
                    assert_eq!(
                        record(&out, layer, i)?,
                        record(&src, layer, i)?,
                        "{case} {v} {layer}"
                    );
                    continue;
                }
                let mut expected = load(&src, layer, i)?;
                let Value::Compound(root) = &mut expected else {
                    unreachable!()
                };
                match layer {
                    "region" => {
                        if case == "inline" {
                            root.insert("count".into(), nbt!(i32::from(v < 2681)));
                        }
                        if v < 2844 {
                            let Some(Value::Compound(level)) = root.get_mut("Level") else {
                                unreachable!()
                            };
                            level.insert("Entities".into(), nbt!([]));
                        } else {
                            root.insert("entities".into(), nbt!([]));
                        }
                    }
                    "entities" => {
                        root.insert("Entities".into(), nbt!([]));
                    }
                    "poi" => {
                        root.insert("marker".into(), nbt!(1));
                    }
                    _ => unreachable!(),
                }
                let actual = load(&out, layer, i)?;
                assert_eq!(actual, expected, "{case} {v} {layer}");
            }
        }
    }
    Ok(())
}

#[test]
fn copy_on_write_and_three_layer_integrity() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("original");
    fixture::generate(&src, 1, false)?;
    for layer in ["entities", "poi"] {
        fs::create_dir(src.join(layer))?;
        fs::copy(
            src.join("region/r.0.0.mca"),
            src.join(layer).join("r.0.0.mca"),
        )?;
    }
    let snapshot = fs::read(src.join("region/r.0.0.mca"))?;
    let world = World::open(&src)?;
    let mut s = Selection::default();
    s.set(0, 0, true);
    s.set(1, 0, true);
    let export = temp.path().join("export");
    let deleted = temp.path().join("deleted");
    let restored = temp.path().join("restored");
    apply(&world, &s, Edit::Export, &export)?;
    apply(&world, &s, Edit::Delete, &deleted)?;
    assert_eq!(World::open(&export)?.count, 2);
    assert_eq!(World::open(&deleted)?.count, 1022);
    apply(
        &World::open(&deleted)?,
        &s,
        Edit::Import {
            source: &World::open(&export)?,
            overwrite: false,
        },
        &restored,
    )?;
    for layer in LAYERS {
        let path = Path::new(layer).join("r.0.0.mca");
        assert_eq!(fs::read(src.join(&path))?, snapshot);
        assert_eq!(fs::read(restored.join(&path))?, snapshot);
        assert_eq!(record(&src, layer, 1)?, record(&export, layer, 1)?);
        assert_eq!(record(&src, layer, 9)?, record(&deleted, layer, 9)?);
    }
    assert!(apply(&world, &s, Edit::Delete, &src).is_err());
    assert!(apply(&world, &s, Edit::Delete, &src.join("new")).is_err());
    assert!(apply(&world, &s, Edit::Delete, &deleted).is_err());
    let changed = temp.path().join("changed");
    apply(
        &world,
        &s,
        Edit::Change(&Changes::parse(
            "InhabitedTime=55555, LastUpdate=222",
            false,
        )?),
        &changed,
    )?;
    let check = World::open(&changed)?;
    assert_eq!(
        Query::parse("InhabitedTime=55555 AND LastUpdate=222")?.run(&check, None)?,
        s
    );
    assert_eq!(record(&src, "region", 2)?, record(&changed, "region", 2)?);
    assert_eq!(fs::read(src.join("region/r.0.0.mca"))?, snapshot);
    Ok(())
}

#[test]
fn keep_unmanaged_files_but_remove_deleted_external_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("base");
    let dir = src.join("region");
    fs::create_dir_all(dir.join("backups"))?;
    fs::create_dir(src.join("poi"))?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 123, &[0, 0, 0, 1, 130])?;
    writer.finish()?;
    fs::write(dir.join("c.0.0.mcc"), &fixture::chunk(0, 0, false)?[5..])?;
    let files = [
        "region/c.0.1.mcc",
        "region/r.0.0.mca.bak",
        "region/backups/r.0.0.mca",
        "poi/readme.txt",
    ];
    for name in files {
        fs::write(src.join(name), name)?;
    }
    let out = tmp.path().join("result");
    let mut sel = Selection::default();
    sel.set(0, 0, true);
    apply(&World::open(&src)?, &sel, Edit::Delete, &out)?;
    assert_eq!(World::open(&out)?.count, 0);
    assert!(!out.join("region/c.0.0.mcc").exists());
    for name in files {
        assert_eq!(fs::read_to_string(out.join(name))?, name);
    }
    assert!(dir.join("c.0.0.mcc").exists());
    Ok(())
}

#[test]
fn compaction_and_local_edits_preserve_unaffected_files_exactly() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source");
    let dir = source.join("region");
    fs::create_dir_all(&dir)?;
    for x in [0, 1] {
        let path = dir.join(format!("r.{x}.0.mca"));
        let mut writer = Writer::create(&path)?;
        writer.push(7, 124, &[0, 0, 0, 1, 130])?;
        writer.push(0, 125, &fixture::chunk(x * 32, 0, false)?)?;
        writer.finish()?;
        fs::write(
            dir.join(format!("c.{}.0.mcc", x * 32 + 7)),
            &fixture::chunk(x * 32 + 7, 0, false)?[5..],
        )?;
        // Force a large gap and a payload header exactly on the I/O boundary.
        let mut bytes = fs::read(&path)?;
        bytes.resize(64 * 4096, 0x59);
        bytes.extend_from_within(2 * 4096..3 * 4096);
        bytes[28..32].copy_from_slice(&((64u32 << 8) | 1).to_be_bytes());
        bytes.extend_from_slice(&[0x12; 113]);
        fs::write(&path, bytes)?;
    }
    let w = World::open(&source)?;
    let mut select = Selection::default();
    select.set(0, 0, true);
    for invalid in [0, 129] {
        let out = temp.path().join(format!("invalid-{invalid}"));
        assert!(apply_with_writers(&w, &select, Edit::Compact, &out, invalid).is_err());
        assert!(!out.exists());
    }
    let out = temp.path().join("compact");
    apply(&w, &select, Edit::Compact, &out)?;
    assert_eq!(World::open(&out)?.count, 4);
    assert_eq!(fs::metadata(out.join("region/r.0.0.mca"))?.len(), 4 * 4096);
    let serial = temp.path().join("single-writer");
    apply_with_writers(&w, &select, Edit::Compact, &serial, 1)?;
    for r in ["r.0.0.mca", "r.1.0.mca"] {
        assert_eq!(
            fs::read(serial.join("region").join(r))?,
            fs::read(out.join("region").join(r))?
        );
    }
    let trimmed = temp.path().join("trimmed");
    apply(&w, &select, Edit::Delete, &trimmed)?;
    assert_eq!(World::open(&trimmed)?.count, 3);
    for root in [out, trimmed] {
        for file in ["r.1.0.mca", "c.39.0.mcc", "c.7.0.mcc"] {
            assert_eq!(
                fs::read(root.join("region").join(file))?,
                fs::read(dir.join(file))?
            );
        }
    }
    fs::remove_file(dir.join("c.39.0.mcc"))?;
    let failed = temp.path().join("failed");
    assert!(apply(&w, &select, Edit::Compact, &failed).is_err());
    assert!(!failed.exists());
    Ok(())
}

#[test]
fn missing_external_record_aborts_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("region");
    fs::create_dir(&dir)?;
    let mut writer = Writer::create(&dir.join("r.-1.0.mca"))?;
    writer.push(31, 111, &[0, 0, 0, 1, 130])?;
    writer.finish()?;
    let world = World::open(temp.path())?;
    let selection = Selection {
        inverted: true,
        ..Default::default()
    };
    let parent = tempfile::tempdir()?;
    let out = parent.path().join("new");
    assert!(apply(&world, &selection, Edit::Export, &out).is_err());
    assert!(!out.exists());
    let body = fixture::chunk(-1, 0, false)?;
    fs::write(dir.join("c.-1.0.mcc"), &body[5..])?;
    let changed = apply(&world, &selection, Edit::Export, &out).unwrap_err();
    assert!(changed.to_string().contains("Reload the world"));
    assert!(!out.exists());
    let world = World::open(temp.path())?;
    apply(&world, &selection, Edit::Export, &out)?;
    assert_eq!(fs::read(out.join("region/c.-1.0.mcc"))?, &body[5..]);
    assert_eq!(
        Query::parse("xPos=-1 AND Compression=ZLIB_EXT")?
            .run(&World::open(&out)?, None)?
            .mask(Region(-1, 0))
            .len(),
        1
    );
    Ok(())
}

#[test]
fn import_intact_only_when_no_unused_sectors_or_slot_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("destination");
    fs::create_dir_all(src.join("region"))?;
    fs::create_dir_all(dst.join("region"))?;
    let path = Path::new("region/r.0.0.mca");
    let mut writer = Writer::create(&src.join(path))?;
    let mut selection = Selection::default();
    for i in (0..1024).rev() {
        let (x, z) = Region(0, 0).chunk(i);
        selection.set(x, z, true);
        let tag = fastnbt::nbt!({"xPos":x,"zPos":z,"DataVersion":3465});
        let encoded = mca_selector::region::encode(&fastnbt::to_bytes(&tag)?)?;
        writer.push(i, i as u32, &encoded)?;
    }
    writer.finish()?;
    let pristine = fs::read(src.join(path))?;
    let world = World::open(&dst)?;
    let import = |name: &str, selected: &Selection| -> Result<_> {
        let output = temp.path().join(name);
        let input = World::open(&src)?;
        apply(
            &world,
            selected,
            Edit::Import {
                source: &input,
                overwrite: false,
            },
            &output,
        )?;
        Ok(output)
    };
    let full = import("full", &selection)?;
    assert!(
        fs::read(full.join(path))? == pristine,
        "physical order changed"
    );
    let mut partial = selection.clone();
    partial.set(0, 0, false);
    let limited = import("partial", &partial)?;
    let reader = Reader::open(&limited.join("region"), Region(0, 0))?;
    assert_eq!(reader.mask.len(), 1023);
    assert!(!reader.mask.contains(0));
    // Unallocated sectors can contain payloads from deleted chunks.
    let mut fragmented = pristine.clone();
    fragmented.extend_from_slice(&[0x55; 4096]);
    fs::write(src.join(path), &fragmented)?;
    let packed = import("repacked", &selection)?;
    assert_eq!(
        fs::metadata(packed.join(path))?.len(),
        pristine.len() as u64
    );
    assert_eq!(record(&src, "region", 2)?, record(&packed, "region", 2)?);
    assert!(fs::read(src.join(path))? == fragmented);
    Ok(())
}

#[test]
fn unowned_external_names_survive_and_block_conflicting_conversions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dir = src.join("region");
    fs::create_dir_all(&dir)?;
    let mut selected = Selection::default();
    let mut originals = Vec::new();
    for x in [-1, 0, 31] {
        let r = Region(x, -1);
        let mut writer = Writer::create(&dir.join(r.name()))?;
        for i in [991, 0, 170, 731] {
            let (cx, cz) = r.chunk(i);
            let raw = fixture::chunk(cx, cz, false)?;
            let name = format!("c.{cx}.{cz}.mcc");
            let bytes = if i == 0 || i == 991 {
                writer.push(i, 100, &[0, 0, 0, 1, 130])?;
                raw[5..].to_vec()
            } else {
                writer.push(i, 100, &raw)?;
                selected.set(cx, cz, true);
                name.as_bytes().to_vec()
            };
            fs::write(dir.join(&name), &bytes)?;
            originals.push((name, bytes));
        }
        writer.finish()?;
    }
    let world = World::open(&src)?;
    let out = tmp.path().join("trim");
    apply(&world, &selected, Edit::Delete, &out)?;
    assert_eq!(World::open(&out)?.count, 6);
    for (name, bytes) in &originals {
        assert_eq!(fs::read(out.join("region").join(name))?, *bytes);
    }
    let conflict = tmp.path().join("conflict");
    let change = Changes::parse("Compression=ZLIB_EXT", false)?;
    let error = apply(&world, &selected, Edit::Change(&change), &conflict).unwrap_err();
    assert!(format!("{error:#}").contains("conflicts with an existing auxiliary file"));
    assert!(!conflict.exists());
    for (name, bytes) in originals {
        assert_eq!(fs::read(dir.join(name))?, bytes);
    }
    Ok(())
}

#[test]
fn import_streams_sparse_regions_only_when_every_stored_record_is_wanted() -> Result<()> {
    use mca_selector::region::{SECTOR, encode};

    fn write(dir: &Path, slots: &[usize]) -> Result<()> {
        fs::create_dir_all(dir.join("region"))?;
        let mut writer = Writer::create(&dir.join("region/r.0.0.mca"))?;
        for &i in slots {
            let chunk = fastnbt::nbt!({"xPos":i as i32,"zPos":0,"marker":i as i32});
            writer.push(i, 100 + i as u32, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
        }
        writer.finish()
    }

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let source = root.join("source");
    let base = root.join("base");
    let region = "region/r.0.0.mca";
    // Slot 27 precedes slot 2 on disk. An ordinary rewrite sorts the pair.
    write(&source, &[27, 2])?;
    fs::create_dir_all(base.join("region"))?;
    let clean = fs::read(source.join(region))?;
    let mut dirty = clean.clone();
    dirty[SECTOR..SECTOR + 4].copy_from_slice(&1234u32.to_be_bytes());
    fs::write(source.join(region), &dirty)?;
    let import = |name: &str, selection: &Selection| -> Result<_> {
        let out = root.join(name);
        apply(
            &World::open(&base)?,
            selection,
            Edit::Import {
                source: &World::open(&source)?,
                overwrite: true,
            },
            &out,
        )?;
        Ok(out)
    };

    let mut selection = Selection::default();
    selection.set(27, 0, true);
    let partial = import("one", &selection)?;
    assert_eq!(World::open(&partial)?.count, 1);
    assert_eq!(
        record(&partial, "region", 27)?,
        record(&source, "region", 27)?
    );

    selection.set(2, 0, true);
    let both = import("both", &selection)?;
    assert_eq!(fs::read(both.join(region))?, clean);
    assert_eq!(fs::read(source.join(region))?, dirty);

    // Insert a free sector between the two live records.
    dirty.splice(3 * SECTOR..3 * SECTOR, std::iter::repeat_n(0xa5, SECTOR));
    dirty[8..12].copy_from_slice(&((4u32 << 8) | 1).to_be_bytes());
    fs::write(source.join(region), &dirty)?;
    let compact = import("compact", &selection)?;
    assert_eq!(
        fs::metadata(compact.join(region))?.len(),
        clean.len() as u64
    );
    for i in [27, 2] {
        assert_eq!(
            record(&compact, "region", i)?,
            record(&source, "region", i)?
        );
    }
    assert_eq!(fs::read(source.join(region))?, dirty);

    fs::write(source.join(region), &clean)?;
    write(&base, &[5])?;
    let merged = import("merged", &selection)?;
    assert_eq!(World::open(&merged)?.count, 3);
    assert_eq!(record(&merged, "region", 5)?, record(&base, "region", 5)?);
    Ok(())
}
