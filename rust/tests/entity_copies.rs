use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    operations::{Edit, apply},
    query::get,
    region::{Reader, Writer, encode},
    sections::Sections,
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn put(base: &Path, layer: &str, x: i32, payload: Value) -> Result<()> {
    let (pos, slot) = Region::at(x, 0);
    let dir = base.join(layer);
    fs::create_dir_all(&dir)?;
    let mut w = Writer::create(&dir.join(pos.name()))?;
    w.push(slot, 91, &encode(&fastnbt::to_bytes(&payload)?)?)?;
    w.finish()
}
fn actors(base: &Path, x: i32) -> Result<Vec<Value>> {
    let (pos, slot) = Region::at(x, 0);
    let mut r = Reader::open(&base.join("entities"), pos)?;
    let mut bytes = vec![];
    r.decode(slot, &mut vec![], &mut bytes)?;
    let doc = fastnbt::from_bytes(&bytes)?;
    assert_eq!(get(&doc, "Position"), Some(&nbt!([I;x,0])));
    Ok(list(&doc, "Entities").to_vec())
}
fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    let Some(Value::List(v)) = get(value, key) else {
        panic!("missing {key}")
    };
    v
}
fn key(v: &Value) -> &Value {
    get(v, "UUID").unwrap()
}

fn linked(base: &Path) -> Result<(World, Selection)> {
    let mut selection = Selection::default();
    let left = nbt!([I;-1,2,3,4]);
    let right = nbt!([I;55,-6,77,8]);
    let passenger = nbt!({"id":"minecraft:sheep","UUID":[I;9,10,11,12],
        "Pos":[0.5,49.0,2.5],"leash":right.clone()});
    let vehicle = nbt!({"id":"minecraft:boat","Pos":[0.5,5.25,2.5],"UUID":left.clone(),
        "Passengers":[passenger],"mod:custom":{"UUID":right.clone()}});
    let remote = nbt!({"id":"minecraft:horse","Pos":[512.5,9.0,2.5],"UUID":right,
        "Leash":{"UUID":left},"Owner":[I;13,14,15,16]});
    for (x, mob) in [(0, vehicle), (32, remote)] {
        selection.set(x, 0, true);
        put(
            base,
            "region",
            x,
            nbt!({"DataVersion":4242,"xPos":x,"zPos":0}),
        )?;
        put(
            base,
            "entities",
            x,
            nbt!({"DataVersion":4242,"Position":[I;x,0],"Entities":[mob]}),
        )?;
    }
    Ok((World::open(base)?, selection))
}

fn paste<'a>(source: &'a World, x: i32) -> Edit<'a> {
    Edit::Paste {
        structure_links: false,
        source,
        offset: (x, 0),
        destination: None,
        sections: None,
        overwrite: true,
    }
}

#[test]
fn references_follow_copied_entities_across_region_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("src");
    let (world, selection) = linked(&base)?;
    let left = &actors(&base, 0)?[0];
    let right = &actors(&base, 32)?[0];
    let out = temp.path().join("out");
    // Clipboard reloads the source separately from the destination.
    apply(&world, &selection, paste(&World::open(&base)?, -64), &out)?;
    let a = &actors(&out, -64)?[0];
    let b = &actors(&out, -32)?[0];
    let p = &list(a, "Passengers")[0];
    assert_ne!(key(a), key(left));
    assert_ne!(key(b), key(right));
    assert_ne!(key(p), key(&list(left, "Passengers")[0]));
    assert_ne!(key(a), key(b));
    assert_eq!(get(p, "leash"), Some(key(b)));
    assert_eq!(key(get(b, "Leash").unwrap()), key(a));
    assert_eq!(get(b, "Owner"), get(right, "Owner"));
    assert_eq!(get(a, "mod:custom"), get(left, "mod:custom"));
    assert_eq!(&actors(&out, 0)?[0], left);
    assert_eq!(&actors(&out, 32)?[0], right);
    assert_eq!(&actors(&base, 0)?[0], left);
    assert_eq!(&actors(&base, 32)?[0], right);
    Ok(())
}

