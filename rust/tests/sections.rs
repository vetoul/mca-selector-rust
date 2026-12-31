use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Changes, Edit, apply},
    query::get,
    region::{LAYERS, Reader, Writer, encode},
    sections::Sections,
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn create(path: &Path, id: &str, sidecars: bool) -> Result<World> {
    for layer in LAYERS {
        if layer != "region" && !sidecars {
            continue;
        }
        let dir = path.join(layer);
        fs::create_dir_all(&dir)?;
        let mut w = Writer::create(&dir.join("r.0.0.mca"))?;
        let section = |y: i8| nbt!({"Y":y,"source":id,"block_states":{"palette":[{"Name":"minecraft:stone"}]},"biomes":{"palette":["minecraft:desert"]},"BlockLight":[B;1]});
        let block = |y| nbt!({"x":2,"y":y,"z":1,"id":id});
        let ent = |y: f64| nbt!({"Pos":[2.5,y,1.5],"id":id,"Passengers":[{"Pos":[2.5,y+1.0,1.5]}]});
        let poi = |y| nbt!({"Records":[{"pos":[I;2,y,1],"id":id}]});
        let data = match layer {
            "region" => {
                nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"yPos":-1,"Status":"minecraft:full",
                "sections":[section(-1),section(0),section(1)],
                "block_entities":[block(-2),block(5),block(19)],
                "fluid_ticks":[block(-2),block(5),block(19)],
                "PostProcessing":[[2i16],[3i16],[4i16]],
                "Heightmaps":{"WORLD_SURFACE":[L;123]},"isLightOn":1i8,"opaque":id})
            }
            "entities" => {
                nbt!({"DataVersion":3465,"Position":[I;0,0],"Entities":[ent(-0.5),ent(5.0),ent(19.0)]})
            }
            "poi" => nbt!({"DataVersion":3465,"Sections":{"-1":poi(-2),"0":poi(5),"1":poi(19)}}),
            _ => unreachable!(),
        };
        w.push(0, 482, &encode(&fastnbt::to_bytes(&data)?)?)?;
        w.finish()?;
    }
    World::open(path)
}
fn read(path: &Path, layer: &str, x: i32) -> Result<Value> {
    let (r, i) = Region::at(x, 0);
    let mut reader = Reader::open(&path.join(layer), r)?;
    let mut buf = Vec::new();
    reader.decode(i, &mut Vec::new(), &mut buf)?;
    Ok(fastnbt::from_bytes(&buf)?)
}
fn list<'a>(root: &'a Value, key: &str) -> &'a [Value] {
    let Some(Value::List(items)) = get(root, key) else {
        panic!("no list {key}")
    };
    items
}
fn selected() -> Selection {
    let mut s = Selection::default();
    s.set(0, 0, true);
    s
}

#[test]
fn shifted_command_blocks_keep_commands_and_output_literal() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("src");
    fs::create_dir_all(root.join("region"))?;
    let file = root.join("region/r.0.0.mca");
    let mut writer = Writer::create(&file)?;
    let command = r#"execute positioned 2 5 1 run say ~ ~1 ~ 🚀"#;
    let output = r#"{"text":"2, 5, 1"}"#;
    let block = nbt!({"id":"minecraft:command_block","x":2,"y":5,"z":1,
                      "Command":command, "LastOutput":output, "SuccessCount":7});
    let chunk = nbt!({"DataVersion":3465, "xPos":0, "zPos":0, "yPos":-1, "Status":"minecraft:full",
        "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:command_block"}]},
                     "biomes":{"palette":["minecraft:plains"]}}],
        "block_entities":[block.clone()]});
    writer.push(0, 123, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
    writer.finish()?;
    let original = fs::read(&file)?;
    let source = World::open(&root)?;
    let destination = create(&temp.path().join("dst"), "destination", false)?;
    for (x, dy) in [(0, 1), (-32, -1)] {
        let ranges = Sections::parse("0", dy)?;
        let out = temp.path().join(format!("shift-{dy}"));
        apply(
            &destination,
            &selected(),
            Edit::Paste {
                structure_links: None,
                source: &source,
                offset: (x, 0),
                destination: None,
                overwrite: true,
                sections: Some(&ranges),
            },
            &out,
        )?;
        let result = read(&out, "region", x)?;
        let mut expected = block.clone();
        let Value::Compound(tags) = &mut expected else {
            unreachable!()
        };
        tags.insert("x".into(), nbt!(x * 16 + 2));
        tags.insert("y".into(), nbt!(5 + dy * 16));
        let moved = list(&result, "block_entities")
            .iter()
            .filter(|e| get(e, "Command").is_some())
            .collect::<Vec<_>>();
        assert_eq!(moved, [&expected]);
        assert_eq!(fs::read(&file)?, original);
    }
    Ok(())
}

