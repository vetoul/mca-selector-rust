use super::*;
use crate::{fixture, query::Query};
use fastnbt::nbt;
use flate2::{Compression, write::GzEncoder};
use std::io::Write;

const ID: &str = "00000000-0000-0002-0000-000000000003.dat";
const OTHER: &str = "f0000000-0000-0002-0000-000000000003.dat";

fn save(path: &Path, tag: Value) -> Result<()> {
    let mut out = GzEncoder::new(fs::File::create_new(path)?, Compression::fast());
    out.write_all(&fastnbt::to_bytes(&tag)?)?;
    out.finish()?;
    Ok(())
}

#[test]
fn short_dimensions_match_player_locations_and_beds_only_in_the_default_namespace() -> Result<()> {
    let dir = tempfile::tempdir()?;
    save(
        &dir.path().join(ID),
        nbt!({"Dimension": "overworld", "Pos": [-0.5, 65., 16.],
              "respawn": {"dimension": ":the_nether", "pos": [I;50, 65, -32]}}),
    )?;
    save(
        &dir.path().join(OTHER),
        nbt!({"Dimension": "mod:overworld", "Pos": [32., 65., 16.],
              "SpawnDimension": "overworld", "SpawnX": 32, "SpawnZ": 0}),
    )?;
    let at = |dim| -> Result<Positions> {
        let mut positions = Positions::default();
        positions.scan(dir.path(), dim, None, None)?;
        Ok(positions)
    };
    for name in ["minecraft:overworld", "overworld", ":overworld"] {
        let positions = at(name)?;
        assert!(positions.locations.contains(-1, 1));
        assert!(!positions.locations.contains(2, 1));
        assert!(positions.spawns.contains(2, 0));
        assert!(!positions.spawns.contains(3, -2));
    }
    assert!(at("minecraft:the_nether")?.spawns.contains(3, -2));
    let custom = at("mod:overworld")?;
    assert!(!custom.locations.contains(-1, 1));
    assert!(custom.locations.contains(2, 1));
    assert!(custom.spawns.regions.is_empty());
    assert!(!matches_dimension(&nbt!("minecraft:0"), "0"));
    assert!(!matches_dimension(&nbt!("minecraft:DIM7"), "DIM7"));
    assert!(matches_dimension(&Value::Int(-1), "the_nether"));
    Ok(())
}

#[test]
fn upgraded_positions_are_scoped_to_the_open_dimension() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for name in [
        "minecraft/overworld",
        "minecraft/the_nether",
        "mod/sky/void",
    ] {
        fs::create_dir_all(root.join("dimensions").join(name).join("region"))?;
    }
    let dir = root.join("players/data");
    fs::create_dir_all(&dir)?;
    save(
        &root.join("level.dat"),
        nbt!({"Data": {
            "singleplayer_uuid": [I;0,2,0,3],
            "Player": {"Dimension": 0, "Pos": [0.0,0.0,0.0]}
        }}),
    )?;
    save(
        &dir.join(ID),
        nbt!({
            "Dimension": "minecraft:the_nether", "Pos": [-0.5, 65.0, 64.1],
            "respawn": {"dimension": "minecraft:overworld", "pos": [I;32,64,44]},
            "SpawnDimension": "minecraft:the_nether", "SpawnX": 64, "SpawnZ": 0,
            "Inventory": [{"id": "minecraft:paper", "Count": 3i8}]
        }),
    )?;
    save(
        &dir.join(OTHER),
        nbt!({
            "Dimension": "mod:sky/void", "Pos": [-16.01, 0.0, -16.0],
            "respawn": {"dimension": "mod:sky/void", "pos": [I;-17,0,-16]}
        }),
    )?;
    fs::write(dir.join(format!("{ID}_old")), b"ignore")?;
    fs::write(dir.join("invalid.dat"), b"ignore")?;
    let at = |dim| -> Result<Positions> {
        Positions::world(&World::open_dimension(root, Some(dim))?, None)
    };
    let overworld = at("overworld")?;
    assert!(overworld.locations.regions.is_empty());
    assert!(overworld.spawns.contains(2, 2));
    fs::create_dir_all(root.join("region"))?;
    fs::create_dir_all(root.join("DIM-1/region"))?;
    assert!(at("dimensions/minecraft/overworld")?.spawns.contains(2, 2));
    assert!(
        at("dimensions/minecraft/the_nether")?
            .locations
            .contains(-1, 4)
    );
    let nether = at("the_nether")?;
    assert!(nether.locations.contains(-1, 4));
    assert!(nether.spawns.regions.is_empty());
    let custom = at("mod:sky/void")?;
    assert!(custom.locations.contains(-2, -1));
    assert!(custom.spawns.contains(-2, -1));
    Ok(())
}

#[test]
fn player_and_spawn_follow_signed_mod_dimensions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for folder in ["region", "DIM-42/region", "DIM7/region", "playerdata"] {
        fs::create_dir_all(root.join(folder))?;
    }
    save(
        &root.join("playerdata").join(ID),
        nbt!({"Dimension": -42, "Pos": [-0.5,65.0,64.1],
              "SpawnDimension": 7, "SpawnX": 32, "SpawnZ": 44}),
    )?;
    let at = |dim| -> Result<Positions> {
        Positions::world(&World::open_dimension(root, Some(dim))?, None)
    };
    let overworld = at("overworld")?;
    assert!(overworld.locations.regions.is_empty());
    assert!(overworld.spawns.regions.is_empty());
    let first = at("DIM-42")?;
    assert!(first.locations.contains(-1, 4));
    assert!(first.spawns.regions.is_empty());
    let second = at("DIM7")?;
    assert!(second.locations.regions.is_empty());
    assert!(second.spawns.contains(2, 2));
    Ok(())
}