#[test]
fn anger_links_follow_only_copied_targets_across_regions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let base = temp.path().join("destination");
    let target = nbt!([I;55,-6,77,8]);
    let mut selection = Selection::default();
    for x in [0, 32] {
        selection.set(x, 0, true);
        put(&src, "region", x, nbt!({"xPos":x,"zPos":0}))?;
    }
    put(
        &src,
        "entities",
        32,
        nbt!({"Position":[I;32,0],"Entities":[
            {"id":"minecraft:horse","Pos":[512.5,60.,1.],"UUID":target.clone()}
        ]}),
    )?;
    let suspects = |id: &Value| nbt!({"suspects":[{"uuid":id.clone(),"anger":75},{"uuid":[I;0,3,0,4],"anger":50}]});
    let brain = |id: &Value| {
        nbt!({"memories":{
            "minecraft:angry_at":{"value":id.clone(),"ttl":55i64},
            "minecraft:liked_player":{"value":[I;0,3,0,4]},
            "mod:angry_at":{"value":target.clone()}
        }})
    };
    let group = nbt!({"DataVersion":5023,"Position":[I;0,0],"Entities":[
        {"id":"minecraft:warden","Pos":[1.,60.,1.],"anger":suspects(&target),
         "Passengers":[{"id":"minecraft:piglin","Pos":[1.,62.,1.],"Brain":brain(&target)}]},
        {"id":"mod:warden","Pos":[1.,60.,2.],"anger":suspects(&target)}
    ]});
    put(&src, "entities", 0, group.clone())?;
    let source = World::open(&src)?;
    put(&base, "region", 64, nbt!({"xPos":64,"zPos":0}))?;
    let world = World::open(&base)?;
    for (offset, include) in [(-64, true), (0, true), (0, false)] {
        selection.set(32, 0, include);
        let out = temp.path().join(format!("out{offset}-{include}"));
        apply(&world, &selection, paste(&source, offset), &out)?;
        let expected = if include {
            let copy = key(&actors(&out, offset + 32)?[0]).clone();
            assert_ne!(copy, target);
            copy
        } else {
            target.clone()
        };
        let mobs = actors(&out, offset)?;
        let rider = &list(&mobs[0], "Passengers")[0];
        assert_eq!(get(rider, "Brain"), Some(&brain(&expected)));
        assert_eq!(get(&mobs[0], "anger"), Some(&suspects(&expected)));
        assert_eq!(get(&mobs[1], "anger"), Some(&suspects(&target)));
    }
    assert_eq!(actors(&src, 0)?, list(&group, "Entities"));
    assert_eq!(key(&actors(&src, 32)?[0]), &target);
    Ok(())
}

#[test]
fn overlapping_paste_remaps_only_the_surviving_duplicate_and_swap_keeps_ids() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("src");
    let (world, selection) = linked(&base)?;
    let left = &actors(&base, 0)?[0];
    let right = &actors(&base, 32)?[0];
    let out = temp.path().join("overlap");
    apply(&world, &selection, paste(&world, -32), &out)?;
    let moved = &actors(&out, -32)?[0];
    let copy = &actors(&out, 0)?[0];
    assert_eq!(key(moved), key(left));
    assert_ne!(key(copy), key(right));
    assert_eq!(get(&list(moved, "Passengers")[0], "leash"), Some(key(copy)));
    assert_eq!(key(get(copy, "Leash").unwrap()), key(left));
    assert_eq!(key(&actors(&out, 32)?[0]), key(right));
    let swap = temp.path().join("swap");
    apply(&world, &selection, Edit::Swap, &swap)?;
    assert_eq!(key(&actors(&swap, 32)?[0]), key(left));
    assert_eq!(key(&actors(&swap, 0)?[0]), key(right));
    Ok(())
}

#[test]
fn vertical_paste_indexes_only_the_selected_vehicle_and_its_passengers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("src");
    let (world, _) = linked(&base)?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    let out = temp.path().join("out");
    let slice = Sections::parse("0", 1)?;
    apply(
        &world,
        &selection,
        Edit::Paste {
            structure_links: false,
            source: &world,
            offset: (0, 0),
            destination: None,
            sections: Some(&slice),
            overwrite: true,
        },
        &out,
    )?;
    let copied = actors(&out, 0)?;
    assert_eq!(copied.len(), 2);
    assert_ne!(key(&copied[0]), key(&copied[1]));
    let original = &list(&copied[0], "Passengers")[0];
    let child = &list(&copied[1], "Passengers")[0];
    assert_ne!(key(original), key(child));
    assert_eq!(get(child, "leash"), get(original, "leash"));
    assert_eq!(get(child, "Pos"), Some(&nbt!([0.5, 65.0, 2.5])));
    assert_eq!(actors(&base, 0)?.len(), 1);
    Ok(())
}