#[test]
fn partial_section_merge_preserves_unselected_data_in_all_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dst = create(&tmp.path().join("dst"), "destination", true)?;
    let source = create(&tmp.path().join("src"), "import", true)?;
    let out = tmp.path().join("out");
    let ranges = Sections::parse("-1", 2)?;
    apply(
        &dst,
        &selected(),
        Edit::Paste {
            structure_links: None,
            source: &source,
            offset: (0, 0),
            destination: None,
            overwrite: true,
            sections: Some(&ranges),
        },
        &out,
    )?;
    let region = read(&out, "region", 0)?;
    assert_eq!(get(&region, "opaque"), Some(&nbt!("destination")));
    assert_eq!(get(&region, "Heightmaps"), None);
    assert_eq!(get(&region, "isLightOn"), None);
    let sections = list(&region, "sections");
    assert_eq!(sections.len(), 3);
    assert_eq!(get(&sections[0], "source"), Some(&nbt!("destination")));
    assert_eq!(get(&sections[2], "source"), Some(&nbt!("import")));
    assert_eq!(get(&sections[2], "Y"), Some(&nbt!(1i8)));
    assert_eq!(get(&sections[2], "BlockLight"), None);
    assert_eq!(
        list(&region, "PostProcessing"),
        &[nbt!([2i16]), nbt!([3i16]), nbt!([2i16])]
    );
    for name in ["block_entities", "fluid_ticks"] {
        let rows = list(&region, name);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2], nbt!({"x":2,"y":30,"z":1,"id":"import"}));
    }
    let entities = read(&out, "entities", 0)?;
    let rows = list(&entities, "Entities");
    assert_eq!(rows.len(), 3);
    assert_eq!(list(&rows[2], "Pos")[1], nbt!(31.5));
    assert_eq!(list(&list(&rows[2], "Passengers")[0], "Pos")[1], nbt!(32.5));
    let poi = read(&out, "poi", 0)?;
    let poi = get(&poi, "Sections").unwrap();
    assert_eq!(
        get(poi, "1"),
        Some(&nbt!({"Records":[{"pos":[I;2,30,1],"id":"import"}]}))
    );
    assert_eq!(
        get(poi, "0"),
        Some(&nbt!({"Records":[{"pos":[I;2,5,1],"id":"destination"}]}))
    );
    Ok(())
}
#[test]
fn open_ranges_shift_only_real_source_rows_in_every_layer() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dst = create(&tmp.path().join("dst"), "destination", true)?;
    for sidecars in [true, false] {
        let source = create(
            &tmp.path().join(format!("src-{sidecars}")),
            "import",
            sidecars,
        )?;
        for (scope, dy, row) in [("1:", -1, 4i16), (":-1", 1, 2i16)] {
            let slice = Sections::parse(scope, dy)?;
            let out = tmp.path().join(format!("out-{dy}-{sidecars}"));
            apply(
                &dst,
                &selected(),
                Edit::Paste {
                    source: &source,
                    offset: (0, 0),
                    destination: None,
                    overwrite: true,
                    sections: Some(&slice),
                    structure_links: None,
                },
                &out,
            )?;
            let chunk = read(&out, "region", 0)?;
            let terrain = list(&chunk, "sections");
            assert_eq!(terrain.len(), 3);
            for (index, name) in ["destination", "import", "destination"].iter().enumerate() {
                assert_eq!(get(&terrain[index], "source"), Some(&nbt!(*name)));
            }
            assert_eq!(
                list(&chunk, "PostProcessing"),
                &[nbt!([2i16]), nbt!([row]), nbt!([4i16])]
            );
            for key in ["block_entities", "fluid_ticks"] {
                let entries = list(&chunk, key);
                assert_eq!(entries.len(), 3);
                assert_eq!(get(&entries[0], "y"), Some(&nbt!(-2)));
                assert_eq!(get(&entries[1], "y"), Some(&nbt!(19)));
                assert_eq!(get(&entries[2], "id"), Some(&nbt!("import")));
            }
            let actors = read(&out, "entities", 0)?;
            let entries = list(&actors, "Entities");
            assert_eq!(entries.len(), 2 + usize::from(sidecars));
            assert_eq!(list(&entries[0], "Pos")[1], nbt!(-0.5));
            assert_eq!(list(&entries[1], "Pos")[1], nbt!(19.0));
            let poi = read(&out, "poi", 0)?;
            let slots = get(&poi, "Sections").unwrap();
            for edge in ["-1", "1"] {
                assert_eq!(
                    get(&list(get(slots, edge).unwrap(), "Records")[0], "id"),
                    Some(&nbt!("destination"))
                );
            }
            assert_eq!(get(slots, "0").is_some(), sidecars);
        }
    }
    Ok(())
}

#[test]
fn modern_vertical_pastes_reject_lost_terrain_and_nonexistent_source_heights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let world = create(&tmp.path().join("world"), "source", true)?;
    let before = fs::read(world.base.join("region/r.0.0.mca"))?;
    for (i, (scope, shift)) in [("1", 1), ("-1", -1), ("2", -1), ("-2", 1), (":", 1)]
        .into_iter()
        .enumerate()
    {
        let slice = Sections::parse(scope, shift)?;
        for x in [0, 32] {
            let out = tmp.path().join(format!("rejected-{i}-{x}"));
            let err = apply(
                &world,
                &selected(),
                Edit::Paste {
                    source: &world,
                    offset: (x, 0),
                    destination: None,
                    overwrite: true,
                    sections: Some(&slice),
                    structure_links: None,
                },
                &out,
            )
            .unwrap_err();
            assert!(format!("{err:#}").contains("saved build range"), "{err:#}");
            assert!(!out.exists());
            assert_eq!(fs::read(world.base.join("region/r.0.0.mca"))?, before);
        }
    }
    Ok(())
}

