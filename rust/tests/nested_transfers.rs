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

fn write(path: &Path, layer: &str, value: Value) -> Result<()> {
    write_at(path, layer, (0, 0), value)
}

fn write_at(path: &Path, layer: &str, (x, z): (i32, i32), value: Value) -> Result<()> {
    let dir = path.join(layer);
    fs::create_dir_all(&dir)?;
    let (region, slot) = Region::at(x, z);
    let mut writer = Writer::create(&dir.join(region.name()))?;
    writer.push(slot, 998, &encode(&fastnbt::to_bytes(&value)?)?)?;
    writer.finish()
}

fn read(path: &Path, layer: &str, x: i32, z: i32) -> Result<Value> {
    let (r, i) = Region::at(x, z);
    let mut reader = Reader::open(&path.join(layer), r)?;
    assert_eq!(reader.slots[i].timestamp, 998);
    let mut out = vec![];
    reader.decode(i, &mut vec![], &mut out)?;
    Ok(fastnbt::from_bytes(&out)?)
}

fn stack(x: i32, y: i32, z: i32, dim: &str) -> Value {
    let compass = nbt!({"id":"minecraft:compass","count":1,"components":{
        "minecraft:lodestone_tracker":{"target":{"dimension":dim,"pos":[I;x,y,z]},"tracked":1i8},
        "minecraft:custom_data":{"pos":[I;3,10,8]}
    }});
    let remote = nbt!({"id":"minecraft:compass","components":{
        "minecraft:lodestone_tracker":{"target":{"dimension":"minecraft:the_end","pos":[I;3,10,8]}}
    }});
    let bundle =
        nbt!({"id":"minecraft:bundle","components":{"minecraft:bundle_contents":[compass,remote]}});
    nbt!({"id":"minecraft:shulker_box","components":{"minecraft:container":[{"slot":5,"item":bundle}]}})
}

fn mob(x: i32, y: i32, z: i32, dim: &str) -> Value {
    let pos = nbt!([x as f64 + 0.5, y as f64, z as f64 + 0.5]);
    let here = nbt!({"pos":[I;x,y,z],"dimension":dim});
    let elsewhere = nbt!({"pos":[I;3,10,8],"dimension":"minecraft:the_end"});
    let brains = nbt!({"memories":{
        "minecraft:sniffer_explored_positions":{"value":[here.clone(),elsewhere.clone()]},
        "minecraft:visited_block_positions":{"value":[here.clone(),elsewhere.clone()]},
        "minecraft:unreachable_transport_block_positions":{"value":[elsewhere,here.clone()],"ttl":38i64},
        "minecraft:breeze_jump_target":{"value":[I;x,y,z],"ttl":55i64},
        "mod:breeze_jump_target":{"value":[I;3,10,8]},
        "minecraft:job_site":{"value":here.clone()},
        "minecraft:home":here,
        "mod:history":{"value":{"pos":[I;3,10,8]}}
    }});
    let passenger = nbt!({"id":"minecraft:sniffer","Pos":pos.clone(),"Brain":brains,
                          "leash":[I;1,2,3,4],"equipment":{"mainhand":stack(x,y,z,dim)}});
    let offers = nbt!({"Recipes":[{"buy":stack(x,y,z,dim),"buyB":stack(x,y,z,dim),
        "sell":stack(x,y,z,dim),"uses":2}]});
    let sleeper = nbt!({"id":"minecraft:villager","Pos":pos.clone(),"Offers":offers,
        "sleeping_pos":[I;x,y,z],"custom":{"sleeping_pos":[I;3,10,8]}});
    let phantom = nbt!({"id":"minecraft:phantom","Pos":pos.clone(),
        "anchor_pos":[I;x,y,z],"Passengers":[sleeper]});
    let warden = nbt!({"id":"minecraft:warden","Pos":pos.clone(),
        "listener":{"event":{"pos":pos.clone()}},"current_explosion_impact_pos":pos.clone()});
    nbt!({"id":"minecraft:pillager","Pos":pos,"Passengers":[passenger,phantom,warden],"leash":[I;x,y,z],
          "PatrolTarget":{"X":x,"Y":y,"Z":z},"Owner":[I;5,6,7,8]})
}

