use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    query::{CoordinateQuery, Query},
    region::{Writer, encode},
    selection::{Region, Selection},
    world::{Overrides, World},
};
use std::{fs, path::Path, process::Command};

fn region(dir: &Path, pos: Region, slots: &[usize]) -> Result<()> {
    fs::create_dir_all(dir)?;
    let mut writer = Writer::create(&dir.join(pos.name()))?;
    for &slot in slots {
        let (x, z) = pos.chunk(slot);
        let value = nbt!({"DataVersion":3465,"xPos":x,"zPos":z,"Status":"full"});
        writer.push(slot, 42, &encode(&fastnbt::to_bytes(&value)?)?)?;
    }
    writer.finish()
}

#[test]
fn csv_position_filters_agree_with_a_complete_world_index() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let nether = dir.join("DIM-1");
    let entities = dir.join("custom_entities");
    region(&dir.join("region"), Region(4, 3), &[1, 30])?;
    region(
        &nether.join("region"),
        Region(-1, 0),
        &[0, 1, 31, 553, 1023],
    )?;
    region(&nether.join("region"), Region(2, 1), &[])?;
    region(&nether.join("poi"), Region(-2, 0), &[3])?;
    region(&entities, Region(-2, 0), &[554])?;
    region(&entities, Region(0, 0), &[1])?;
    let paths = Overrides {
        entities: Some(&entities),
        ..Default::default()
    };
    let dim = Some("the_nether");
    let world = World::open_layers(dir, dim, paths)?;
    let mut mask = Selection::default();
    for (x, z) in [
        (-61, 0),
        (-32, 0),
        (-2, 0),
        (-1, 0),
        (0, 0),
        (65, 33),
        (129, 96),
    ] {
        mask.set(x, z, true);
    }
    let csv = dir.join("sparse mask.csv");
    mask.save_csv(&csv, &Default::default())?;
    let file = csv.display().to_string().replace('\\', "/");
    let mut inverted = mask.clone();
    inverted.inverted = true;
    for expr in [
        "Circle contains -1;0;4".to_string(),
        "Circle !contains -1;0;4".to_string(),
        "Rectangle contains -61;0;68;34".to_string(),
        r#"Rectangle !contains "-61;0;-33;31,-3;1;0;5" AND Circle contains 0;0;90"#.to_string(),
        format!(r#"Selection = "{file}" OR Rectangle contains 67;35;64;32"#),
        r#"Circle contains "-63;0;3,65;33;2" OR Circle contains 0;0;0"#.to_string(),
        r#"!(Circle !contains -50;2;120 OR Circle contains 0;0;1)"#.to_string(),
        format!(r#"Selection = "{file}""#),
        format!(r#"Selection != "{file}" AND Circle contains -1;0;4"#),
    ] {
        let slow = Query::parse(&expr)?;
        let fast = CoordinateQuery::parse(&expr)?.unwrap();
        for limit in [None, Some(&mask), Some(&inverted)] {
            let hits = slow.select(&world, limit)?;
            for radius in [0, 1, 33] {
                let mut reference = hits.expand(radius)?;
                if let Some(mask) = limit {
                    reference.clip(mask);
                }
                let (actual, present) = fast.select(dir, dim, paths, limit, radius)?;
                assert_eq!(actual, reference, "{expr} radius {radius}");
                assert_eq!(present, world.count_selected(&reference));
            }
        }
    }
    for expr in [
        "Circle contains 0;0;1 OR Status = full",
        "Script: true",
        "PlayerLocation contains @world",
        "xPos = 1",
    ] {
        assert!(CoordinateQuery::parse(expr)?.is_none());
    }
    Ok(())
}

#[test]
fn rectangle_filter_uses_physical_slots_even_if_stored_coordinates_are_wrong() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let terrain = root.join("region");
    fs::create_dir(&terrain)?;
    let mut file = Writer::create(&terrain.join("r.-1.0.mca"))?;
    let misplaced = nbt!({"DataVersion":3465, "xPos":508, "zPos":-100, "Status":"full"});
    file.push(31, 42, &encode(&fastnbt::to_bytes(&misplaced)?)?)?;
    file.finish()?;
    let world = World::open(root)?;
    let query = "Rectangle contains -2;0;-1;0";
    let mut occupied = Selection::default();
    occupied.set(-1, 0, true);
    let mut positions = occupied.clone();
    positions.set(-2, 0, true);
    let parsed = Query::parse(query)?;
    assert_eq!(parsed.run(&world, None)?, occupied);
    assert_eq!(parsed.select(&world, None)?, positions);
    let fast = CoordinateQuery::parse(query)?.unwrap();
    assert_eq!(
        fast.select(root, None, Overrides::default(), None, 0)?,
        (positions, 1)
    );
    for (suffix, expected) in [
        ("xPos = 508 AND zPos = -100", occupied),
        ("xPos < 0", Selection::default()),
    ] {
        let mixed = format!("{query} AND {suffix}");
        assert!(CoordinateQuery::parse(&mixed)?.is_none());
        assert_eq!(Query::parse(&mixed)?.select(&world, None)?, expected);
    }
    Ok(())
}

#[test]
fn rectangle_includes_both_edges_of_negative_partial_regions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for rx in -2..=1 {
        for rz in -2..=1 {
            region(&dir.join("region"), Region(rx, rz), &[0, 1023])?;
        }
    }
    let mut expected = Selection::default();
    for x in -53..=46 {
        for z in -51..=48 {
            expected.set(x, z, true);
        }
    }
    let world = World::open(dir)?;
    for spec in ["-53;-51;46;48", "46;48;-53;-51", "-53;48;46;-51"] {
        let query = format!("Rectangle contains {spec}");
        let fast = CoordinateQuery::parse(&query)?.unwrap();
        let (result, count) = fast.select(dir, None, Overrides::default(), None, 0)?;
        assert_eq!(result, expected);
        assert_eq!(count, 18);
        assert_eq!(Query::parse(&query)?.select(&world, None)?, expected);
    }
    Ok(())
}