#[test]
fn partial_import_can_create_chunks_and_remove_only_targeted_sidecar_data() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dst = create(&tmp.path().join("dst"), "dst", true)?;
    let source = create(&tmp.path().join("src"), "source", false)?;
    let ranges = Sections::parse("0:1", -1)?;
    let edit = |x| Edit::Paste {
        structure_links: None,
        source: &source,
        offset: (x, 0),
        destination: None,
        overwrite: true,
        sections: Some(&ranges),
    };
    let out = tmp.path().join("out");
    apply(&dst, &selected(), edit(0), &out)?;
    let entities = read(&out, "entities", 0)?;
    let rows = list(&entities, "Entities");
    assert_eq!(rows.len(), 1);
    assert_eq!(list(&rows[0], "Pos")[1], nbt!(19.0));
    let shifted = tmp.path().join("shift");
    apply(&dst, &selected(), edit(-32), &shifted)?;
    let region = read(&shifted, "region", -32)?;
    let rows = list(&region, "sections");
    assert_eq!(rows.len(), 2);
    assert_eq!(get(&rows[0], "Y"), Some(&nbt!(-1i8)));
    assert_eq!(
        list(&region, "block_entities")[0],
        nbt!({"x":-510,"y":-11,"z":1,"id":"source"})
    );
    assert_eq!(list(&read(&dst.base, "entities", 0)?, "Entities").len(), 3);
    Ok(())
}
#[test]
fn repeated_section_clears_combine_across_all_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"), "id", true)?;
    let reference = tmp.path().join("single");
    let clear = Changes::parse(r#"DeleteSections=":-1,1:""#, false)?;
    apply(&w, &selected(), Edit::Change(&clear), &reference)?;
    for (index, fields) in [
        "DeleteSections=-1,DeleteSections=1",
        "DeleteSections=1:,DeleteSections=:-1",
        r#"DeleteSections="-4:-1,-1",DeleteSections=1:3,DeleteSections=2:5"#,
    ]
    .into_iter()
    .enumerate()
    {
        let out = tmp.path().join(index.to_string());
        let clear = Changes::parse(fields, false)?;
        apply(&w, &selected(), Edit::Change(&clear), &out)?;
        for layer in LAYERS {
            assert_eq!(
                read(&out, layer, 0)?,
                read(&reference, layer, 0)?,
                "{fields} in {layer}"
            );
        }
    }
    assert!(Changes::parse("DeleteSections=-1,DeleteSections=3:1", false).is_err());
    assert_eq!(list(&read(&w.base, "entities", 0)?, "Entities").len(), 3);
    Ok(())
}

#[test]
fn inline_script_observes_only_the_preceding_section_clears() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"), "id", true)?;
    let fields = r#"DeleteSections=-1,DeleteSections=1,Custom="region.putInt(\"remaining\",entities.getList(\"Entities\").size())",DeleteSections=0"#;
    let clear = Changes::parse(fields, false)?;
    let out = tmp.path().join("script");
    apply(&w, &selected(), Edit::Change(&clear), &out)?;
    let terrain = read(&out, "region", 0)?;
    assert_eq!(get(&terrain, "remaining"), Some(&nbt!(1)));
    assert!(list(&terrain, "block_entities").is_empty());
    assert!(list(&read(&out, "entities", 0)?, "Entities").is_empty());
    Ok(())
}

#[test]
fn delete_ranges_retain_biomes_and_reject_invalid_requests() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let w = create(&tmp.path().join("src"), "id", true)?;
    let out = tmp.path().join("clear");
    let change = Changes::parse(r#"DeleteSections=":-1,1:",InhabitedTime=600"#, true)?;
    apply(&w, &selected(), Edit::Change(&change), &out)?;
    let region = read(&out, "region", 0)?;
    let sections = list(&region, "sections");
    for i in [0, 2] {
        assert_eq!(
            get(&sections[i], "block_states"),
            Some(&nbt!({"palette":[{"Name":"minecraft:air"}]}))
        );
        assert_eq!(
            get(&sections[i], "biomes"),
            Some(&nbt!({"palette":["minecraft:desert"]}))
        );
    }
    assert_eq!(get(&region, "InhabitedTime"), Some(&nbt!(600i64)));
    assert_eq!(list(&read(&out, "entities", 0)?, "Entities").len(), 1);
    assert_eq!(list(&region, "block_entities").len(), 1);
    assert_eq!(
        get(&read(&out, "poi", 0)?, "Sections"),
        Some(&nbt!({"0":{"Records":[{"pos":[I;2,5,1],"id":"id"}]}}))
    );
    for spec in ["3:1", "abc", "4:7:0", "128", "-129", "1,,2"] {
        assert!(Sections::parse(spec, 0).is_err())
    }
    let overflow = tmp.path().join("overflow");
    let range = Sections::parse(":", 127)?;
    assert!(
        apply(
            &w,
            &selected(),
            Edit::Paste {
                structure_links: None,
                source: &w,
                offset: (1, 0),
                destination: None,
                overwrite: false,
                sections: Some(&range)
            },
            &overflow
        )
        .is_err()
    );
    assert!(!overflow.exists());
    Ok(())
}