fn tiles(x: i32, y: i32, z: i32, dim: &str) -> Value {
    let bee = nbt!({"id":"minecraft:bee","HivePos":{"X":x,"Y":y,"Z":z},"flower_pos":[I;x,y,z]});
    let hive = nbt!({"id":"minecraft:beehive","x":x,"y":y,"z":z,"FlowerPos":[I;x,y,z],
        "bees":[{"entity_data":bee.clone(),"ticks_in_hive":123}],
        "Bees":[{"EntityData":bee}]});
    let spawn = mob(x, y, z, dim);
    let spawner = nbt!({"id":"minecraft:mob_spawner","x":x,"y":y,"z":z,
        "SpawnPotentials":[{"data":{"entity":spawn.clone()}},{"Entity":spawn.clone()}],
        "SpawnData":{"entity":spawn}});
    let nest = nbt!({"id":"minecraft:bee_nest","components":{
        "minecraft:block_entity_data":{"id":"minecraft:beehive","flower_pos":[I;x,y,z]},
        "minecraft:bees":[{"entity_data":{"id":"minecraft:bee","hive_pos":[I;x,y,z]}}]
    }});
    let chest = nbt!({"id":"minecraft:chest","x":x,"y":y,"z":z,"Items":[stack(x,y,z,dim),nest]});
    let structure = nbt!({"id":"minecraft:structure_block","x":x,"y":y,"z":z,
        "posX":3,"posY":10,"posZ":8,"metadata":"3 10 8"});
    let local = stack(x, y, z, dim);
    let fixed = stack(3, 10, 8, "minecraft:overworld");
    let vault = nbt!({"id":"minecraft:vault","x":x,"y":y,"z":z,
        "config":{"key_item":local.clone()},"shared_data":{"display_item":local.clone()},
        "server_data":{"items_to_eject":[local.clone(),local.clone()],"total_ejections_needed":2}});
    let custom = nbt!({"id":"mod:vault","x":x,"y":y,"z":z,
        "config":{"key_item":fixed.clone()},"shared_data":{"display_item":fixed.clone()},
        "server_data":{"items_to_eject":[fixed.clone()]}});
    let lectern = nbt!({"id":"minecraft:lectern","x":x,"y":y,"z":z,"Book":local.clone()});
    let jukebox = nbt!({"id":"minecraft:jukebox","x":x,"y":y,"z":z,"RecordItem":local});
    let old = nbt!({"id":"minecraft:chest","x":x,"y":y,"z":z,"Items":[
        snapshot_compass(x,y,z,dim),snapshot_compass(3,10,8,"minecraft:the_end"),
        {"id":"mod:compass","components":{"minecraft:lodestone_target":{"pos":[I;3,10,8]}}},
        {"id":"minecraft:compass","components":{"minecraft:lodestone_tracker":{"tracked":0i8}}}
    ]});
    nbt!([
        hive, spawner, chest, structure, vault, custom, lectern, jukebox, old
    ])
}

fn one() -> Selection {
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    selection
}

#[test]
fn move_known_positions_once_across_regions_heights_and_dimensions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("base");
    let src = temp.path().join("source");
    let out = temp.path().join("out");
    let origin = "minecraft:overworld";
    let destination = "minecraft:the_nether";
    let source_tiles = tiles(3, 10, 8, origin);
    let source_entities =
        nbt!({"DataVersion":4440,"Position":[I;0,0],"Entities":[mob(3,10,8,origin)]});
    write(
        &src,
        "region",
        nbt!({"DataVersion":4440,"xPos":0,"zPos":0,"yPos":-4,
        "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}],
        "block_entities":source_tiles.clone()}),
    )?;
    write(&src, "entities", source_entities.clone())?;
    fs::create_dir_all(base.join("DIM-1/region"))?;
    let world = World::open_dimension(&base, Some(destination))?;
    let source = World::open(&src)?;
    apply(
        &world,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &source,
            overwrite: false,
            offset: (-33, 32),
            destination: None,
            sections: Some(&Sections::parse(":", 1)?),
        },
        &out,
    )?;
    let nether = out.join("DIM-1");
    let terrain = read(&nether, "region", -33, 32)?;
    let entities = read(&nether, "entities", -33, 32)?;
    assert_eq!(
        get(&terrain, "block_entities"),
        Some(&tiles(-525, 26, 520, destination))
    );
    assert_eq!(
        entities,
        nbt!({"DataVersion":4440,"Position":[I;-33,32],
        "Entities":[mob(-525,26,520,destination)]})
    );
    assert_eq!(read(&src, "entities", 0, 0)?, source_entities);
    assert_eq!(
        get(&read(&src, "region", 0, 0)?, "block_entities"),
        Some(&source_tiles)
    );
    assert_eq!(World::open(&base)?.count, 0);
    Ok(())
}

#[test]
fn legacy_spawner_templates_inherit_their_entity_type_without_writing_it() -> Result<()> {
    let payload = |x: i32, z: i32| {
        let body = nbt!([x as f64 + 0.5, 70., z as f64 + 0.5]);
        let painting = nbt!({"Pos":body.clone(),"TileX":x,"TileY":70,"TileZ":z,
            "Motive":"Kebab","Direction":2i8});
        let potentials = nbt!([
            {"Type":"Painting","Weight":2,"Properties":painting.clone()},
            {"Type":"mod:Painting","Weight":5,"Properties":{"Pos":body.clone(),"TileX":7,"TileZ":9}},
            {"Type":"Pig","Weight":3,"Properties":{"Pos":body.clone(),"TileX":7,"TileZ":9,
                "Riding":{"id":"ItemFrame","TileX":x,"TileY":70,"TileZ":z}}},
            {"Type":"Zombie","Weight":4},
            {"Properties":{"Pos":[7.5,70.,9.5]}}
        ]);
        nbt!({"Level":{"xPos":x>>4,"zPos":z>>4,
            "TileEntities":[
                {"id":"MobSpawner","x":x,"y":70,"z":z,"EntityId":"Painting",
                "SpawnData":painting.clone(),"SpawnPotentials":potentials.clone()},
                {"id":"mod:MobSpawner","x":x,"y":70,"z":z,"EntityId":"Painting",
                "SpawnData":{"Pos":[7.5,70.,9.5],"TileX":7,"TileZ":9}}
            ],
            "Entities":[{"id":"MinecartSpawner","Pos":body,"EntityId":"Painting",
                "SpawnData":painting,"SpawnPotentials":potentials}]
        }})
    };
    let input = fastnbt::to_bytes(&payload(7, 9))?;
    let output = mca_selector::relocate::translate(&input, "region", (0, 0), (2, -3))?;
    assert_eq!(fastnbt::from_bytes::<Value>(&output)?, payload(39, -39));
    Ok(())
}

