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
    for expr in [
        "Circle contains -1;0;1",
        "Circle !contains 1;0;1",
        "Circle contains 1;0;1 AND Status = full",
    ] {
        let fail = run(expr)?;
        assert!(!fail.status.success(), "{expr}");
        assert!(String::from_utf8(fail.stderr)?.contains("truncated region header"));
        assert!(!output.exists());
    }
    assert_eq!(fs::read(unrelated)?, b"truncated");
    Ok(())
}