fn legacy_with_actors(path: &Path, actors: Value) -> Result<World> {
    let dir = path.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    let chunk = nbt!({"DataVersion":2567, "Level":{
        "xPos":0,"zPos":0,"Entities":actors,
        "Sections":[{"Y":0i8, "Palette":[{"Name":"minecraft:stone"}]}],
        "Biomes":fastnbt::IntArray::new(vec![1;1024])
    }});
    writer.push(0, 42, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
    writer.finish()?;
    World::open(path)
}

#[test]
fn legacy_entity_placeholders_survive_section_edits_and_imports() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let placeholder = Value::LongArray(fastnbt::LongArray::new(vec![]));
    let empty = legacy_with_actors(&tmp.path().join("empty"), placeholder.clone())?;
    let original = fs::read(empty.root.join("region/r.0.0.mca"))?;
    let clear = Changes::parse("DeleteSections=0", false)?;
    let cleared = tmp.path().join("cleared");
    apply(&empty, &selected(), Edit::Change(&clear), &cleared)?;
    let chunk = read(&cleared, "region", 0)?;
    let level = get(&chunk, "Level").unwrap();
    assert!(list(level, "Sections").is_empty());
    assert_eq!(get(level, "Entities"), Some(&placeholder));

    let vacant = legacy_with_actors(&tmp.path().join("vacant"), nbt!([]))?;
    let mob = nbt!({"id":"minecraft:pig","Pos":[1.,5.,2.],"UUID":[I;1,2,3,4]});
    let occupied = legacy_with_actors(&tmp.path().join("occupied"), nbt!([mob.clone()]))?;
    let bottom = Sections::parse("0", 0)?;
    for (case, source, x, sections) in [
        ("whole", &empty, 32, None),
        ("partial", &empty, 1, Some(&bottom)),
        ("vacant", &vacant, 0, Some(&bottom)),
        ("occupied", &occupied, 0, Some(&bottom)),
    ] {
        let out = tmp.path().join(format!("import-{case}"));
        apply(
            &empty,
            &selected(),
            Edit::Paste {
                structure_links: None,
                source,
                offset: (x, 0),
                destination: None,
                overwrite: true,
                sections,
            },
            &out,
        )?;
        let chunk = read(&out, "region", x)?;
        let level = get(&chunk, "Level").unwrap();
        assert_eq!(get(level, "xPos"), Some(&nbt!(x)));
        assert_eq!(list(level, "Sections").len(), 1);
        if case == "occupied" {
            let imported = list(level, "Entities");
            assert_eq!(imported.len(), 1);
            assert_eq!(get(&imported[0], "Pos"), get(&mob, "Pos"));
            assert_eq!(get(&imported[0], "id"), get(&mob, "id"));
            assert!(get(&imported[0], "UUID").is_some());
            assert_ne!(get(&imported[0], "UUID"), get(&mob, "UUID"));
        } else {
            assert_eq!(get(level, "Entities"), Some(&placeholder), "{case}");
        }
    }
    assert_eq!(original, fs::read(empty.root.join("region/r.0.0.mca"))?);
    Ok(())
}

#[test]
fn invalid_legacy_entity_arrays_reject_changes_and_copies() -> Result<()> {
    for actors in [
        nbt!([L; 123]),
        Value::IntArray(fastnbt::IntArray::new(vec![])),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = legacy_with_actors(&tmp.path().join("src"), actors)?;
        let dst = legacy_with_actors(&tmp.path().join("dst"), nbt!([]))?;
        let clear = Changes::parse("DeleteSections=0", false)?;
        let out = tmp.path().join("out");
        let partial = Sections::parse("0", 0)?;
        assert!(apply(&src, &selected(), Edit::Change(&clear), &out).is_err());
        assert!(!out.exists());
        for (from, to, sections) in [
            (&src, &dst, None),
            (&src, &dst, Some(&partial)),
            (&dst, &src, Some(&partial)),
        ] {
            assert!(
                apply(
                    to,
                    &selected(),
                    Edit::Paste {
                        structure_links: None,
                        source: from,
                        offset: (0, 0),
                        destination: None,
                        overwrite: true,
                        sections
                    },
                    &out
                )
                .is_err()
            );
            assert!(!out.exists());
        }
    }
    Ok(())
}

fn grid_world(path: &Path, size: usize, bottom: i32, from: i8, marker: i32) -> Result<World> {
    grid_fixture(path, size, bottom, from, marker, true)
}