#[test]
fn legacy_containers_and_projectile_targets_keep_types() -> Result<()> {
    let payload = |x: i32, z: i32| {
        let compass = nbt!({"id":"minecraft:compass","tag":{"LodestonePos":{"X":x,"Y":10,"Z":z}}});
        let crossbow =
            nbt!({"id":"minecraft:crossbow","tag":{"ChargedProjectiles":[compass.clone()]}});
        let container = nbt!({"id":"minecraft:shulker_box","tag":{"BlockEntityTag":{"Items":[compass,crossbow]}}});
        let bullet = nbt!({"id":"minecraft:shulker_bullet","Owner":{"X":x,"Y":10,"Z":z,"M":9i64,"L":2i64},
            "Target":[I;1,2,3,4],"Motion":[1.0,2.0,3.0]});
        let falling = nbt!({"id":"minecraft:falling_block","TileEntityData":{
            "id":"minecraft:end_gateway","x":x,"y":10,"z":z,"ExitPortal":{"X":x,"Y":10,"Z":z}}});
        nbt!({"DataVersion":2567,"Level":{"xPos":x>>4,"zPos":z>>4,
              "Entities":[{"id":"minecraft:item","Item":container},bullet,falling]}})
    };
    let input = fastnbt::to_bytes(&payload(3, 8))?;
    let output = mca_selector::relocate::translate(&input, "region", (0, 0), (1, -1))?;
    assert_eq!(fastnbt::from_bytes::<Value>(&output)?, payload(19, -8));
    Ok(())
}

#[test]
fn overflow_in_a_nested_target_rolls_back_the_whole_paste() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("src");
    let out = temp.path().join("out");
    let terrain = nbt!({"DataVersion":4440,"xPos":0,"zPos":0});
    write(&path, "region", terrain.clone())?;
    let data = nbt!({"DataVersion":4440,"Position":[I;0,0],"Entities":[{
        "id":"minecraft:item","Item":stack(i32::MAX,10,8,"minecraft:overworld")
    }]});
    write(&path, "entities", data.clone())?;
    let world = World::open(&path)?;
    let error = apply(
        &world,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &world,
            overwrite: false,
            offset: (1, 0),
            destination: None,
            sections: None,
        },
        &out,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("coordinate overflow"),
        "{error:#}"
    );
    assert!(!out.exists());
    assert_eq!(read(&path, "region", 0, 0)?, terrain);
    assert_eq!(read(&path, "entities", 0, 0)?, data);
    Ok(())
}

#[test]
fn short_registry_names_follow_their_targets_without_renaming_keys() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let base = temp.path().join("destination");
    let entities = |cx: i32, cz: i32, to: Option<&str>| {
        let (x, z) = (cx * 16 + 3, cz * 16 + 8);
        let target =
            |original: &'static str| nbt!({"pos":[I;x,74,z],"dimension":to.unwrap_or(original)});
        let other = nbt!({"pos":[I;3,74,8],"dimension":"mod:overworld"});
        let outside = nbt!({"pos":[I;3,74,8],"dimension":"overworld"});
        nbt!({"DataVersion":5141,"Position":[I;cx,cz],"Entities":[{
            "id":"minecraft:villager","Pos":[x as f64,74.,z as f64],
            "Brain":{"memories":{
                "home":{"value":target("minecraft:overworld"),"ttl":55i64},
                ":meeting_point":{"value":target("overworld")},
                "minecraft:job_site":{"value":target(":overworld")},
                "secondary_job_site":{"value":[target("overworld"),other.clone()]},
                "potential_job_site":{"value":other},
                "mod:home":{"value":outside.clone()}
            }},
            "Inventory":[{"id":"bundle","components":{
                "bundle_contents":[{"id":":compass","components":{
                    ":lodestone_tracker":{"target":target("overworld")},
                    "mod:lodestone_tracker":{"target":outside.clone()},
                    "custom_data":{"lodestone_tracker":{"target":outside.clone()}}
                }}],
                "mod:bundle_contents":[{"id":"compass","components":{"lodestone_tracker":{"target":outside}}}]
            }}]
        }]})
    };
    write(&src, "region", nbt!({"DataVersion":5141,"xPos":0,"zPos":0}))?;
    write(&src, "entities", entities(0, 0, None))?;
    let source = World::open(&src)?;
    fs::create_dir_all(base.join("region"))?;
    fs::create_dir_all(base.join("DIM-1/region"))?;
    for (folder, to) in [("", None), ("DIM-1", Some("minecraft:the_nether"))] {
        let out = temp.path().join(format!("copy{folder}"));
        let world = World::open_dimension(&base, to)?;
        apply(
            &world,
            &one(),
            Edit::Paste {
                structure_links: None,
                source: &source,
                overwrite: false,
                offset: (2, -3),
                destination: None,
                sections: None,
            },
            &out,
        )?;
        assert_eq!(
            read(&out.join(folder), "entities", 2, -3)?,
            entities(2, -3, to)
        );
    }
    assert_eq!(read(&src, "entities", 0, 0)?, entities(0, 0, None));
    Ok(())
}