#[test]
fn incomplete_exclusions_cannot_publish_a_selection_or_an_edited_world() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let src = dir.join("input");
    let pos = Region(0, 0);
    let terrain = src.join("region");
    region(&terrain, pos, &[0, 1, 31])?;
    let file = terrain.join(pos.name());
    let before = fs::read(&file)?;
    let out = dir.join("result");
    for (mode, query) in [
        ("select", "Status != )"),
        ("export", "Status != AND"),
        ("change", "Palette !contains ("),
        ("delete", "Status != ="),
        ("delete", "Status != ful"),
        ("delete", r#"Status != "full,empty""#),
        ("delete", "Status != minecraft:ful"),
        ("delete", "Biome !contains plians"),
        ("delete", "Palette !contains minecraft:stoen"),
        ("delete", r#"Palette !intersects "stone,stoen""#),
        ("change", "Biome !intersects plians"),
        ("export", r#"Structures !intersects "village,vilage""#),
        ("select", "Entities !intersects !intersects"),
        ("export", r#"Entities !contains "pig,piig""#),
        ("change", "!(Structures contains vilage)"),
        ("select", "xPos != 2147483648"),
        ("delete", "LightPopulated != 2"),
        ("change", "#Entities != -1"),
        ("export", "Compression != ZLIB_EXT_EXT"),
        ("delete", r#"InhabitedTime != "2 minutess""#),
        ("delete", r#"Palette !contains "stone,)""#),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mca-selector"));
        cmd.args(["-m", mode, "-w"])
            .arg(&src)
            .args(["-q", query, "-o"])
            .arg(&out);
        if mode == "change" {
            cmd.args(["--fields", "InhabitedTime=1200"]);
        }
        let run = cmd.output()?;
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success(), "{mode} {query}");
        assert!(
            err.contains("Enter a value after the filter comparison")
                || err.contains("Compare one status at a time")
                || err.contains("Unknown filter ")
                || err.contains("Expected a filter value")
                || err.contains("unknown codec")
                || err.contains("invalid time unit"),
            "{mode} {query}: {err}"
        );
        assert!(!out.exists());
        assert_eq!(fs::read(&file)?, before);
    }
    // A deliberate exclusion is still valid, and only affects the copy.
    let run = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
        .args(["-m", "delete", "-w"])
        .arg(&src)
        .args(["-q", "Status != empty AND xPos = 1", "-o"])
        .arg(&out)
        .output()?;
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let copy = World::open(&out)?;
    let mut expected = Selection::default();
    for x in [0, 31] {
        expected.set(x, 0, true);
    }
    assert_eq!(copy.regions[&pos], expected.mask(pos));
    assert_eq!(fs::read(&file)?, before);
    Ok(())
}

#[test]
fn a_damaged_player_record_stops_negated_deletion_before_publication() -> Result<()> {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    let temp = tempfile::tempdir()?;
    let src = temp.path().join("world");
    let out = temp.path().join("trimmed");
    let pos = Region(0, 0);
    let terrain = src.join("region");
    region(&terrain, pos, &[0, 1, 31])?;
    let file = terrain.join(pos.name());
    let before = fs::read(&file)?;
    let players = src.join("playerdata");
    fs::create_dir(&players)?;
    let record = |x: f64| -> Result<Vec<u8>> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&fastnbt::to_bytes(&nbt!({
            "Dimension": 0, "Pos": [x, 64.0, 0.5], "SpawnX": 0, "SpawnZ": 0
        }))?)?;
        Ok(gzip.finish()?)
    };
    let player = record(16.5)?;
    for i in 0..160 {
        fs::write(
            players.join(format!("00000000-0000-0000-0000-{i:012}.dat")),
            &player,
        )?;
    }
    let last = players.join("ffffffff-ffff-ffff-ffff-ffffffffffff.dat");
    let other = record(511.5)?;
    fs::write(&last, &other[..other.len() - 1])?;
    let trim = || {
        Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", "delete", "--process-threads", "4", "-w"])
            .arg(&src)
            .args(["-q", "PlayerLocation !contains @world", "-o"])
            .arg(&out)
            .output()
    };
    let rejected = trim()?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("ffffffffffff.dat"));
    assert!(!out.exists());
    assert_eq!(fs::read(&file)?, before);
    assert_eq!(fs::read(&last)?, other[..other.len() - 1]);

    fs::write(&last, &other)?;
    let accepted = trim()?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let copy = World::open(&out)?;
    assert_eq!(copy.regions[&pos].indices().collect::<Vec<_>>(), [1, 31]);
    assert_eq!(fs::read(&file)?, before);
    assert_eq!(fs::read(last)?, other);
    Ok(())
}

#[test]
fn csv_reads_the_header_for_selected_terrain_only() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let terrain = dir.join("region");
    region(&terrain, Region(0, 0), &[1, 31])?;
    let unrelated = terrain.join("r.-1.0.mca");
    fs::write(&unrelated, b"truncated")?;
    let output = dir.join("test.csv");
    let run = |expr: &str| {
        Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", "select", "--world"])
            .arg(dir)
            .args(["-q", expr, "-o"])
            .arg(&output)
            .output()
    };
    let rect = run("Rectangle contains 0;0;1;1")?;
    assert!(rect.status.success());
    assert!(String::from_utf8(rect.stdout)?.contains("4 positions (1 generated chunk)"));
    fs::remove_file(&output)?;
    let ok = run("Circle contains 1;0;1")?;
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(String::from_utf8(ok.stdout)?.contains("4 positions (1 generated chunk)"));
    let mut expected = Selection::default();
    for (x, z) in [(0, 0), (1, 0), (2, 0), (1, 1)] {
        expected.set(x, z, true);
    }
    assert_eq!(Selection::load(&output)?, expected);
    fs::remove_file(&output)?;
    // Test both a short location table and a complete location table
    // with a truncated timestamp sector. Metadata searches use the full
    // reader, while geometry alone can use the occupancy index.
    for len in [9, 4096, 8191] {
        let bytes = vec![0; len];
        fs::write(&unrelated, &bytes)?;
        for expr in [
            "Rectangle contains -1;0;1;1",
            "Circle contains -1;0;1",
            "Circle !contains 1;0;1",
            "Circle contains 1;0;1 AND Status = full",
            "InhabitedTime < 1200",
        ] {
            let fail = run(expr)?;
            let err = String::from_utf8(fail.stderr)?;
            assert!(!fail.status.success(), "{len} bytes, {expr}");
            assert!(
                err.contains("r.-1.0.mca") && err.contains("truncated region header"),
                "{len} bytes, {expr}: {err}"
            );
            assert!(!output.exists());
        }
        assert_eq!(fs::read(&unrelated)?, bytes);
    }
    Ok(())
}
