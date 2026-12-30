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
fn player_batches_keep_both_selections_and_never_cache_a_partial_scan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = |i: usize| {
        dir.path()
            .join(format!("{}.dat", Uuid::from_u128(i as u128)))
    };
    let mut locations = Selection::default();
    let mut beds = Selection::default();
    for i in 0..2 * BATCH + GROUP + 1 {
        let x = i as i32 - 64;
        let here = i % 3 != 0;
        let bed = i % 5 != 0;
        let px = f64::from(x * 16) + 15.5;
        let dim = if here { 0 } else { 1 };
        let spawn_dim = if bed { 0 } else { -1 };
        save(
            &path(i),
            nbt!({
                "Pos": [px, 63.0, -0.5], "Dimension": dim,
                "SpawnX": (x * 16), "SpawnZ": 17, "SpawnDimension": spawn_dim
            }),
        )?;
        if here {
            locations.set(x, -1, true);
        }
        if bed {
            beds.set(x, 1, true);
        }
    }
    let spec = format!("{};0", dir.path().display());
    for workers in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()?
            .install(|| -> Result<()> {
                let mut sources = Sources::default();
                assert_eq!(*sources.load(spec.clone(), false)?, locations);
                assert_eq!(*sources.load(spec.clone(), true)?, beds);
                Ok(())
            })?;
    }
    let bad = path(BATCH + 1);
    let original = fs::read(&bad)?;
    fs::write(&bad, &original[..original.len() - 4])?;
    let mut sources = Sources::default();
    let error = sources.load(spec.clone(), true).unwrap_err();
    assert!(error.to_string().contains(&bad.display().to_string()));
    assert!(sources.cache.is_empty());
    assert!(Query::parse(&format!(r#"PlayerLocation !contains "{spec}""#)).is_err());
    fs::write(bad, original)?;
    assert_eq!(*sources.load(spec, false)?, locations);
    Ok(())
}

#[test]
fn player_reader_handles_short_reads_large_tags_and_corrupt_gzip() -> Result<()> {
    let mut reader = RecordReader::default();
    let gzip = |bytes: &[u8]| -> Result<Vec<u8>> {
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        out.write_all(bytes)?;
        Ok(out.finish()?)
    };
    let check = |player: Player| assert_eq!(player.spawn("0"), Some((-1, 42)));
    let small = fastnbt::to_bytes(&nbt!({"SpawnX": -1, "SpawnZ": 42}))?;
    let compressed = gzip(&small)?;
    check(reader.decode(compressed.as_slice())?);
    check(reader.decode(BufReader::with_capacity(5, compressed.as_slice()))?);
    let mut corrupted = compressed.clone();
    let checksum = corrupted.len() - 8;
    corrupted[checksum] ^= 1;
    assert!(reader.decode::<Player>(corrupted.as_slice()).is_err());

    let padding = IntArray::new(vec![0; 32768]);
    let large = fastnbt::to_bytes(&nbt!({"SpawnX": -1, "InventoryData": padding, "SpawnZ": 42}))?;
    check(reader.decode(gzip(&large)?.as_slice())?);
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), Compression::fast());
    zlib.write_all(&small)?;
    check(reader.decode(zlib.finish()?.as_slice())?);
    check(reader.decode(small.as_slice())?);
    check(reader.decode(compressed.as_slice())?);
    let excess = gzip(&vec![0; LIMIT as usize + 1])?;
    let error = reader.decode::<Player>(excess.as_slice()).err().unwrap();
    assert!(error.to_string().contains("exceeds 16 MiB"));
    Ok(())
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