#[test]
fn standalone_dimension_inputs_translate_only_matching_references() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("world");
    mca_selector::fixture::generate(&base, 1, false)?;
    let src = base.join("DIM-1");
    let dst = base.join("dimensions/test/sky/moon");
    let out = temp.path().join("copy");
    fs::create_dir_all(dst.join("region"))?;
    let from = "minecraft:the_nether";
    let to = "test:sky/moon";
    write(
        &src,
        "region",
        nbt!({"DataVersion":4440,"xPos":0,"zPos":0,
        "block_entities":tiles(3,10,8,from)}),
    )?;
    let old = fs::read(src.join("region/r.0.0.mca"))?;
    let input = World::open(&src.join("region"))?;
    apply(
        &World::open(&dst)?,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &input,
            overwrite: false,
            offset: (1, -1),
            destination: None,
            sections: None,
        },
        &out,
    )?;
    assert_eq!(fs::read(src.join("region/r.0.0.mca"))?, old);
    assert!(!out.join("level.dat").exists());
    let moved = read(&out, "region", 1, -1)?;
    assert_eq!(get(&moved, "block_entities"), Some(&tiles(19, 10, -8, to)));
    Ok(())
}

#[test]
fn mixed_layout_relocates_named_targets_using_registry_ids_in_both_directions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("world");
    let out = temp.path().join("copy");
    let from = "dimensions/minecraft/the_nether";
    let to = "dimensions/minecraft/overworld";
    for folder in [
        "region",
        "DIM-1/region",
        "dimensions/minecraft/overworld/region",
    ] {
        fs::create_dir_all(base.join(folder))?;
    }
    write(
        &base.join(from),
        "region",
        nbt!({
            "DataVersion":4440,"xPos":0,"zPos":0,
            "block_entities":tiles(3,10,8,"minecraft:the_nether")
        }),
    )?;
    apply(
        &World::open_dimension(&base, Some(to))?,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &World::open_dimension(&base, Some(from))?,
            overwrite: false,
            offset: (1, -1),
            destination: None,
            sections: None,
        },
        &out,
    )?;
    let moved = read(&out.join(to), "region", 1, -1)?;
    assert_eq!(
        get(&moved, "block_entities"),
        Some(&tiles(19, 10, -8, "minecraft:overworld"))
    );
    assert_eq!(World::open_dimension(&out, Some("overworld"))?.count, 0);
    assert_eq!(World::open_dimension(&out, Some("the_nether"))?.count, 0);
    Ok(())
}

#[test]
fn loose_terrain_keeps_dimension_qualified_lodestones_in_place() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("world");
    let chest = |x, z| {
        nbt!({
            "id":"minecraft:chest","x":x,"y":10,"z":z,
            "Items":[stack(3,10,8,"minecraft:overworld")]
        })
    };
    let chunk = nbt!({"DataVersion":4440,"xPos":0,"zPos":0,"block_entities":[chest(3,8)]});
    write(&base, "region", chunk.clone())?;
    let folder = temp.path().join("backup");
    write(&folder, "", chunk)?;
    let loose = World::open_terrain(&folder, &Default::default())?;
    let world = World::open(&base)?;
    for (name, source, target) in [("from", &loose, &world), ("into", &world, &loose)] {
        let out = temp.path().join(name);
        apply(
            target,
            &one(),
            Edit::Paste {
                structure_links: None,
                source,
                overwrite: false,
                offset: (1, -1),
                destination: None,
                sections: None,
            },
            &out,
        )?;
        let moved = read(&out, "region", 1, -1)?;
        assert_eq!(get(&moved, "block_entities"), Some(&nbt!([chest(19, -8)])));
    }
    Ok(())
}