#[test]
fn legacy_uuid_halves_and_leash_references_preserve_long_tags() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("base");
    let out = temp.path().join("out");
    let a = nbt!({"UUIDMost":-1i64,"UUIDLeast":2i64,"Pos":[2.0,5.0,1.0]});
    let b = nbt!({"UUIDMost":-3i64,"UUIDLeast":4i64,"Pos":[3.0,7.0,1.0],
        "Leash":{"UUIDMost":-1i64,"UUIDLeast":2i64}});
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":0,"zPos":0,"Entities":[a,b]}});
    put(&path, "region", 0, old)?;
    let world = World::open(&path)?;
    let mut one = Selection::default();
    one.set(0, 0, true);
    apply(&world, &one, paste(&world, 1), &out)?;
    let mut reader = Reader::open(&out.join("region"), Region(0, 0))?;
    let mut payload = vec![];
    reader.decode(1, &mut vec![], &mut payload)?;
    let root = fastnbt::from_bytes(&payload)?;
    let pair = list(get(&root, "Level").unwrap(), "Entities");
    for field in ["UUIDMost", "UUIDLeast"] {
        let value = get(&pair[0], field).unwrap();
        assert!(matches!(value, Value::Long(_)));
        assert_eq!(Some(value), get(get(&pair[1], "Leash").unwrap(), field));
    }
    assert_ne!(get(&pair[0], "UUIDMost"), Some(&nbt!(-1i64)));
    Ok(())
}

#[test]
fn reject_ambiguous_ids_before_publication() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("base");
    let out = temp.path().join("out");
    let entity = nbt!({"UUID":[I;1,2,3,4],"Pos":[2.0,5.0,1.0]});
    put(&path, "region", 0, nbt!({"xPos":0,"zPos":0}))?;
    put(
        &path,
        "entities",
        0,
        nbt!({"Position":[I;0,0],"Entities":[entity.clone(),entity]}),
    )?;
    let world = World::open(&path)?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    let error = apply(&world, &selection, paste(&world, 1), &out).unwrap_err();
    assert!(format!("{error:#}").contains("duplicate entity UUID"));
    assert!(!out.exists());
    assert_eq!(actors(&path, 0)?.len(), 2);
    Ok(())
}

#[test]
fn copy_into_another_dimension_at_the_same_coordinates() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("src");
    let nether = base.join("DIM-1");
    fs::create_dir_all(nether.join("region"))?;
    let (world, selection) = linked(&base)?;
    let dst = World::open_dimension(&base, Some("the_nether"))?;
    let out = temp.path().join("new-save");
    apply(&dst, &selection, paste(&world, 0), &out)?;
    let imported = out.join("DIM-1");
    let left = &actors(&imported, 0)?[0];
    let right = &actors(&imported, 32)?[0];
    assert_ne!(key(left), key(&actors(&base, 0)?[0]));
    assert_ne!(key(right), key(&actors(&base, 32)?[0]));
    assert_eq!(key(get(right, "Leash").unwrap()), key(left));
    assert_eq!(get(&list(left, "Passengers")[0], "leash"), Some(key(right)));
    assert_eq!(actors(&out, 0)?, actors(&base, 0)?);
    assert_eq!(actors(&out, 32)?, actors(&base, 32)?);
    Ok(())
}