fn grid_fixture(
    path: &Path,
    size: usize,
    bottom: i32,
    from: i8,
    marker: i32,
    biomes: bool,
) -> Result<World> {
    let dir = path.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    let cells = (0..size).map(|i| marker + i as i32).collect::<Vec<_>>();
    let version = match (size, bottom) {
        (1536, -4) => 2694,
        (_, 0) => 2586,
        _ => 2730,
    };
    let mut level = nbt!({"DataVersion":version,
         "Level":{"xPos":0,"zPos":0,"Biomes":fastnbt::IntArray::new(cells),
          "Sections":[{"Y":from,"Palette":[{"Name":"minecraft:stone"}],"source":marker}]}});
    if version == 2730 {
        // Only one layer has terrain. The section list alone does not
        // determine the bottom, including for a 1024-cell grid.
        let (bits, per_word, len) = if size == 2560 {
            (10, 6, 43)
        } else {
            (9, 7, 37)
        };
        let mut words = vec![0i64; len];
        let height = (i64::from(from) + 1 - i64::from(bottom)) * 16;
        for i in 0..256 {
            words[i / per_word] |= height << (bits * (i % per_word));
        }
        let Value::Compound(ref mut root) = level else {
            unreachable!()
        };
        let Some(Value::Compound(tags)) = root.get_mut("Level") else {
            unreachable!()
        };
        tags.insert(
            "Heightmaps".into(),
            nbt!({"WORLD_SURFACE":fastnbt::LongArray::new(words)}),
        );
        if !biomes {
            tags.remove("Biomes");
            let mut rows = vec![nbt!([]); size / 64];
            rows[(i32::from(from) - bottom) as usize] = nbt!([marker as i16]);
            tags.insert("PostProcessing".into(), Value::List(rows));
        }
    }
    writer.push(0, 42, &encode(&fastnbt::to_bytes(&level)?)?)?;
    writer.finish()?;
    World::open(path)
}

fn single_chunk(dir: &Path, root: &Value) -> Result<World> {
    let world = dir.join("world");
    fs::create_dir_all(world.join("region"))?;
    let mut writer = Writer::create(&world.join("region/r.0.0.mca"))?;
    writer.push(0, 42, &encode(&fastnbt::to_bytes(root)?)?)?;
    writer.finish()?;
    World::open(&world)
}

fn overwrite(
    source: &World,
    destination: &World,
    scope: &str,
    shift: i32,
    x: i32,
    out: &Path,
) -> Result<()> {
    apply(
        destination,
        &selected(),
        Edit::Paste {
            source,
            offset: (x, 0),
            destination: None,
            overwrite: true,
            sections: Some(&Sections::parse(scope, shift)?),
            structure_links: None,
        },
        out,
    )
}

#[test]
fn unknown_build_height_needs_explicit_bounds_only_for_shifted_overwrites() -> Result<()> {
    for chunk in [
        nbt!({"DataVersion":2730, "Level":{"xPos":0,"zPos":0,
              "Sections":[{"Y":1i8,"Palette":[{"Name":"minecraft:stone"}]}]}}),
        nbt!({"DataVersion":3465, "xPos":0,"zPos":0,"yPos":0,
              "sections":[{"Y":1i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}]}),
    ] {
        let tmp = tempfile::tempdir()?;
        let world = single_chunk(tmp.path(), &chunk)?;
        let file = world.root.join("region/r.0.0.mca");
        let before = fs::read(&file)?;
        let paste =
            |scope: &str, shift, x, out: &Path| overwrite(&world, &world, scope, shift, x, out);
        let out = tmp.path().join("rejected");
        let err = paste("1:", -1, 0, &out).unwrap_err();
        assert!(format!("{err:#}").contains("Specify both ends"), "{err:#}");
        assert!(!out.exists());
        paste("1", -1, 0, &tmp.path().join("explicit"))?;
        paste("1:", 0, 0, &tmp.path().join("no-shift"))?;
        paste("1:", -1, 1, &tmp.path().join("new"))?;
        assert_eq!(before, fs::read(file)?);
    }
    Ok(())
}

#[test]
fn paste_protects_sidecars_in_empty_terrain_slots() -> Result<()> {
    let chunk = nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"yPos":0,
        "sections":[{"Y":1i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}]});
    for layer in ["poi", "entities"] {
        let (existing, empty) = if layer == "poi" {
            (
                nbt!({"DataVersion":3465,"Sections":{"1":{"Records":[{"pos":[I;19,19,1]}]}}}),
                nbt!({"DataVersion":3465,"Sections":{}}),
            )
        } else {
            (
                nbt!({"DataVersion":3465,"Position":[I;1,0],
                "Entities":[{"Pos":[19.5,19.,1.5],"id":"minecraft:pig","UUID":[I;1,2,3,4]}]}),
                nbt!({"DataVersion":3465,"Position":[I;0,0],"Entities":[]}),
            )
        };
        for incoming in [true, false] {
            let tmp = tempfile::tempdir()?;
            let base = single_chunk(tmp.path(), &chunk)?.root;
            let file = base.join(layer).join("r.0.0.mca");
            fs::create_dir_all(base.join(layer))?;
            let mut writer = Writer::create(&file)?;
            if incoming {
                writer.push(0, 42, &encode(&fastnbt::to_bytes(&empty)?)?)?;
            }
            writer.push(1, 42, &encode(&fastnbt::to_bytes(&existing)?)?)?;
            writer.finish()?;
            let world = World::open(&base)?;
            let before = fs::read(&file)?;
            let paste = |sections: Option<&Sections>, overwrite, out: &Path| {
                apply(
                    &world,
                    &selected(),
                    Edit::Paste {
                        source: &world,
                        offset: (1, 0),
                        destination: None,
                        overwrite,
                        sections,
                        structure_links: None,
                    },
                    out,
                )
            };
            let out = tmp.path().join("result");
            let err = paste(Some(&Sections::parse("1:", -1)?), false, &out).unwrap_err();
            assert!(
                format!("{err:#}").contains("Specify both ends"),
                "{layer} {incoming} {err:#}"
            );
            assert!(!out.exists());
            // A whole paste or moving the source section onto Y=1 would
            // remove the existing record, even with no incoming sidecar.
            for scope in [
                None,
                Some(Sections::parse(":", 0)?),
                Some(Sections::parse("1", 0)?),
            ] {
                let err = paste(scope.as_ref(), false, &out).unwrap_err();
                let message = format!("{err:#}");
                assert!(
                    message.contains("Overwrite")
                        && message.contains(layer)
                        && message.contains("(1, 0)"),
                    "{message}"
                );
                assert!(!out.exists());
            }
            // A non-overlapping section at Y=0 remains eligible.
            paste(Some(&Sections::parse("1", -1)?), false, &out)?;
            assert_eq!(read(&out, layer, 1)?, existing);
            let replaced = tmp.path().join("replaced");
            paste(Some(&Sections::parse("1", 0)?), true, &replaced)?;
            let erased = read(&replaced, layer, 1)?;
            if layer == "poi" {
                assert_eq!(get(&erased, "Sections"), Some(&nbt!({})));
            } else {
                assert!(list(&erased, "Entities").is_empty());
            }
            assert_eq!(before, fs::read(file)?);
        }
    }
    Ok(())
}