#[test]
fn numeric_folders_never_become_modern_lodestone_registry_keys() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("world");
    let out = temp.path().join("copy");
    fs::create_dir_all(base.join("DIM7/region"))?;
    let chest = |x, z| {
        nbt!({
            "id":"minecraft:chest", "x":x, "y":10, "z":z,
            "Items":[stack(3,10,8,"minecraft:overworld")]
        })
    };
    let terrain = nbt!({"DataVersion":4440,"xPos":0,"zPos":0,
        "block_entities":[chest(3,8)]});
    write(&base, "region", terrain.clone())?;
    apply(
        &World::open_dimension(&base, Some("DIM7"))?,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &World::open(&base)?,
            overwrite: false,
            offset: (1, -1),
            destination: None,
            sections: None,
        },
        &out,
    )?;
    let moved = read(&out.join("DIM7"), "region", 1, -1)?;
    assert_eq!(get(&moved, "block_entities"), Some(&nbt!([chest(19, -8)])));
    assert_eq!(read(&out, "region", 0, 0)?, terrain);
    assert_eq!(read(&base, "region", 0, 0)?, terrain);
    Ok(())
}

#[test]
fn position_ownership_distinguishes_mod_names_and_unrelated_entities() -> Result<()> {
    let cases: &[(&[&str], &[&str], &[&str])] = &[
        (&["phantom"], &["A"], &["anchor_pos"]),
        (&["vex"], &["Bound"], &["bound_pos"]),
        (&["shulker", "Shulker"], &["AP"], &[]),
        (&["turtle"], &["HomePos", "TravelPos"], &["HomePos"]),
        (&["dolphin"], &["TreasurePos"], &["treasure_pos"]),
        (
            &["wandering_trader"],
            &[],
            &["WanderTarget", "wander_target"],
        ),
        (
            &["end_crystal", "EnderCrystal", "ender_crystal"],
            &[],
            &["BeamTarget", "beam_target"],
        ),
        (
            &["bee"],
            &[],
            &["HivePos", "hive_pos", "FlowerPos", "flower_pos"],
        ),
        (
            &[
                "evoker",
                "vindicator",
                "witch",
                "ravager",
                "illusioner",
                "pillager",
            ],
            &[],
            &["PatrolTarget", "patrol_target"],
        ),
        (
            &[
                "painting",
                "Painting",
                "item_frame",
                "ItemFrame",
                "glow_item_frame",
                "leash_knot",
                "LeashKnot",
                "cushion",
            ],
            &["Tile"],
            &["block_pos"],
        ),
    ];
    for &(names, triples, vectors) in cases {
        for name in names {
            for (namespace, move_fields) in [("", true), ("minecraft:", true), ("mod:", false)] {
                let id = format!("{namespace}{name}");
                let payload = |x: i32, z: i32| {
                    let mut fields = std::collections::HashMap::new();
                    let (tx, tz) = if move_fields { (x, z) } else { (7, 9) };
                    for prefix in triples {
                        for (axis, value) in [("X", tx), ("Y", 63), ("Z", tz)] {
                            fields.insert(format!("{prefix}{axis}"), Value::Int(value));
                        }
                    }
                    for key in vectors {
                        fields.insert((*key).into(), nbt!([I;tx,63,tz]));
                    }
                    fields.insert("id".into(), Value::String(id.clone()));
                    fields.insert("Pos".into(), nbt!([x as f64 + 0.5, 64.0, z as f64 + 0.25]));
                    fields.insert("sleeping_pos".into(), nbt!([I;x,63,z]));
                    fields.insert("leash".into(), nbt!([I;x,63,z]));
                    nbt!({"DataVersion":5141,"Position":[I;x>>4,z>>4],
                        "Entities":[{"id":"minecraft:boat","Passengers":[Value::Compound(fields)]}]})
                };
                let input = fastnbt::to_bytes(&payload(7, 9))?;
                let output =
                    mca_selector::relocate::translate(&input, "entities", (0, 0), (2, -3))?;
                assert_eq!(
                    fastnbt::from_bytes::<Value>(&output)?,
                    payload(39, -39),
                    "{id}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn position_ownership_keeps_custom_portal_data_in_legacy_chunks() -> Result<()> {
    let payload = |x: i32, z: i32| {
        nbt!({"DataVersion":1343,"Level":{"xPos":x>>4,"zPos":z>>4,
        "Entities":[{"id":"minecraft:cow","Pos":[x as f64,64.0,z as f64],
            "AX":1,"AZ":3,"BoundX":"custom","TileX":i32::MAX,"PatrolTarget":[I;3,4]}],
        "TileEntities":[
            {"id":"EndGateway","x":x,"y":64,"z":z,"ExitPortal":{"X":x,"Y":64,"Z":z}},
            {"id":"mod:end_gateway","x":x,"y":64,"z":z,"ExitPortal":{"X":7,"Y":64,"Z":9}},
            {"id":"minecraft:chest","x":x,"y":64,"z":z,"exit_portal":"custom"}
        ]}})
    };
    let input = fastnbt::to_bytes(&payload(7, 9))?;
    let output = mca_selector::relocate::translate(&input, "region", (0, 0), (2, -3))?;
    assert_eq!(fastnbt::from_bytes::<Value>(&output)?, payload(39, -39));
    Ok(())
}

#[test]
fn anchor_positions_are_specific_to_phantoms_and_reject_damaged_data() -> Result<()> {
    let payload = |x: i32, z: i32| {
        nbt!({"DataVersion":4325,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"phantom","anchor_pos":[I;x,83,z]},
            {"id":"minecraft:fox","sleeping_pos":[I;x,61,z],"anchor_pos":[I;7,83,9]},
            {"id":"example:phantom","anchor_pos":[I;7,83,9]}
        ]})
    };
    let translate = |doc: Value| -> Result<Value> {
        let input = fastnbt::to_bytes(&doc)?;
        let moved = mca_selector::relocate::translate(&input, "entities", (0, 0), (2, -3))?;
        Ok(fastnbt::from_bytes(&moved)?)
    };
    assert_eq!(translate(payload(7, 9))?, payload(39, -39));
    for entity in [
        nbt!({"id":"minecraft:phantom","anchor_pos":[I;1,2]}),
        nbt!({"id":"minecraft:villager","sleeping_pos":[I;i32::MAX,80,7]}),
    ] {
        let data = nbt!({"DataVersion":4325,"Position":[I;0,0],"Entities":[entity]});
        assert!(translate(data).is_err());
    }
    Ok(())
}

fn snapshot_compass(x: i32, y: i32, z: i32, dim: &str) -> Value {
    nbt!({"id":"minecraft:compass","count":1,"components":{
        "minecraft:lodestone_target":{"dimension":dim,"pos":[I;x,y,z],"tracked":0i8},
        "minecraft:custom_data":{"minecraft:lodestone_target":{"pos":[I;3,10,8]}}
    }})
}

fn linked_villager(owner: i32, home: (i32, i32), job: (i32, i32)) -> Value {
    let (x, z) = (home.0 * 16 + 15, home.1 * 16);
    let (jx, jz) = (job.0 * 16 + 15, job.1 * 16);
    let local = "minecraft:overworld";
    let work = nbt!({"dimension":local,"pos":[I;jx,75,jz]});
    let remote = nbt!({"dimension":"minecraft:the_end","pos":[I;-513,75,-16]});
    let fixed = nbt!({"dimension":local,"pos":[I;-1,75,-1]});
    let memories = nbt!({
        "minecraft:home":{"value":{"dimension":local,"pos":[I;x,75,z]}},
        "minecraft:job_site":{"value":work.clone()},
        "minecraft:meeting_point":{"value":fixed.clone()},
        "minecraft:potential_job_site":{"value":remote.clone()},
        "minecraft:secondary_job_site":{"value":[work,remote,fixed]}
    });
    let old = nbt!({"id":"minecraft:compass","tag":{
        "LodestonePos":{"X":jx,"Y":75,"Z":jz},"LodestoneDimension":local
    }});
    let list = nbt!({"id":"minecraft:compass","components":{
        "minecraft:lodestone_tracker":{"target":{"dimension":local,"pos":[jx,75,jz]}}
    }});
    nbt!({"DataVersion":3953,"Position":[I;home.0,home.1],"Entities":[{
        "id":"minecraft:villager","Pos":[x as f64,75.0,z as f64],"marker":owner,
        "Brain":{"memories":memories},"Inventory":[old,list,stack(jx,75,jz,local),
            snapshot_compass(x,75,z,local),snapshot_compass(-1,75,-1,local)]
    }]})
}

#[test]
fn swaps_follow_global_targets_in_both_chunks_and_preserve_outside_sites() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let origin = temp.path().join("source");
    let pair = [(-33, -1), (31, 33)];
    let mut selection = Selection::default();
    for (i, (x, z)) in pair.into_iter().enumerate() {
        selection.set(x, z, true);
        write_at(
            &origin,
            "region",
            (x, z),
            nbt!({"DataVersion":3953,"xPos":x,"zPos":z}),
        )?;
        let person = linked_villager(i as i32, (x, z), pair[1 - i]);
        write_at(&origin, "entities", (x, z), person)?;
    }
    let check = |path: &Path, swapped: bool| -> Result<()> {
        for (i, (x, z)) in pair.into_iter().enumerate() {
            let owner = if swapped { 1 - i } else { i };
            let expected = linked_villager(owner as i32, (x, z), pair[1 - i]);
            assert_eq!(read(path, "entities", x, z)?, expected);
        }
        Ok(())
    };
    // A second swap can hide a bad translation by applying its inverse.
    let moved = temp.path().join("moved");
    let back = temp.path().join("back");
    apply(&World::open(&origin)?, &selection, Edit::Swap, &moved)?;
    check(&moved, true)?;
    apply(&World::open(&moved)?, &selection, Edit::Swap, &back)?;
    check(&back, false)?;
    check(&origin, false)?;
    check(&moved, true)
}

fn linked_sites(body: (i32, i32), target: (i32, i32)) -> Value {
    let (x, z) = (body.0 * 16 + 9, body.1 * 16 + 4);
    let (tx, tz) = (target.0 * 16 + 15, target.1 * 16);
    let pos = nbt!([x as f64 + 0.5, 74.0, z as f64 + 0.5]);
    let site = nbt!([I;tx,75,tz]);
    let fixed = nbt!([I;-1,66,-1]);
    let old = nbt!({"X":tx,"Y":75,"Z":tz});
    let bee = nbt!({"id":"minecraft:bee","hive_pos":site.clone(),"flower_pos":fixed.clone()});
    nbt!({"DataVersion":5141,"Position":[I;body.0,body.1],"Entities":[
        {"id":"minecraft:creaking","Pos":pos.clone(),"home_pos":site.clone()},
        {"id":"minecraft:bee","Pos":pos.clone(),"HivePos":old.clone(),"FlowerPos":fixed.clone()},
        {"id":"minecraft:villager","Pos":pos.clone(),"sleeping_pos":site.clone()},
        {"id":"minecraft:cow","Pos":pos.clone(),"leash":site.clone()},
        {"id":"minecraft:goat","Pos":pos.clone(),"Leash":old.clone()},
        {"id":"minecraft:pig","Pos":pos.clone(),"Leash":{"UUIDMost":-1i64,"UUIDLeast":4i64}},
        {"id":"minecraft:pig","Pos":pos.clone(),"leash":[I;1,2,3,4]},
        {"id":"minecraft:turtle","Pos":pos.clone(),"HomePosX":tx,"HomePosY":75,"HomePosZ":tz,
         "TravelPosX":x,"TravelPosY":71,"TravelPosZ":z},
        {"id":"minecraft:dolphin","Pos":pos.clone(),"TreasurePosX":-1,"TreasurePosY":66,"TreasurePosZ":-1},
        {"id":"minecraft:end_crystal","Pos":pos.clone(),"beam_target":site.clone()},
        {"id":"minecraft:falling_block","Pos":pos.clone(),"TileEntityData":{
            "id":"minecraft:end_gateway","x":x,"y":74,"z":z,"ExitPortal":old}},
        {"id":"minecraft:item","Pos":pos.clone(),"Item":{"id":"beehive","components":{
            "bees":[{"entity_data":bee.clone()}],
            "block_entity_data":{"id":"beehive","flower_pos":fixed}
        }}},
        {"id":"minecraft:falling_block","Pos":pos,"TileEntityData":{
            "id":"minecraft:beehive","x":x,"y":74,"z":z,"flower_pos":site,
            "bees":[{"entity_data":bee}]}}
    ]})
}

fn site_pair(src: &Path, a: (i32, i32), b: (i32, i32)) -> Result<Selection> {
    let mut pair = Selection::default();
    for (x, z) in [a, b] {
        pair.set(x, z, true);
        write_at(
            src,
            "region",
            (x, z),
            nbt!({"DataVersion":5141,"xPos":x,"zPos":z}),
        )?;
    }
    Ok(pair)
}

#[test]
fn swap_moves_linked_sites_separately_from_their_owners() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("swapped");
    let a = (-2, 32);
    let b = (32, -2);
    let pair = site_pair(&src, a, b)?;
    write_at(&src, "entities", a, linked_sites(a, b))?;
    apply(&World::open(&src)?, &pair, Edit::Swap, &dst)?;
    assert_eq!(read(&dst, "entities", b.0, b.1)?, linked_sites(b, a));
    assert_eq!(read(&src, "entities", a.0, a.1)?, linked_sites(a, b));
    Ok(())
}