#[test]
fn importing_from_a_clone_remaps_the_copy_graph_but_preserves_unmoved_terrain() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (world, selection) = linked(&temp.path().join("base"))?;
    let (snapshot, _) = linked(&temp.path().join("snapshot"))?;
    let before = actors(&snapshot.base, 0)?;
    let right = actors(&snapshot.base, 32)?;
    for offset in [0, -64] {
        let out = temp.path().join(format!("out{offset}"));
        apply(&world, &selection, paste(&snapshot, offset), &out)?;
        let a = &actors(&out, offset)?[0];
        let b = &actors(&out, offset + 32)?[0];
        let child = &list(a, "Passengers")[0];
        assert_ne!(key(a), key(&before[0]));
        assert_ne!(key(b), key(&right[0]));
        assert_ne!(key(child), key(&list(&before[0], "Passengers")[0]));
        assert_eq!(get(child, "leash"), Some(key(b)));
        assert_eq!(key(get(b, "Leash").unwrap()), key(a));
        assert_eq!(get(b, "Owner"), get(&right[0], "Owner"));
        assert_eq!(get(a, "mod:custom"), get(&before[0], "mod:custom"));
        if offset == 0 {
            for file in ["region/r.0.0.mca", "region/r.1.0.mca"] {
                assert_eq!(
                    fs::read(out.join(file))?,
                    fs::read(snapshot.base.join(file))?
                );
            }
        } else {
            assert_eq!(actors(&out, 0)?, before);
            assert_eq!(actors(&out, 32)?, right);
        }
    }
    assert_eq!(actors(&world.base, 0)?, before);
    assert_eq!(actors(&snapshot.base, 0)?, before);
    Ok(())
}

#[test]
fn zero_offset_legacy_import_changes_only_entity_links() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let base = temp.path().join("destination");
    let a = nbt!({"UUIDMost":-1i64,"UUIDLeast":2i64,"Pos":[2.0,5.0,1.0]});
    let b = nbt!({"Pos":[3.0,7.0,1.0],"Leash":{"UUIDMost":-1i64,"UUIDLeast":2i64}});
    let old = nbt!({"DataVersion":1343,"Level":{"xPos":0,"zPos":0,"Entities":[a],"extra":{"UUIDMost":-1i64,"UUIDLeast":2i64}}});
    let other = nbt!({"DataVersion":1343,"Level":{"xPos":32,"zPos":0,"Entities":[b]}});
    put(&src, "region", 0, old.clone())?;
    put(&src, "region", 32, other.clone())?;
    put(&base, "region", 64, nbt!({"xPos":64,"zPos":0}))?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    selection.set(32, 0, true);
    let out = temp.path().join("out");
    apply(
        &World::open(&base)?,
        &selection,
        paste(&World::open(&src)?, 0),
        &out,
    )?;
    let read = |r| -> Result<Value> {
        let mut reader = Reader::open(&out.join("region"), Region(r, 0))?;
        let mut data = vec![];
        reader.decode(0, &mut vec![], &mut data)?;
        Ok(fastnbt::from_bytes(&data)?)
    };
    let origin = read(0)?;
    let dest = read(1)?;
    let level = get(&origin, "Level").unwrap();
    let mob = &list(level, "Entities")[0];
    let linked = get(&list(get(&dest, "Level").unwrap(), "Entities")[0], "Leash").unwrap();
    for key in ["UUIDMost", "UUIDLeast"] {
        assert_eq!(get(mob, key), get(linked, key));
    }
    let old_level = get(&old, "Level").unwrap();
    assert_ne!(
        get(mob, "UUIDMost"),
        get(&list(old_level, "Entities")[0], "UUIDMost")
    );
    assert_eq!(get(level, "extra"), get(old_level, "extra"));
    Ok(())
}

fn listener(x: f64, actor: &Value) -> Value {
    let event = nbt!({"game_event":"minecraft:step","distance":4f32,
        "pos":[x,68.5,7.25],"source":actor.clone(),"projectile_owner":[I;5,6,7,8]});
    nbt!({"event":event.clone(),"event_delay":3,
          "selector":{"event":event,"tick":42i64}})
}

fn sensor_blocks(dx: i32, actor: &Value) -> Value {
    let x = f64::from(dx) + 3.5;
    let trial = nbt!({"entity":{"id":"minecraft:zombie","Pos":[x,64.,6.]}});
    nbt!([
        {"id":"minecraft:sculk_sensor","x":dx+2,"y":68,"z":4,"listener":listener(x, actor)},
        {"id":"minecraft:calibrated_sculk_sensor","x":dx+3,"y":68,"z":4,"listener":listener(x, actor)},
        {"id":"minecraft:sculk_shrieker","x":dx+4,"y":68,"z":4,"listener":listener(x, actor)},
        {"id":"minecraft:trial_spawner","x":dx+5,"y":68,"z":4,
            "spawn_data":trial.clone(),"current_mobs":[actor.clone(),[I;5,6,7,8]],
            "registered_players":[[I;9,10,11,12]],
            "normal_config":{"spawn_potentials":[{"weight":1,"data":trial}]},
            "ominous_config":"minecraft:trial_chamber/ominous"},
        {"id":"mod:sculk_sensor","x":dx+6,"y":68,"z":4,
            "listener":listener(3.5,&nbt!([I;1,2,3,4]))}
    ])
}