#[test]
fn same_position_import_protects_sidecars_before_copying_a_whole_file() -> Result<()> {
    for layer in ["poi", "entities"] {
        for incoming in [true, false] {
            let tmp = tempfile::tempdir()?;
            let src = create(&tmp.path().join("source"), "incoming", incoming)?;
            let dst = tmp.path().join("destination");
            fs::create_dir_all(dst.join("region"))?;
            fs::create_dir_all(dst.join(layer))?;
            let file = dst.join(layer).join("r.0.0.mca");
            let existing = if layer == "poi" {
                nbt!({"DataVersion":3465,"Sections":{"1":{"Records":[{"pos":[I;2,19,1]}]}}})
            } else {
                nbt!({"DataVersion":3465,"Position":[I;0,0],
                    "Entities":[{"Pos":[2.5,19.,1.5],"id":"minecraft:pig"}]})
            };
            let mut writer = Writer::create(&file)?;
            writer.push(0, 42, &encode(&fastnbt::to_bytes(&existing)?)?)?;
            writer.finish()?;
            let before = fs::read(&file)?;
            let world = World::open(&dst)?;
            let out = tmp.path().join("out");
            let import = |overwrite| {
                apply(
                    &world,
                    &selected(),
                    Edit::Import {
                        source: &src,
                        overwrite,
                    },
                    &out,
                )
            };
            let err = import(false).unwrap_err();
            let message = format!("{err:#}");
            assert!(
                message.contains("Overwrite")
                    && message.contains(layer)
                    && message.contains("(0, 0)"),
                "{message}"
            );
            assert!(!out.exists());
            import(true)?;
            assert_eq!(read(&out, "region", 0)?, read(&src.root, "region", 0)?);
            if incoming {
                assert_eq!(read(&out, layer, 0)?, read(&src.root, layer, 0)?);
            } else {
                assert!(!out.join(layer).join("r.0.0.mca").exists());
            }
            assert_eq!(before, fs::read(file)?);
        }
    }
    Ok(())
}

#[test]
fn column_biomes_use_fixed_limits_even_for_sparse_terrain() -> Result<()> {
    for version in [0, 1343, 1631, 1952] {
        let tmp = tempfile::tempdir()?;
        let (section, columns) = if version < 1451 {
            (
                nbt!({"Y":0i8,"Blocks":fastnbt::ByteArray::new(vec![1;4096]),
                "Data":fastnbt::ByteArray::new(vec![0;2048])}),
                Value::ByteArray(fastnbt::ByteArray::new(vec![1; 256])),
            )
        } else {
            (
                nbt!({"Y":0i8,"Palette":[{"Name":"minecraft:stone"}],
                "BlockStates":fastnbt::LongArray::new(vec![0;256])}),
                Value::IntArray(fastnbt::IntArray::new(vec![1; 256])),
            )
        };
        let mut root = nbt!({"Level":{"xPos":0,"zPos":0,"Biomes":columns.clone(),
            "Sections":[section],"TileTicks":[{"x":2,"y":255,"z":1,"i":"minecraft:stone"}]}});
        if version != 0 {
            let Value::Compound(tags) = &mut root else {
                unreachable!()
            };
            tags.insert("DataVersion".into(), Value::Int(version));
        }
        let world = single_chunk(tmp.path(), &root)?;
        let file = world.root.join("region/r.0.0.mca");
        let before = fs::read(&file)?;
        let paste =
            |scope: &str, shift, out: &Path| overwrite(&world, &world, scope, shift, 0, out);
        let out = tmp.path().join("shifted");
        paste(":0", 1, &out)?;
        let result = read(&out, "region", 0)?;
        let level = get(&result, "Level").unwrap();
        assert_eq!(get(level, "Biomes"), Some(&columns));
        let terrain = list(level, "Sections");
        assert_eq!(terrain.len(), 2);
        for y in [0i8, 1] {
            assert!(terrain.iter().any(|s| get(s, "Y") == Some(&nbt!(y))));
        }
        // A tick can be the only record in an otherwise empty section.
        let rejected = tmp.path().join("rejected");
        for (scope, shift) in [("-1", 1), ("16:", -1), ("0", -1), (":", -1), ("15", 1)] {
            let err = paste(scope, shift, &rejected).unwrap_err();
            assert!(
                format!("{err:#}").contains("saved build range"),
                "{version} {scope} {err:#}"
            );
            assert!(!rejected.exists());
        }
        assert_eq!(before, fs::read(file)?);
    }
    Ok(())
}