#[test]
fn malformed_swapped_site_leaves_no_partial_world() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("swapped");
    let a = (0, 0);
    let b = (-1, 0);
    let pair = site_pair(&src, a, b)?;
    let bad = nbt!({"DataVersion":5141,"Position":[I;-1,0],"Entities":[
        {"id":"minecraft:bee","Pos":[-1.0,70.0,0.0],"hive_pos":[I;1,2]}
    ]});
    write_at(&src, "entities", a, linked_sites(a, b))?;
    write_at(&src, "entities", b, bad.clone())?;
    let err = apply(&World::open(&src)?, &pair, Edit::Swap, &dst).unwrap_err();
    assert!(
        format!("{err:#}").contains("invalid linked block position"),
        "{err:#}"
    );
    assert!(!dst.exists());
    assert_eq!(read(&src, "entities", a.0, a.1)?, linked_sites(a, b));
    assert_eq!(read(&src, "entities", b.0, b.1)?, bad);
    Ok(())
}

#[test]
fn item_targets_follow_only_their_vanilla_holders() -> Result<()> {
    let payload = |x: i32, z: i32| {
        let moved = stack(x, 10, z, "minecraft:overworld");
        let fixed = stack(3, 10, 8, "minecraft:overworld");
        let food = nbt!({"id":"minecraft:apple","components":{
            "minecraft:food":{"using_converts_to":moved.clone()},
            "mod:food":{"using_converts_to":fixed.clone()}
        }});
        nbt!({"DataVersion":3953,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"minecraft:item","Item":food},
            {"id":"minecraft:arrow","weapon":moved.clone(),"Trident":fixed.clone()},
            {"id":"spectral_arrow","weapon":moved.clone()},
            {"id":"minecraft:trident","Trident":moved.clone(),"weapon":moved.clone()},
            {"id":"minecraft:firework_rocket","FireworksItem":moved},
            {"id":"mod:arrow","weapon":fixed.clone()},
            {"id":"minecraft:pig","FireworksItem":fixed.clone(),"weapon":fixed}
        ]})
    };
    check_entity_items(3953, payload)
}