#[test]
fn old_player_overrides_matching_file_without_overriding_other_players() -> Result<()> {
    for identity in [
        nbt!({"UUIDMost": 2i64, "UUIDLeast": 3i64}),
        nbt!({"UUID": [I;0,2,0,3]}),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = root.join("playerdata");
        fs::create_dir_all(root.join("region"))?;
        fs::create_dir_all(root.join("DIM-1/region"))?;
        fs::create_dir(&dir)?;
        let Value::Compound(mut player) = identity else {
            unreachable!()
        };
        let Value::Compound(tags) = nbt!({
            "Dimension": -1, "Pos": [-0.5,65.0,64.1],
            "SpawnX": 32, "SpawnY": 64, "SpawnZ": 44
        }) else {
            unreachable!()
        };
        player.extend(tags);
        save(
            &root.join("level.dat"),
            nbt!({"Data": {"Player": (Value::Compound(player))}}),
        )?;
        save(&dir.join(ID), nbt!({"Dimension": 0, "Pos": [0.0,0.0,0.0]}))?;
        save(
            &dir.join(OTHER),
            nbt!({"Dimension": 0, "Pos": [16.0,65.0,32.0]}),
        )?;
        let overworld = Positions::world(&World::open(root)?, None)?;
        assert!(!overworld.locations.contains(0, 0));
        assert!(overworld.locations.contains(1, 2));
        assert!(overworld.spawns.contains(2, 2));
        let nether = Positions::world(&World::open_dimension(root, Some("the_nether"))?, None)?;
        assert!(nether.locations.contains(-1, 4));
        assert!(nether.spawns.regions.is_empty());
        let spec = format!("{};0", dir.display());
        let direct = Sources::default().load(spec, false)?;
        assert!(direct.contains(0, 0) && direct.contains(1, 2));
    }
    Ok(())
}

#[test]
fn one_snapshot_per_filter_and_no_persistent_player_cache() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Test");
    fixture::generate(&root, 1, false)?;
    let dir = root.join("playerdata");
    fs::create_dir(&dir)?;
    let world = World::open(&root)?;
    let mut sources = Sources::new(&world, None);
    save(
        &dir.join(ID),
        nbt!({
            "Dimension": "minecraft:overworld", "Pos": [48.0, 64.0, 37.5],
            "SpawnX": 16, "SpawnZ": 0, "SpawnDimension": 0
        }),
    )?;
    let selection = Query::parse_for_world(
        "PlayerLocation contains @world OR PlayerSpawn contains @world",
        &world,
        None,
    )?
    .run(&world, None)?;
    let mut expected = Selection::default();
    expected.set(3, 2, true);
    expected.set(1, 0, true);
    assert_eq!(selection, expected);
    assert!(sources.load("@world".into(), false)?.contains(3, 2));
    fs::write(dir.join(ID), b"malformed")?;
    assert!(sources.load("@world".into(), true)?.contains(1, 0));
    assert!(
        Sources::new(&world, None)
            .load("@world".into(), false)
            .is_err()
    );
    Ok(())
}

#[test]
fn explicit_folder_requires_records_even_after_a_successful_picker_check() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("ignored; files");
    fs::create_dir(&dir)?;
    let location = format!(r#"PlayerLocation !contains "{};0""#, dir.display());
    let spawn = format!(r#"!(PlayerSpawn contains "{};0")"#, dir.display());
    let check_invalid = || -> Result<()> {
        assert!(!has_player_files(&dir)?);
        for query in [&location, &spawn] {
            let err = Query::parse(query)
                .err()
                .context("accepted a non-player folder")?;
            assert!(err.to_string().contains("No UUID-named player"), "{err:#}");
        }
        Ok(())
    };
    check_invalid()?;
    fs::write(dir.join("level.dat"), b"ignored")?;
    fs::write(dir.join(format!("{ID}_old")), b"backup")?;
    fs::create_dir(dir.join(OTHER))?;
    check_invalid()?;
    let file = dir.join(ID);
    save(&file, nbt!({"Dimension": -1, "Pos": [16.0, 70.0, 12.0]}))?;
    assert!(has_player_files(&dir)?);
    // Neither a player in another dimension nor the lack of a bed is an error.
    Query::parse(&location)?;
    Query::parse(&spawn)?;
    fs::remove_file(file)?;
    check_invalid()
}

#[test]
fn missing_ambiguous_and_cancelled_scans_fail_before_negation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Test");
    fixture::generate(&root, 1, false)?;
    let world = World::open(&root)?;
    let query = "PlayerLocation !contains @world";
    assert!(Query::parse(query).is_err());
    assert!(Query::parse_for_world(query, &world, None).is_err());
    fs::create_dir_all(root.join("players/data"))?;
    assert!(Query::parse_for_world(query, &world, None).is_err());
    save(&root.join("players/data").join(ID), nbt!({"Dimension": 0}))?;
    let progress = Progress::default();
    progress.cancel();
    let error = Query::parse_for_world(query, &world, Some(&progress))
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Filter cancelled");
    fs::create_dir(root.join("playerdata"))?;
    let error = Query::parse_for_world(query, &world, None).err().unwrap();
    assert!(error.to_string().contains("Both"));
    Ok(())
}