#[test]
fn open_legacy_pastes_preserve_the_destination_edge() -> Result<()> {
    for (cells, bottom, biomes) in [
        (1024, 0, true),  // 1.16
        (1536, -4, true), // 21w06a
        (1024, -4, true), // shifted 1.17, same cell count as 1.16
        (2560, -8, true),
        (1024, 4, false), // unfinished 1.17, only processing rows
    ] {
        let top = bottom + (cells / 64) as i32 - 1;
        for (edge, dy, scope) in [
            (top, -1, format!("{top}:")),
            (bottom, 1, format!(":{bottom}")),
        ] {
            let tmp = tempfile::tempdir()?;
            let make = |dir: &str, marker| {
                grid_fixture(
                    &tmp.path().join(dir),
                    cells,
                    bottom,
                    edge as i8,
                    marker,
                    biomes,
                )
            };
            let source = make("src", 10000)?;
            let destination = make("dst", 20000)?;
            let original = |world: &World| fs::read(world.root.join("region/r.0.0.mca"));
            let before = (original(&source)?, original(&destination)?);
            let paste = |selection: &str, dir: &str| -> Result<Value> {
                let out = tmp.path().join(dir);
                overwrite(&source, &destination, selection, dy, 0, &out)?;
                read(&out, "region", 0)
            };
            let pasted = paste(&scope, "open")?;
            let level = get(&pasted, "Level").unwrap();
            let terrain = list(level, "Sections");
            assert_eq!(terrain.len(), 2, "{cells} cells at {bottom}, {scope}");
            for (y, marker) in [(edge, 20000), (edge + dy, 10000)] {
                assert!(terrain.iter().any(|s| {
                    get(s, "Y") == Some(&nbt!(y as i8)) && get(s, "source") == Some(&nbt!(marker))
                }));
                let row = (y - bottom) as usize;
                if biomes {
                    let Some(Value::IntArray(ids)) = get(level, "Biomes") else {
                        panic!()
                    };
                    for i in 0..64 {
                        assert_eq!(ids[row * 64 + i], marker + (edge - bottom) * 64 + i as i32);
                    }
                } else {
                    assert_eq!(list(level, "PostProcessing")[row], nbt!([marker as i16]));
                }
            }
            assert_eq!(pasted, paste(&edge.to_string(), "bounded")?);
            assert_eq!(before, (original(&source)?, original(&destination)?));
        }
    }
    Ok(())
}

#[test]
fn three_dimensional_biome_rows_follow_partial_transfers() -> Result<()> {
    for (size, bottom, source_y, dy) in [
        (1024, 0, 6, -3),
        (1024, 0, 0, 15),
        (1024, -4, -4, 15),
        (1024, -4, 1, -5),
        (1024, 4, 6, 13),
        (1024, 4, 19, -15),
        (1536, -4, -2, 2),
        (1536, -4, 0, -4),
        (2560, -8, -8, 39),
        (2560, -8, 27, -35),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = grid_world(&tmp.path().join("src"), size, bottom, source_y, 10000)?;
        let dst = grid_world(&tmp.path().join("dst"), size, bottom, 10, 20000)?;
        let range = Sections::parse(&source_y.to_string(), dy)?;
        for x in [0, 1] {
            let out = tmp.path().join(format!("world{x}"));
            apply(
                &dst,
                &selected(),
                Edit::Paste {
                    structure_links: None,
                    source: &src,
                    offset: (x, 0),
                    destination: None,
                    overwrite: true,
                    sections: Some(&range),
                },
                &out,
            )?;
            let root = read(&out, "region", x)?;
            let body = get(&root, "Level").unwrap();
            let Some(Value::IntArray(cells)) = get(body, "Biomes") else {
                panic!()
            };
            if size == 2560 || (size == 1024 && bottom != 0) {
                assert!(get(body, "yPos").is_none());
                let maps = get(body, "Heightmaps").unwrap();
                let Some(Value::LongArray(words)) = get(maps, "WORLD_SURFACE") else {
                    panic!()
                };
                let (bits, per_word, len) = if size == 2560 {
                    (10, 6, 43)
                } else {
                    (9, 7, 37)
                };
                assert_eq!(words.len(), len);
                let mut top = i32::from(source_y) + dy;
                if x == 0 {
                    top = top.max(10);
                }
                for i in 0..256 {
                    assert_eq!(
                        (words[i / per_word] >> ((i % per_word) * bits)) & ((1 << bits) - 1),
                        i64::from(top + 1 - bottom) * 16
                    );
                }
            }
            assert_eq!(cells.len(), size);
            for (i, &v) in cells.iter().enumerate() {
                let y = i as i32 / 64 + bottom;
                let expected = if y == i32::from(source_y) + dy {
                    10000 + i as i32 - 64 * dy
                } else if x == 0 {
                    20000 + i as i32
                } else {
                    0
                };
                assert_eq!(v, expected, "cell {i} in {size} grid, offset {dy}");
            }
            let moved = list(body, "Sections")
                .iter()
                .find(|s| get(s, "source") == Some(&nbt!(10000)))
                .unwrap();
            assert_eq!(get(moved, "Y"), Some(&nbt!(source_y + dy as i8)));
        }
    }
    Ok(())
}