#[test]
fn carried_hives_move_only_saved_bee_and_flower_links() -> Result<()> {
    check_entity_items(3700, |x, z| {
        let hive = nbt!({"id":"minecraft:beehive","tag":{"BlockEntityTag":{
            "FlowerPos":{"X":x,"Y":75,"Z":z},
            "Bees":[{"EntityData":{"id":"bee","HivePos":{"X":x,"Y":74,"Z":z},
                    "FlowerPos":{"X":x+1,"Y":75,"Z":z}},"TicksInHive":34}]
        }}});
        nbt!({"DataVersion":3700,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"minecraft:item","Item":{"id":"shulker_box","tag":{"BlockEntityTag":{"Items":[hive]}}}},
            {"id":"minecraft:item","Item":{"id":"beehive","tag":{"BlockEntityTag":{
                "id":"mod:beehive","FlowerPos":[I;3,75,8]}}}}
        ]})
    })?;
    check_entity_items(5141, |x, z| {
        let nest = nbt!({"id":":bee_nest","components":{
            ":block_entity_data":{"id":":beehive","flower_pos":[I;x,75,z],"x":3,"y":75,"z":8},
            ":bees":[
                {"entity_data":{"flower_pos":[I;x,75,z],"Pos":[3.0,75.0,8.0]}},
                {"entity_data":{"id":"mod:bee","hive_pos":[I;3,75,8]}}
            ],
            "mod:bees":[{"entity_data":{"flower_pos":[I;3,75,8]}}],
            "minecraft:custom_data":{"flower_pos":[I;3,75,8]}
        }});
        nbt!({"DataVersion":5141,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"minecraft:item","Item":{"id":"bundle","components":{"bundle_contents":[nest]}}},
            {"id":"minecraft:item","Item":{"id":"mod:beehive","components":{
                "bees":[{"entity_data":{"flower_pos":[I;3,75,8]}}]}}},
            {"id":"minecraft:item","Item":{"id":"bee_nest","components":{
                "block_entity_data":{"id":"chest","flower_pos":[I;3,75,8]}}}}
        ]})
    })
}