#[test]
fn pasted_vibrations_and_trial_spawners_follow_the_copied_mob() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("dst");
    let src = temp.path().join("src");
    let old = nbt!([I;1,2,3,4]);
    let terrain =
        nbt!({"DataVersion":5023,"xPos":0,"zPos":0,"block_entities":sensor_blocks(0,&old)});
    let entities = nbt!({"DataVersion":5023,"Position":[I;0,0],"Entities":[
        {"id":"minecraft:armor_stand","Pos":[1.,64.,2.],"UUID":old.clone(),
         "current_explosion_impact_pos":[3.5,66.25,3.125]},
        {"id":"minecraft:warden","Pos":[1.,66.,3.],"listener":listener(3.5,&old)},
        {"id":"minecraft:allay","Pos":[1.,66.,4.],"listener":listener(3.5,&old)},
        {"id":"mod:warden","Pos":[1.,66.,5.],"listener":listener(3.5,&old)}
    ]});
    put(&base, "region", 0, nbt!({"xPos":0,"zPos":0}))?;
    put(&src, "region", 0, terrain.clone())?;
    put(&src, "entities", 0, entities.clone())?;
    let world = World::open(&base)?;
    let source = World::open(&src)?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    for offset in [-32, 0] {
        let out = temp.path().join(format!("out{offset}"));
        apply(&world, &selection, paste(&source, offset), &out)?;
        let mobs = actors(&out, offset)?;
        let copy = key(&mobs[0]);
        assert_ne!(copy, &old);
        let dx = offset * 16;
        let x = f64::from(dx) + 3.5;
        assert_eq!(
            get(&mobs[0], "current_explosion_impact_pos"),
            Some(&nbt!([x, 66.25, 3.125]))
        );
        for mob in &mobs[1..3] {
            assert_eq!(get(mob, "listener"), Some(&listener(x, copy)));
        }
        assert_eq!(get(&mobs[3], "listener"), Some(&listener(3.5, &old)));
        let (r, i) = Region::at(offset, 0);
        let mut reader = Reader::open(&out.join("region"), r)?;
        let mut bytes = vec![];
        reader.decode(i, &mut vec![], &mut bytes)?;
        let chunk: Value = fastnbt::from_bytes(&bytes)?;
        assert_eq!(
            get(&chunk, "block_entities"),
            Some(&sensor_blocks(dx, copy))
        );
    }
    Ok(())
}

#[test]
fn spawner_only_chunk_links_across_regions_even_without_an_offset() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("base");
    let source = temp.path().join("source");
    let out = temp.path().join("out");
    let original = nbt!([I;1,2,3,4]);
    put(&base, "region", 64, nbt!({"xPos":64,"zPos":0}))?;
    put(&source, "region", 0, nbt!({"xPos":0,"zPos":0}))?;
    put(
        &source,
        "entities",
        0,
        nbt!({"Position":[I;0,0],"Entities":[
            {"id":"minecraft:breeze","UUID":original.clone(),"Pos":[1.,70.,2.]}
        ]}),
    )?;
    let spawners = |mob: &Value| {
        nbt!({"xPos":32,"zPos":0,"block_entities":[
            {"id":"minecraft:trial_spawner","x":512,"y":70,"z":3,"current_mobs":[mob.clone()]},
            {"id":"mod:trial_spawner","x":513,"y":70,"z":3,"current_mobs":[original.clone()]}
        ]})
    };
    put(&source, "region", 32, spawners(&original))?;
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    selection.set(32, 0, true);
    apply(
        &World::open(&base)?,
        &selection,
        paste(&World::open(&source)?, 0),
        &out,
    )?;
    let copy = &actors(&out, 0)?[0];
    assert_ne!(key(copy), &original);
    let mut reader = Reader::open(&out.join("region"), Region(1, 0))?;
    let mut bytes = vec![];
    reader.decode(0, &mut vec![], &mut bytes)?;
    assert_eq!(fastnbt::from_bytes::<Value>(&bytes)?, spawners(key(copy)));
    Ok(())
}