#[test]
fn partial_transfers_without_biomes_use_the_saved_processing_rows() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let source = grid_fixture(&dir.join("src"), 1024, -4, 6, 100, false)?;
    let destination = grid_fixture(&dir.join("dst"), 1024, -4, 7, 200, false)?;
    let with_grid = grid_world(&dir.join("full"), 1024, -4, 7, 200)?;
    let transfer = |dst: &World, shift: i32, output: &Path| {
        apply(
            dst,
            &selected(),
            Edit::Paste {
                structure_links: None,
                source: &source,
                offset: (0, 0),
                destination: None,
                overwrite: true,
                sections: Some(&Sections::parse("6", shift)?),
            },
            output,
        )
    };
    let out = dir.join("saved");
    transfer(&destination, -10, &out)?;
    let root = read(&out, "region", 0)?;
    let level = get(&root, "Level").unwrap();
    assert!(get(level, "Biomes").is_none() && get(level, "yPos").is_none());
    let rows = list(level, "PostProcessing");
    assert_eq!(rows.len(), 16);
    assert_eq!(rows[0], nbt!([100i16]));
    assert_eq!(rows[11], nbt!([200i16]));
    let reject = dir.join("invalid");
    for (dst, shift, reason) in [
        (&destination, 6, "would leave its legacy biome grid"),
        (&with_grid, 0, "incompatible legacy biome grids"),
    ] {
        let err = transfer(dst, shift, &reject).unwrap_err();
        assert!(format!("{err:#}").contains(reason), "{err:#}");
        assert!(!reject.exists());
    }
    Ok(())
}

#[test]
fn sparse_shifted_grids_keep_their_origin_or_abort_staging() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    // Both populated sections fit inside the usual 0..16 range, but their
    // biome rows are relative to different physical heights.
    let src = grid_world(&tmp.path().join("src"), 1024, -4, 6, 10000)?;
    let dst = grid_world(&tmp.path().join("dst"), 1024, 4, 10, 20000)?;
    let before = fs::read(dst.root.join("region/r.0.0.mca"))?;
    let range = Sections::parse("6", 0)?;
    let clear = Changes::parse("DeleteSections=10", false)?;
    let out = tmp.path().join("output");
    for (edit, reason) in [
        (
            Edit::Paste {
                structure_links: None,
                source: &src,
                offset: (0, 0),
                destination: None,
                overwrite: true,
                sections: Some(&range),
            },
            "different dimension minimum heights",
        ),
        (Edit::Change(&clear), "remove the last surface"),
    ] {
        let error = apply(&dst, &selected(), edit, &out).unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert!(!out.exists());
        assert_eq!(before, fs::read(dst.root.join("region/r.0.0.mca"))?);
    }
    Ok(())
}

#[test]
fn legacy_grid_conflicts_and_out_of_height_shifts_abort_staging() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = grid_world(&tmp.path().join("src"), 1024, 0, 0, 10000)?;
    let dst = grid_world(&tmp.path().join("dst"), 1024, 0, 2, 20000)?;
    let before = fs::read(dst.root.join("region/r.0.0.mca"))?;
    for (size, dy) in [(1024, -1), (1024, 16), (256, 0), (1000, 0)] {
        let other = grid_world(
            &tmp.path().join(format!("test-{size}-{dy}")),
            size,
            0,
            0,
            10000,
        )?;
        let range = Sections::parse("0", dy)?;
        let out = tmp.path().join("output");
        assert!(
            apply(
                &dst,
                &selected(),
                Edit::Paste {
                    structure_links: None,
                    source: &other,
                    offset: (0, 0),
                    destination: None,
                    overwrite: true,
                    sections: Some(&range)
                },
                &out
            )
            .is_err()
        );
        assert!(!out.exists());
    }
    let clear = Changes::parse("DeleteSections=0", false)?;
    let out = tmp.path().join("cleared");
    apply(&src, &selected(), Edit::Change(&clear), &out)?;
    let input = read(&src.root, "region", 0)?;
    let copy = read(&out, "region", 0)?;
    assert_eq!(
        get(get(&input, "Level").unwrap(), "Biomes"),
        get(get(&copy, "Level").unwrap(), "Biomes")
    );
    assert_eq!(before, fs::read(dst.root.join("region/r.0.0.mca"))?);
    Ok(())
}