#[test]
fn nested_trade_items_move_only_in_known_offers() -> Result<()> {
    let offers = |x, z| {
        let target = stack(x, 93, z, "minecraft:overworld");
        let arrow = nbt!({"id":"minecraft:arrow","components":{"minecraft:use_remainder":target}});
        let result = nbt!({"id":"minecraft:crossbow","components":{"minecraft:charged_projectiles":[arrow]}});
        nbt!({"Recipes":[{"buy":{"id":"minecraft:emerald"},"sell":result}]})
    };
    let payload = |x: i32, z: i32| {
        nbt!({"DataVersion":5023,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"minecraft:zombie_villager","Offers":offers(x,z)},
            {"id":"wandering_trader","Offers":offers(x,z)},
            {"id":"other:villager","Offers":offers(3,8)},
            {"id":"minecraft:pig","Offers":offers(3,8)},
            {"id":"minecraft:villager","custom":{"Offers":offers(3,8)}}
        ]})
    };
    check_entity_items(5023, payload)
}

fn check_entity_items(version: i32, payload: impl Fn(i32, i32) -> Value) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("world");
    let out = temp.path().join("copy");
    write(
        &source,
        "region",
        nbt!({"DataVersion":version,"xPos":0,"zPos":0}),
    )?;
    write(&source, "entities", payload(3, 8))?;
    let world = World::open(&source)?;
    apply(
        &world,
        &one(),
        Edit::Paste {
            structure_links: None,
            source: &world,
            overwrite: false,
            offset: (2, -3),
            destination: None,
            sections: None,
        },
        &out,
    )?;
    assert_eq!(read(&out, "entities", 2, -3)?, payload(35, -40));
    assert_eq!(read(&source, "entities", 0, 0)?, payload(3, 8));
    Ok(())
}

#[test]
fn standalone_record_preserves_dimension_qualified_targets() -> Result<()> {
    let payload = |x: i32, z: i32| {
        let compass = stack(3, 10, 8, "minecraft:overworld");
        nbt!({"DataVersion":5023,"Position":[I;x>>4,z>>4],"Entities":[
            {"id":"minecraft:item","Pos":[x as f64,10.0,z as f64],"Item":compass}
        ]})
    };
    let input = fastnbt::to_bytes(&payload(3, 8))?;
    let moved = mca_selector::relocate::translate(&input, "entities", (0, 0), (2, -3))?;
    assert_eq!(fastnbt::from_bytes::<Value>(&moved)?, payload(35, -40));
    Ok(())
}
