//! Exercise the installed CLI across separate processes, with its settings
//! and all Anvil files confined to a temporary directory.
#![cfg(any(windows, unix))]

use anyhow::Result;
use fastnbt::{Value, nbt};
use mca_selector::{
    query::Query,
    region::{Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn chunk(x: i32, z: i32) -> Value {
    nbt!({"DataVersion":3465, "xPos":x, "zPos":z, "InhabitedTime":100i64})
}

fn region(root: &Path, pos: Region, entries: &[(usize, Value)]) -> Result<PathBuf> {
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let path = dir.join(pos.name());
    let mut writer = Writer::create(&path)?;
    for (slot, value) in entries {
        writer.push(*slot, 7, &encode(&fastnbt::to_bytes(value)?)?)?;
    }
    writer.finish()?;
    Ok(path)
}

struct Session {
    temp: tempfile::TempDir,
    world: PathBuf,
    db: PathBuf,
}

impl Session {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let world = temp.path().join("sample");
        let db = temp.path().join("MCA Selector/tiles.sqlite");
        Ok(Self { temp, world, db })
    }

    fn cli(&self, mode: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mca-selector"));
        cmd.env("LOCALAPPDATA", self.temp.path())
            .env("APPDATA", self.temp.path())
            .args(["-m", mode, "-w"])
            .arg(&self.world)
            .args(["--process-threads", "2"]);
        cmd
    }

    fn total(&self, metric: &str, limit: Option<&Selection>, reused: usize) -> Result<i128> {
        let mut cmd = self.cli("sum");
        cmd.args(["-d", "--overlay-type", metric]);
        if let Some(part) = limit {
            let path = self.temp.path().join("part.csv");
            if path.exists() {
                fs::remove_file(&path)?;
            }
            part.save_csv(&path, &Default::default())?;
            cmd.arg("-s").arg(path);
        }
        let output = cmd.output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let events = fs::read_to_string(self.db.with_file_name("cli.log"))?;
        let line = events
            .lines()
            .rev()
            .find(|s| s.contains("verified_activity_regions="))
            .unwrap();
        assert!(
            line.ends_with(&format!("verified_activity_regions={reused}")),
            "{line}"
        );
        Ok(String::from_utf8(output.stdout)?.trim().parse()?)
    }

    fn assert_headers(&self, count: usize) -> Result<()> {
        let events = fs::read_to_string(self.db.with_file_name("cli.log"))?;
        let line = events
            .lines()
            .rev()
            .find(|s| s.contains("verified_coordinate_regions="))
            .unwrap();
        assert!(
            line.contains(&format!("cached_terrain_headers={count} ")),
            "{line}"
        );
        Ok(())
    }

    fn compare(&self, expr: &str, limit: Option<&Selection>, reused: usize) -> Result<Selection> {
        let csv = self.temp.path().join("output.csv");
        let log = self.db.with_file_name("cli.log");
        let mut cmd = self.cli("select");
        cmd.args(["-d", "-q", expr, "-o"]).arg(&csv);
        if let Some(only) = limit {
            let path = self.temp.path().join("scope.csv");
            only.save_csv(&path, &Default::default())?;
            cmd.arg("-s").arg(path);
        }
        let output = cmd.output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let events = fs::read_to_string(log)?;
        let line = events
            .lines()
            .rev()
            .find(|s| s.contains("verified_coordinate_regions="))
            .unwrap();
        assert!(
            line.ends_with(&format!("verified_coordinate_regions={reused}")),
            "{expr}: {line}"
        );
        let actual = Selection::load(&csv)?;
        fs::remove_file(csv)?;
        let world = World::open(&self.world)?;
        let reference = Query::parse(expr)?.select(&world, limit)?;
        assert_eq!(actual, reference, "{expr}");
        Ok(actual)
    }
}

#[test]
fn totals_share_only_complete_checked_regions_with_searches() -> Result<()> {
    for (first, expected) in [
        ("DataVersion", 4808),
        ("LastUpdate", 17),
        ("InhabitedTime", -1),
    ] {
        let s = Session::new()?;
        let a = nbt!({"DataVersion":3465, "xPos":0, "zPos":0, "Status":"full",
                     "LastUpdate":19i64, "InhabitedTime":i64::MAX});
        let b = nbt!({"DataVersion":1343, "Level":{"xPos":1, "zPos":0,
                     "LastUpdate":-2, "InhabitedTime":i64::MIN}});
        let file = region(&s.world, Region(0, 0), &[(0, a), (1, b)])?;
        let before = fs::read(&file)?;
        let mut part = Selection::default();
        part.set(0, 0, true);
        assert_eq!(
            s.total("InhabitedTime", Some(&part), 0)?,
            i128::from(i64::MAX)
        );
        assert!(!s.db.exists());
        assert_eq!(s.total(first, None, 0)?, expected);
        let hit = s.compare("xPos = 0 AND Status = full AND InhabitedTime > 0", None, 1)?;
        assert!(hit.contains(0, 0) && !hit.contains(1, 0));
        assert_eq!(s.total("InhabitedTime", None, 1)?, -1);
        assert_eq!(s.total("LastUpdate", None, 1)?, 17);
        assert_eq!(s.total("LastUpdate", Some(&part), 1)?, 19);
        let recent = s.compare("LastUpdate > 0 AND Status = full", None, 1)?;
        assert!(recent.contains(0, 0) && !recent.contains(1, 0));
        assert_eq!(
            s.total("InhabitedTime", Some(&part), 1)?,
            i128::from(i64::MAX)
        );
        assert_eq!(fs::read(&file)?, before);
    }
    Ok(())
}

#[test]
fn light_cache_respects_format_boundaries_holes_and_misplaced_chunks() -> Result<()> {
    let s = Session::new()?;
    region(
        &s.world,
        Region(-1, 0),
        &[
            (
                0,
                nbt!({"DataVersion":1139,"Level":{"xPos":-32,"zPos":0,"LightPopulated":1i64}}),
            ),
            (
                1,
                nbt!({"DataVersion":1465,"Level":{"xPos":-31,"zPos":0,"LightPopulated":1i8}}),
            ),
            (
                2,
                nbt!({"DataVersion":1466,"Level":{"xPos":-30,"zPos":0,"LightPopulated":1i8}}),
            ),
            (
                3,
                nbt!({"DataVersion":1920,"Level":{"xPos":-29,"zPos":0,"isLightOn":1i8}}),
            ),
            (
                4,
                nbt!({"DataVersion":1921,"Level":{"xPos":-28,"zPos":0,"isLightOn":1i8}}),
            ),
            (
                6,
                nbt!({"DataVersion":3465,"xPos":-26,"zPos":0,"LightPopulated":1i8}),
            ),
            (
                7,
                nbt!({"DataVersion":3465,"xPos":999,"zPos":0,"isLightOn":1i8}),
            ),
            (
                1023,
                nbt!({"DataVersion":3465,"xPos":-1,"zPos":31,"isLightOn":1i8}),
            ),
        ],
    )?;
    s.compare("xPos < 0", None, 0)?;
    let hits = s.compare("LightPopulated = 1", None, 1)?;
    for x in -32..=-25 {
        assert_eq!(hits.contains(x, 0), [-32, -31, -28, -25].contains(&x));
    }
    assert!(hits.contains(-1, 31));
    let dark = s.compare("LightPopulated = 0", None, 1)?;
    assert!(dark.contains(-30, 0) && dark.contains(-29, 0) && dark.contains(-26, 0));
    // In Java CSVs the light flag is zero even for vacant coordinates.
    assert!(dark.contains(-27, 0));
    assert!(
        !s.compare("LightPopulated = 0 AND xPos < 0", None, 1)?
            .contains(-27, 0)
    );
    assert!(
        s.compare("!(LightPopulated != 0)", None, 1)?
            .contains(-27, 0)
    );
    let mut only = Selection::default();
    only.set(-1, 31, true);
    only.set(-25, 0, true);
    let q = "LightPopulated > 0 AND xPos < 0";
    let scoped = s.compare(q, Some(&only), 1)?;
    assert!(scoped.contains(-1, 31) && !scoped.contains(-25, 0));
    assert_eq!(s.total("LastUpdate", None, 1)?, 0);
    Ok(())
}

#[test]
fn height_checks_keep_signed_values_and_repair_only_missing_columns() -> Result<()> {
    let s = Session::new()?;
    let modern = |x: i32, y: i32| nbt!({"DataVersion":2844,"xPos":x,"yPos":y,"zPos":0});
    let file = region(
        &s.world,
        Region(0, 0),
        &[
            (0, modern(0, -4)),
            (1, modern(1, 0)),
            (2, modern(2, i32::MIN)),
            (3, modern(3, i32::MAX)),
            (4, chunk(4, 0)),
            (5, nbt!({"DataVersion":3465,"xPos":5,"yPos":-4i8,"zPos":0})),
            (
                6,
                nbt!({"DataVersion":2843,"yPos":42,"Level":{"xPos":6,"yPos":42,"zPos":0}}),
            ),
            (7, modern(-999, 17)),
        ],
    )?;
    let original = fs::read(&file)?;
    region(&s.world, Region(-1, 0), &[(0, modern(-32, 16))])?;
    let expr = "yPos != 0";
    s.compare("InhabitedTime < 1200", None, 0)?;
    let hits = s.compare(expr, None, 2)?;
    for x in 0..8 {
        assert_eq!(hits.contains(x, 0), matches!(x, 0 | 2 | 3 | 7));
    }
    assert!(hits.contains(-32, 0));
    assert!(s.compare("yPos = 0", None, 2)?.contains(1, 0));
    assert!(s.compare("!(yPos != 0)", None, 2)?.contains(6, 0));
    assert!(
        s.compare("xPos = -999 AND yPos = 17", None, 2)?
            .contains(7, 0)
    );
    s.compare("yPos = -2147483648 OR yPos = 2147483647", None, 2)?;
    s.compare(
        "yPos < 0 AND (DataVersion = 2844 OR Palette contains stone)",
        None,
        2,
    )?;

    let db = Connection::open(&s.db)?;
    db.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN y_pos")?;
    s.compare("DataVersion >= 2844", None, 2)?;
    assert_eq!(s.compare(expr, None, 0)?, hits);
    assert_eq!(s.compare(expr, None, 2)?, hits);
    for damage in [
        "data_version",
        "(SELECT y_pos FROM coordinate_checks WHERE x=-1)",
        "NULL",
    ] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET y_pos={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare(expr, None, 1)?, hits);
        assert_eq!(s.compare(expr, None, 2)?, hits);
        s.compare("DataVersion >= 2844", None, 2)?;
    }
    assert_eq!(fs::read(&file)?, original);
    fs::rename(&file, s.temp.path().join("old.mca"))?;
    region(&s.world, Region(0, 0), &[(0, modern(0, 0))])?;
    assert!(!s.compare(expr, None, 1)?.contains(0, 0));
    assert!(s.compare("yPos = 0", None, 2)?.contains(0, 0));
    Ok(())
}

#[test]
fn light_cache_migrates_and_repairs_only_binary_flags_from_unchanged_regions() -> Result<()> {
    let s = Session::new()?;
    for (x, flag) in [(-32, 0i8), (0, 1), (32, -1)] {
        let v = nbt!({"DataVersion":3465,"xPos":x,"zPos":0,"isLightOn":flag});
        region(&s.world, Region(x / 32, 0), &[(0, v)])?;
    }
    let q = "LightPopulated != 0";
    let expected = s.compare(q, None, 0)?;
    assert!(expected.contains(0, 0) && expected.contains(32, 0));
    assert!(!expected.contains(-32, 0));
    assert_eq!(s.compare(q, None, 2)?, expected);
    assert!(s.compare("LightPopulated != 1", None, 2)?.contains(32, 0));
    let db = Connection::open(&s.db)?;
    db.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN light")?;
    s.compare("LastUpdate = 0", None, 3)?;
    assert_eq!(s.compare(q, None, 0)?, expected);
    assert_eq!(s.compare(q, None, 2)?, expected);
    for damage in [
        "(SELECT light FROM coordinate_checks WHERE x=-1)",
        "status",
        "zeroblob(5000)",
        "substr(light,1,33)",
        "NULL",
    ] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET light={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare(q, None, 1)?, expected);
        assert_eq!(s.compare(q, None, 2)?, expected);
        s.compare("DataVersion = 3465", None, 3)?;
    }
    fs::rename(
        s.world.join("region/r.0.0.mca"),
        s.temp.path().join("previous.mca"),
    )?;
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    assert!(!s.compare(q, None, 1)?.contains(0, 0));
    s.compare(q, None, 2)?;
    Ok(())
}

#[test]
fn last_update_shares_exact_ticks_and_repairs_only_changed_columns() -> Result<()> {
    let s = Session::new()?;
    for (x, time) in [(-32, i64::MIN), (0, i64::MAX)] {
        let a = nbt!({"DataVersion":3465,"xPos":x,"zPos":0,"LastUpdate":time,"Status":"full"});
        let b = nbt!({"DataVersion":1343,"LastUpdate":19i64,
                      "Level":{"xPos":(x + 1),"zPos":0,"LastUpdate":-8}});
        region(
            &s.world,
            Region(x / 32, 0),
            &[(0, a), (1, b), (2, chunk(x + 2, 0))],
        )?;
    }
    s.compare("InhabitedTime > 0", None, 0)?;
    let q = "LastUpdate > 0";
    let expected = s.compare(q, None, 2)?;
    assert!(expected.contains(0, 0) && !expected.contains(-32, 0));
    assert_eq!(s.total("LastUpdate", None, 2)?, -17);
    let db = Connection::open(&s.db)?;
    db.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN last_update")?;
    s.compare("Status = full AND DataVersion >= 1343", None, 2)?;
    assert_eq!(s.total("LastUpdate", None, 0)?, -17);
    assert_eq!(s.compare(q, None, 2)?, expected);
    for damage in [
        "(SELECT last_update FROM coordinate_checks WHERE x=-1)",
        "activity",
        "data_version",
        "substr(last_update,1,33)",
        "NULL",
    ] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET last_update={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare(q, None, 1)?, expected);
        assert_eq!(s.total("LastUpdate", None, 2)?, -17);
        s.compare(
            "Status = full AND InhabitedTime = 0 AND DataVersion >= 1343",
            None,
            2,
        )?;
    }
    Ok(())
}

#[test]
fn small_sums_reuse_only_requested_regions_across_a_file_swap() -> Result<()> {
    let s = Session::new()?;
    for x in -8..8 {
        region(
            &s.world,
            Region(x, 0),
            &[(0, chunk(32 * x, 0)), (1, chunk(32 * x + 1, 0))],
        )?;
    }
    assert_eq!(s.total("InhabitedTime", None, 0)?, 3200);
    let mut selected = Selection::default();
    selected.set(-256, 0, true);
    selected.set(225, 0, true);
    assert_eq!(s.total("InhabitedTime", Some(&selected), 2)?, 200);

    let old = s.world.join("region/r.-8.0.mca");
    let replacement = region(
        &s.temp.path().join("new"),
        Region(-8, 0),
        &[
            (
                0,
                nbt!({"DataVersion":3465, "xPos":-256, "zPos":0, "InhabitedTime":-22i64}),
            ),
            (1, chunk(-255, 0)),
        ],
    )?;
    fs::rename(replacement, old)?;
    // A row for one selected chunk cannot stand in for the other one.
    assert_eq!(s.total("InhabitedTime", Some(&selected), 1)?, 78);
    selected.inverted = true;
    assert_eq!(s.total("InhabitedTime", Some(&selected), 15)?, 3000);
    assert_eq!(s.total("InhabitedTime", None, 15)?, 3078);
    assert_eq!(s.total("InhabitedTime", None, 16)?, 3078);
    Ok(())
}

#[test]
fn positional_level_values_never_cross_between_filter_and_overlay_schemas() -> Result<()> {
    let s = Session::new()?;
    // Serde accepts a sequence as a struct. The first positional field
    // is DataVersion for filters but InhabitedTime for the old sum reader.
    let value = nbt!({"DataVersion":3465, "xPos":0, "zPos":0, "Level":[33i32, -7i32]});
    region(&s.world, Region(0, 0), &[(0, value)])?;
    assert!(s.compare("xPos = 0", None, 0)?.contains(0, 0));
    for _ in 0..2 {
        assert_eq!(s.total("InhabitedTime", None, 0)?, 33);
        assert_eq!(s.total("LastUpdate", None, 0)?, -7);
        assert_eq!(s.total("DataVersion", None, 0)?, 3465);
    }
    s.compare("xPos = 0", None, 1)?;
    Ok(())
}

#[test]
fn totals_honor_overlay_types_and_leave_filter_errors_visible() -> Result<()> {
    let s = Session::new()?;
    let wrong = nbt!({"DataVersion":"mod", "Level":{"xPos":1, "zPos":0, "InhabitedTime":5i64}});
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0)), (1, wrong)])?;
    let sum = || {
        s.cli("sum")
            .args(["--overlay-type", "InhabitedTime"])
            .output()
    };
    assert!(!sum()?.status.success());
    assert!(!s.db.exists());
    s.compare("xPos = 1", None, 0)?;
    assert!(!sum()?.status.success());

    let s = Session::new()?;
    let bad_stage = nbt!({"DataVersion":3465, "xPos":1, "zPos":0, "Status":7, "InhabitedTime":12});
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0)), (1, bad_stage)])?;
    assert_eq!(s.total("InhabitedTime", None, 0)?, 112);
    assert_eq!(s.total("InhabitedTime", None, 1)?, 112);
    let output = s.temp.path().join("invalid.csv");
    let failed = s
        .cli("select")
        .args(["-q", "xPos = 1", "-o"])
        .arg(&output)
        .output()?;
    assert!(!failed.status.success() && !output.exists());
    Ok(())
}

#[test]
fn sums_reread_exceptions_and_recover_from_old_or_damaged_columns() -> Result<()> {
    use sha2::{Digest, Sha256};
    let s = Session::new()?;
    let dir = s.world.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 3, &encode(&fastnbt::to_bytes(&chunk(0, 0))?)?)?;
    writer.push(1, 3, &encode(&fastnbt::to_bytes(&chunk(-7, 0))?)?)?;
    writer.push(2, 3, &[0, 0, 0, 1, 131])?;
    writer.finish()?;
    let external = dir.join("c.2.0.mcc");
    fs::write(&external, fastnbt::to_bytes(&chunk(2, 0))?)?;
    assert!(s.compare("xPos = -7", None, 0)?.contains(1, 0));
    assert_eq!(s.total("InhabitedTime", None, 1)?, 300);
    let changed =
        nbt!({"DataVersion":3465, "xPos":2, "zPos":0, "InhabitedTime":7i64, "LastUpdate":71i64});
    fs::write(&external, fastnbt::to_bytes(&changed)?)?;
    assert_eq!(s.total("InhabitedTime", None, 1)?, 207);
    assert_eq!(s.total("LastUpdate", None, 1)?, 71);
    assert!(s.compare("LastUpdate > 70", None, 1)?.contains(2, 0));
    let db = Connection::open(&s.db)?;
    let (token, mut blob): (Vec<u8>, Vec<u8>) =
        db.query_row("SELECT token,activity FROM coordinate_checks", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    let old = Sha256::new()
        .chain_update(b"inhabited-time-v1")
        .chain_update(token)
        .chain_update(&blob[32..])
        .finalize();
    blob[..32].copy_from_slice(&old);
    for bytes in [blob, vec![0]] {
        db.execute("UPDATE coordinate_checks SET activity=?1", [bytes])?;
        assert_eq!(s.total("InhabitedTime", None, 0)?, 207);
        assert_eq!(s.total("InhabitedTime", None, 1)?, 207);
    }
    fs::write(&external, b"broken")?;
    let mut limit = Selection::default();
    limit.set(0, 0, true);
    limit.set(1, 0, true);
    assert_eq!(s.total("InhabitedTime", Some(&limit), 1)?, 200);
    assert!(
        !s.cli("sum")
            .args(["--overlay-type", "InhabitedTime"])
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn cached_headers_match_signed_edges_and_recover_from_legacy_or_invalid_slots() -> Result<()> {
    let s = Session::new()?;
    let west = Region(-1, 0);
    let full: Vec<_> = (0..1024)
        .map(|i| {
            let (x, z) = west.chunk(i);
            (i, chunk(x, z))
        })
        .collect();
    region(&s.world, west, &full)?;
    region(
        &s.world,
        Region(0, 0),
        &[(1, chunk(1, 0)), (993, chunk(1, 31))],
    )?;
    let first = s.compare("xPos = 1", None, 0)?;
    s.assert_headers(0)?;
    assert!(first.contains(1, 0) && first.contains(1, 31) && !first.contains(1, 1));
    let bounds = s.compare("xPos >= -5 AND xPos <= 4", None, 2)?;
    s.assert_headers(2)?;
    for x in -32..32 {
        for z in 0..32 {
            assert_eq!(
                bounds.contains(x, z),
                (-5..0).contains(&x) || (x == 1 && matches!(z, 0 | 31))
            );
        }
    }
    let db = Connection::open(&s.db)?;
    let lengths = || -> Result<Vec<Option<i64>>> {
        let mut rows = db.prepare("SELECT length(slots) FROM coordinate_checks ORDER BY x")?;
        Ok(rows
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    };
    assert_eq!(lengths()?, [None, Some(128)]);
    // The old schema's digest still proves full occupancy. The other
    // region requires a fresh scan before the new column can be filled.
    db.execute_batch(
        "DROP INDEX coordinate_layout;
         ALTER TABLE coordinate_checks DROP COLUMN slots",
    )?;
    assert_eq!(s.compare("xPos = 1", None, 1)?, first);
    s.assert_headers(1)?;
    assert_eq!(lengths()?, [None, Some(128)]);
    for damage in ["NULL", "zeroblob(3)", "zeroblob(128)"] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET slots={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare("xPos = 1", None, 1)?, first);
        s.assert_headers(1)?;
        let last = s.compare("zPos >= 31 AND InhabitedTime < 1200", None, 2)?;
        s.assert_headers(2)?;
        assert!(last.contains(-1, 31) && last.contains(1, 31) && !last.contains(-1, 30));
    }
    Ok(())
}

#[test]
fn coordinate_scans_upgrade_the_index_only_when_saving_new_results() -> Result<()> {
    let s = Session::new()?;
    for x in [1, -1, 0] {
        for z in [0, 1, -1] {
            region(&s.world, Region(x, z), &[(0, chunk(x * 32, z * 32))])?;
        }
    }
    let query = "xPos < 1 AND zPos >= 0";
    let first = s.compare(query, None, 0)?;
    let db = Connection::open(&s.db)?;
    let positions = db
        .prepare("SELECT x,z FROM coordinate_checks ORDER BY id")?
        .query_map([], |row| Ok(Region(row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(positions.len(), 9);
    assert!(positions.is_sorted());
    let covering = || -> rusqlite::Result<bool> {
        // Inspect the plan a fresh CLI process will see after schema
        // changes committed by other connections.
        let db = Connection::open(&s.db)?;
        let plan: String = db.query_row(
            "EXPLAIN QUERY PLAN SELECT x,z,token,slots,NULL,NULL,NULL
             FROM coordinate_checks WHERE world=?1 LIMIT ?2",
            rusqlite::params!["sample", 65536],
            |row| row.get(3),
        )?;
        Ok(plan.contains("COVERING INDEX coordinate_layout"))
    };
    assert!(covering()?);
    // Simulate a complete profile from before the covering index.
    db.execute_batch("DROP INDEX coordinate_layout")?;
    assert_eq!(s.compare(query, None, 9)?, first);
    s.assert_headers(9)?;
    assert!(!covering()?);
    region(&s.world, Region(-2, 0), &[(1, chunk(-63, 0))])?;
    let added = s.compare(query, None, 9)?;
    assert!(added.contains(-63, 0));
    assert!(covering()?);
    assert_eq!(s.compare(query, None, 10)?, added);
    s.assert_headers(10)?;
    Ok(())
}

#[test]
fn csv_never_reuses_a_region_changed_through_another_hard_link() -> Result<()> {
    let s = Session::new()?;
    let pos = Region(0, 0);
    let file = region(&s.world, pos, &[(0, chunk(0, 0))])?;
    let link = s.temp.path().join("other.mca");
    fs::hard_link(&file, &link)?;
    let before = file.metadata()?;
    let query = "xPos < 0";
    s.compare(query, None, 0)?;
    s.compare(query, None, 1)?;
    s.assert_headers(1)?;

    // Same length, slot and mtime. Directory enumeration alone can show the
    // old change time for the first link even after the new bytes are visible.
    let new = region(&s.temp.path().join("substitute"), pos, &[(0, chunk(-1, 0))])?;
    assert_eq!(new.metadata()?.len(), before.len());
    std::thread::sleep(std::time::Duration::from_millis(25));
    fs::write(&link, fs::read(new)?)?;
    fs::File::options()
        .write(true)
        .open(&link)?
        .set_modified(before.modified()?)?;
    let csv = s.temp.path().join("changed.csv");
    let run = || {
        s.cli("select")
            .args(["-d", "-q", query, "-o"])
            .arg(&csv)
            .output()
    };
    let mut output = run()?;
    if !output.status.success() {
        // An NTFS directory entry can refresh during this very read. The
        // first scan must refuse publication in that case and allow retry.
        assert!(String::from_utf8_lossy(&output.stderr).contains("changed. Reload the world"));
        assert!(!csv.exists());
        output = run()?;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    s.assert_headers(0)?;
    let mut expected = Selection::default();
    expected.set(0, 0, true);
    assert_eq!(Selection::load(&csv)?, expected);
    Ok(())
}

fn neighborhood(s: &Session, pos: Region) -> Result<()> {
    let mut entries = Vec::new();
    for x in -2..=0 {
        for z in 0..=2 {
            let (region, slot) = Region::at(x, z);
            if region == pos {
                let value = nbt!({"DataVersion":3465,"xPos":x,"zPos":z,"InhabitedTime":100i64,"Status":"full"});
                entries.push((slot, value));
            }
        }
    }
    region(&s.world, pos, &entries)?;
    Ok(())
}

#[test]
fn mixed_cached_and_new_headers_count_radius_across_a_region_edge() -> Result<()> {
    let s = Session::new()?;
    neighborhood(&s, Region(-1, 0))?;
    let expr = "xPos = -1 AND zPos = 1";
    let seed = s.compare(expr, None, 0)?;
    neighborhood(&s, Region(0, 0))?;
    // Both searches select one seed from the cached region, but the
    // generated count must include its neighbor in the newly added file.
    for reused in [1, 2] {
        let path = s.temp.path().join(format!("radius-{reused}.csv"));
        let result = s
            .cli("select")
            .args(["-d", "-q", expr, "--radius", "1", "-o"])
            .arg(&path)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(String::from_utf8(result.stdout)?.trim(), "5 chunks");
        assert_eq!(Selection::load(&path)?, seed.expand(1)?);
        s.assert_headers(reused)?;
    }
    Ok(())
}

#[test]
fn border_reads_neighbors_outside_the_limit_with_a_partially_cached_world() -> Result<()> {
    let s = Session::new()?;
    neighborhood(&s, Region(-1, 0))?;
    let seed = s.compare("xPos = -1 AND zPos = 1", None, 0)?;
    neighborhood(&s, Region(0, 0))?;
    let actual = s.compare("InhabitedTime > 0 AND Border = 0", Some(&seed), 0)?;
    s.assert_headers(1)?;
    assert!(actual.contains(-1, 1));
    assert_eq!(actual, seed);
    Ok(())
}

#[test]
fn excluded_regions_still_require_valid_headers_but_no_payloads() -> Result<()> {
    let s = Session::new()?;
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    let ignored = region(&s.world, Region(1, 0), &[(0, chunk(32, 0))])?;
    let mut scope = Selection::default();
    scope.set(0, 0, true);
    let mut bytes = fs::read(&ignored)?;
    bytes[8196] = 99;
    fs::write(&ignored, &bytes)?;
    assert_eq!(s.compare("xPos = 0", Some(&scope), 0)?, scope);
    fs::write(&ignored, &bytes[..8191])?;
    let out = s.temp.path().join("invalid.csv");
    let cmd = s
        .cli("select")
        .args(["-q", "xPos = 0", "-s"])
        .arg(s.temp.path().join("scope.csv"))
        .arg("-o")
        .arg(&out)
        .output()?;
    assert!(!cmd.status.success());
    assert!(!out.exists());
    Ok(())
}

#[test]
fn changed_headers_are_reread_even_outside_the_requested_coordinates() -> Result<()> {
    let s = Session::new()?;
    let path = region(&s.world, Region(-1, 0), &[(0, chunk(-32, 0))])?;
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    s.compare("xPos = 0", None, 0)?;
    s.compare("xPos = 0", None, 2)?;
    s.assert_headers(2)?;
    fs::write(&path, b"truncated")?;
    let csv = s.temp.path().join("failed.csv");
    let output = s
        .cli("select")
        .args(["-q", "xPos = 0", "-o"])
        .arg(&csv)
        .output()?;
    assert!(!output.status.success());
    assert!(!csv.exists());
    Ok(())
}

#[test]
fn indexed_slots_preserve_holes_sidecars_boolean_queries_and_limits() -> Result<()> {
    let s = Session::new()?;
    let a = Region(-1, 0);
    region(
        &s.world,
        a,
        &[
            (0, chunk(-32, 0)),
            (31, nbt!({"DataVersion": 1343,"Level":{"xPos":-1,"zPos":0}})),
            (1023, chunk(-1, 31)),
        ],
    )?;
    region(
        &s.world,
        Region(0, 0),
        &[(0, chunk(0, 0)), (34, chunk(2, 1))],
    )?;
    let side = s.world.join("entities");
    fs::create_dir(&side)?;
    Writer::create(&side.join("r.3.0.mca"))?.finish()?;
    // A complete activity scan also verifies both coordinate axes.
    s.compare("InhabitedTime < 1200", None, 0)?;
    for expr in [
        "xPos > -4 AND zPos <= 1",
        "!(xPos >= -1 OR zPos != 0)",
        "xPos < 0 OR Circle contains 5;0;3",
        "Rectangle contains -32;0;0;31 AND zPos > 10",
        "!(xPos != 2 AND zPos >= 1) OR xPos = -32",
    ] {
        s.compare(expr, None, 2)?;
    }
    s.compare("xPos = 0 AND InhabitedTime < 1200", None, 2)?;
    let mut mask = Selection::default();
    mask.set(-1, 31, true);
    let found = s.compare("xPos = -1 AND zPos = 31", Some(&mask), 1)?;
    assert!(found.contains(-1, 31));
    let output = s
        .cli("clear-cache")
        .arg("-s")
        .arg(s.temp.path().join("scope.csv"))
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    s.compare("zPos >= 0", None, 1)?;
    s.compare("xPos != -32", None, 2)?;
    assert!(s.cli("clear-cache").output()?.status.success());
    s.compare("xPos = -32", None, 0)?;
    Ok(())
}

#[test]
fn mixed_checks_preserve_misplaced_chunks_holes_and_layer_filters() -> Result<()> {
    let s = Session::new()?;
    let stone = |x| {
        nbt!({
            "DataVersion":3465, "xPos":x, "zPos":0, "InhabitedTime":500i64,
            "Status":"full", "sections":[{"Y":0i8,
                "block_states":{"palette":[{"Name":"minecraft:stone"}]}}]
        })
    };
    region(
        &s.world,
        Region(-1, 0),
        &[(0, chunk(-32, 0)), (31, stone(-1)), (33, chunk(-31, 1))],
    )?;
    region(
        &s.world,
        Region(0, 0),
        &[(0, stone(0)), (7, chunk(7, 0)), (33, chunk(1, 1))],
    )?;
    // The last region stores an X outside its physical bounds. It must always
    // be searched even for predicates that exclude every slot by location.
    region(&s.world, Region(1, 0), &[(0, stone(-1))])?;
    let expr = "Palette contains stone AND xPos = -1";
    let first = s.compare(expr, None, 0)?;
    assert!(first.contains(-1, 0) && first.contains(32, 0));
    assert_eq!(s.compare(expr, None, 2)?, first);
    for expr in [
        "InhabitedTime > 300 AND xPos = -1",
        "!(xPos != -1 OR Status != full)",
        "(Status = full OR zPos = 0) AND xPos != 7",
        "xPos = -1 AND Timestamp > 1",
        "xPos = -1 AND #Entities = 0",
        "!(zPos != 0 AND #TileEntities < 1)",
        "(xPos = -1 OR xPos = 0) AND (Status = full OR InhabitedTime < 300)",
    ] {
        s.compare(expr, None, 2)?;
    }
    // Missing proto lists abort the slot only if the predicate was reached.
    // The checked X shortcut must not make this depend on cache temperature.
    let later = s.compare("#ProtoEntities > 0 OR xPos = -1", None, 0)?;
    let earlier = s.compare("xPos = -1 OR #ProtoEntities > 0", None, 1)?;
    assert!(!later.contains(-1, 0) && !later.contains(32, 0));
    assert!(earlier.contains(-1, 0) && earlier.contains(32, 0));
    let mut only = Selection::default();
    only.set(-32, 0, true);
    only.set(32, 0, true);
    only.set(-32, 2, true);
    let found = s.compare("!(xPos != -1 OR InhabitedTime > 600)", Some(&only), 1)?;
    assert!(found.contains(32, 0) && found.contains(-32, 2) && !found.contains(-32, 0));
    // With an old layout-only row a tautology on both axes leaves all
    // payloads undecided.
    Connection::open(&s.db)?.execute_batch("UPDATE coordinate_checks SET activity=NULL")?;
    s.compare("zPos >= 0 AND InhabitedTime > 400", None, 0)?;
    // A layer-wide compression test still reads the original layer headers.
    s.compare("xPos = -1 AND Compression = ZLIB", None, 0)?;
    Ok(())
}

#[test]
fn partial_scans_never_certify_a_region_and_inconsistent_tags_are_reread() -> Result<()> {
    let s = Session::new()?;
    region(
        &s.world,
        Region(0, 0),
        &[(0, chunk(0, 0)), (1023, chunk(0, 0))],
    )?;
    region(
        &s.world,
        Region(1, 0),
        &[(0, nbt!({"DataVersion":3465,"xPos":32i16,"zPos":0}))],
    )?;
    region(
        &s.world,
        Region(2, 0),
        &[(0, nbt!({"DataVersion":3465,"xPos":64}))],
    )?;
    region(
        &s.world,
        Region(3, 0),
        &[(0, chunk(96, 0)), (1023, chunk(127, 31))],
    )?;
    let mut only = Selection::default();
    only.set(0, 0, true);
    only.set(96, 0, true);
    s.compare("xPos >= 0", Some(&only), 0)?;
    s.compare("Circle contains 0;0;1 AND zPos = 0", None, 0)?;
    let positions = s.compare("xPos = 0", None, 0)?;
    assert!(positions.contains(31, 31));
    for expr in [
        "xPos = 0",
        "xPos != 0",
        "zPos != 1",
        "xPos = 64 AND zPos = 0",
    ] {
        s.compare(expr, None, 2)?;
    }
    Ok(())
}

#[test]
fn exception_bits_are_validated_and_are_never_used_as_positions() -> Result<()> {
    let s = Session::new()?;
    let pos = Region(-1, 0);
    let data: Vec<_> = (0..1024)
        .map(|i| {
            let (x, z) = pos.chunk(i);
            let body = match i {
                0 | 63 | 64 | 1023 => chunk(1234, -56),
                511 => nbt!({"DataVersion":3465, "zPos":0}),
                512 => nbt!({"DataVersion":1343, "Level":{"xPos":12i16, "zPos":16}}),
                _ => chunk(x, z),
            };
            (i, body)
        })
        .collect();
    region(&s.world, pos, &data)?;
    let find = "xPos = 1234 AND zPos = -56";
    let all = s.compare(find, None, 0)?;
    for i in [0, 63, 64, 1023] {
        let (x, z) = pos.chunk(i);
        assert!(all.contains(x, z));
    }
    for query in [
        find,
        "!(xPos != 1234)",
        "xPos < 0 AND zPos != 0",
        "xPos = -1 OR zPos = -56",
        "zPos = -56 AND InhabitedTime > 0",
        "InhabitedTime < 0 OR xPos = -1",
        "!(zPos = 0 OR InhabitedTime < 100)",
        "xPos = -1 AND Timestamp = 7",
        "Rectangle contains -15;0;-1;31 AND xPos = 1234",
    ] {
        s.compare(query, None, 1)?;
        s.assert_headers(1)?;
    }
    // No checked slot has Z=-56. With a layout-only row each still
    // needs an activity read.
    Connection::open(&s.db)?.execute_batch("UPDATE coordinate_checks SET activity=NULL")?;
    s.compare("!(zPos = -56 OR InhabitedTime < 100)", None, 0)?;
    s.assert_headers(1)?;
    let mut only = Selection::default();
    only.set(-32, 0, true);
    s.compare(find, Some(&only), 0)?;
    fs::remove_file(s.temp.path().join("scope.csv"))?;
    only.set(-31, 0, true);
    s.compare(find, Some(&only), 1)?;

    // Old-format readers require exactly 32 digest bytes. Dropping or
    // corrupting the exception map must never make an unchecked slot safe.
    let db = Connection::open(&s.db)?;
    let original: Vec<u8> =
        db.query_row("SELECT token FROM coordinate_checks", [], |r| r.get(0))?;
    assert_eq!(original.len(), 160);
    let mut changed = original.clone();
    changed[32] ^= 1;
    for token in [&original[..32], &original[..159], &changed[..]] {
        db.execute("UPDATE coordinate_checks SET token=?1", [token])?;
        assert_eq!(s.compare(find, None, 0)?, all);
        s.assert_headers(0)?;
        assert_eq!(s.compare(find, None, 1)?, all);
    }
    Ok(())
}

#[test]
fn rendered_terrain_reuses_only_checked_slots_beside_misplaced_or_external_chunks() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles};
    let s = Session::new()?;
    let good = Region(-1, 0);
    let other = Region(0, 0);
    region(
        &s.world,
        good,
        &[
            (0, chunk(-32, 0)),
            (
                1023,
                nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":31}}),
            ),
        ],
    )?;
    region(&s.world, other, &[(0, chunk(0, 0)), (100, chunk(4, 3))])?;
    region(
        &s.world,
        Region(1, 0),
        &[(0, chunk(32, 0)), (1023, chunk(-52, 31))],
    )?;
    let dir = s.world.join("region");
    let mut writer = Writer::create(&dir.join("r.2.0.mca"))?;
    writer.push(0, 7, &[0, 0, 0, 1, 131])?;
    writer.push(1, 7, &encode(&fastnbt::to_bytes(&chunk(65, 0))?)?)?;
    writer.finish()?;
    let external = dir.join("c.64.0.mcc");
    fs::write(&external, fastnbt::to_bytes(&chunk(64, 0))?)?;
    fs::create_dir_all(s.db.parent().unwrap())?;
    let tiles = Tiles::open(&s.world, &s.db, Display::default())?;
    tiles.preview_at(good, None, 16)?;
    tiles.tile(other)?;
    tiles.render_at(Region(1, 0), None, 8)?;
    tiles.preview_at(Region(2, 0), None, 16)?;
    let db = Connection::open(&s.db)?;
    let ids = || -> Result<Vec<(i32, i64)>> {
        let mut select = db.prepare("SELECT x,id FROM coordinate_checks ORDER BY x")?;
        Ok(select
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    let initial = ids()?;
    assert_eq!(
        initial.iter().map(|row| row.0).collect::<Vec<_>>(),
        [-1, 0, 1, 2]
    );
    // Revisit all four regions at another resolution. Do not republish or
    // age out a valid check every time the user changes zoom.
    tiles.tile(good)?;
    tiles.preview_at(other, None, 16)?;
    tiles.tile(Region(1, 0))?;
    tiles.tile(Region(2, 0))?;
    assert_eq!(ids()?, initial);
    fs::write(&external, fastnbt::to_bytes(&chunk(-76, 0))?)?;
    let hits = s.compare("xPos < -40", None, 4)?;
    assert!(hits.contains(63, 31) && hits.contains(64, 0));
    s.compare("xPos < -40 AND InhabitedTime > 0", None, 4)?;
    let old = s.compare("DataVersion < 2000", None, 4)?;
    assert!(old.contains(-1, 31) && !old.contains(64, 0));
    let changed = nbt!({"DataVersion":4189, "xPos":64, "zPos":0, "InhabitedTime":5000i64});
    fs::write(&external, fastnbt::to_bytes(&changed)?)?;
    let updated = s.compare("DataVersion = 4189", None, 4)?;
    assert!(updated.contains(64, 0) && !updated.contains(65, 0));
    let active = s.compare("InhabitedTime >= 5000", None, 4)?;
    assert!(active.contains(64, 0) && !active.contains(65, 0));
    fs::write(&external, fastnbt::to_bytes(&chunk(-76, 0))?)?;
    assert!(s.cli("clear-cache").output()?.status.success());
    assert!(ids()?.is_empty());
    assert_eq!(hits, s.compare("xPos < -40", None, 0)?);
    fs::write(&external, fastnbt::to_bytes(&chunk(64, 0))?)?;
    assert!(!s.compare("xPos < -40", None, 4)?.contains(64, 0));
    fs::remove_file(external)?;
    let out = s.temp.path().join("missing.csv");
    let error = s
        .cli("select")
        .args(["-q", "xPos < -40", "-o"])
        .arg(&out)
        .output()?;
    assert!(!error.status.success() && !out.exists());
    Ok(())
}

#[test]
fn cached_activity_limits_mixed_queries_without_hiding_unknown_slots() -> Result<()> {
    let s = Session::new()?;
    let tick = |x: i32, time: i64, status: &str| nbt!({"DataVersion":3465, "xPos":x, "zPos":0, "InhabitedTime":time, "Status":status});
    for pos in [Region(-1, 0), Region(0, 0)] {
        let x = pos.chunk(0).0;
        region(
            &s.world,
            pos,
            &[
                (0, tick(x, -50, "full")),
                (1, tick(x + 1, 400, "empty")),
                (2, tick(x + 2, 1200, "full")),
                (3, tick(x + 3, i64::MAX, "empty")),
                // Its position is wrong, so this slot must always be read.
                (4, tick(-88, 6, "full")),
            ],
        )?;
    }
    let expr = "InhabitedTime < 1200 AND Status = full";
    let first = s.compare(expr, None, 0)?;
    assert!(first.contains(0, 0) && first.contains(4, 0));
    assert!(!first.contains(1, 0) && !first.contains(2, 0));
    assert_eq!(s.compare(expr, None, 2)?, first);
    s.assert_headers(2)?;
    for expr in [
        "InhabitedTime >= 1200 OR Status = full",
        "!(Status = empty OR InhabitedTime >= 400)",
        "(InhabitedTime > 10 AND InhabitedTime <= 1200) OR DataVersion < 1",
        "InhabitedTime < 0 AND Palette contains stone",
        "InhabitedTime > 100 AND #Entities = 0",
        "InhabitedTime < 1200 AND Timestamp >= 0",
        "InhabitedTime < 0 OR (Status = empty AND xPos < -30)",
    ] {
        s.compare(expr, None, 2)?;
    }
    let mut scope = Selection::default();
    for x in [0, 1, 2, 4] {
        scope.set(x, 0, true);
    }
    s.compare("Status = full AND InhabitedTime >= 1200", Some(&scope), 1)?;
    // A missing entity list invalidates the slot only if it was reached.
    let reached = s.compare("#ProtoEntities = 1 OR InhabitedTime < 500", None, 0)?;
    let skipped = s.compare("InhabitedTime < 500 OR #ProtoEntities = 1", None, 2)?;
    assert!(!reached.contains(0, 0) && skipped.contains(0, 0));

    // A full scan for a literal custom status should not rewrite activity.
    // Built-in statuses can answer the same comparison from the two columns.
    let db = Connection::open(&s.db)?;
    db.execute_batch(
        "CREATE TABLE writes(x);
        CREATE TRIGGER changed AFTER UPDATE ON coordinate_checks
        BEGIN INSERT INTO writes VALUES (new.x); END;",
    )?;
    s.compare("InhabitedTime >= -50 AND Status = 'mod:unknown'", None, 0)?;
    s.compare("InhabitedTime >= -50 AND Status = full", None, 2)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM writes", [], |r| r.get::<_, i64>(0))?,
        0
    );
    // Simulate a broken activity row in a pre-status database. With a
    // valid status row the mixed expression could still prune the region.
    db.execute_batch("UPDATE coordinate_checks SET status=NULL,activity=x'00' WHERE x=0")?;
    assert_eq!(s.compare(expr, None, 1)?, first);
    assert_eq!(s.compare(expr, None, 2)?, first);
    Ok(())
}

#[test]
fn shared_status_preserves_namespaces_versions_and_exceptions() -> Result<()> {
    let s = Session::new()?;
    region(
        &s.world,
        Region(0, 0),
        &[
            (
                0,
                nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"Status":"full"}),
            ),
            (
                1,
                nbt!({"DataVersion":3465,"xPos":1,"zPos":0,"Status":"minecraft:full"}),
            ),
            (
                2,
                nbt!({"DataVersion":3465,"xPos":2,"zPos":0,"Status":"mod:custom"}),
            ),
            (
                3,
                nbt!({"DataVersion":2200,"Level":{"xPos":3,"zPos":0,"Status":"full"}}),
            ),
            (
                4,
                nbt!({"DataVersion":5116,"xPos":4,"zPos":0,"Status":"empty","status":"minecraft:full"}),
            ),
            // A record in the wrong slot must still override the cached codes.
            (
                5,
                nbt!({"DataVersion":3465,"xPos":-500,"zPos":0,"Status":"full"}),
            ),
            (6, chunk(6, 0)),
            (
                7,
                nbt!({"DataVersion":1343,"Level":{"xPos":7,"zPos":0,"Status":"full"}}),
            ),
        ],
    )?;
    s.compare("xPos = 0", None, 0)?;
    for (expr, slots, reused) in [
        ("Status = full", &[0, 1, 3, 4, 5][..], 1),
        ("Status = 'full'", &[0, 3, 5], 1),
        ("Status = 'minecraft:full'", &[1, 4], 1),
        ("Status = 'mod:custom'", &[2], 0),
        ("Status = full AND xPos < 0", &[5], 1),
        ("Status = full AND InhabitedTime = 0", &[0, 1, 3, 4, 5], 1),
    ] {
        let hits = s.compare(expr, None, reused)?;
        for x in 0..8 {
            assert_eq!(hits.contains(x, 0), slots.contains(&x), "{expr} at {x}");
        }
    }
    s.compare("!(Status = empty OR xPos > 4)", None, 1)?;
    let mut only = Selection::default();
    only.set(5, 0, true);
    assert!(s.compare("Status = full", Some(&only), 0)?.contains(5, 0));
    Ok(())
}

#[test]
fn cached_data_versions_require_exact_tags_and_follow_level_precedence() -> Result<()> {
    let s = Session::new()?;
    let old = region(
        &s.world,
        Region(-1, 0),
        &[
            (0, nbt!({"Level":{"DataVersion":100,"xPos":-32,"zPos":0}})),
            (
                1,
                nbt!({"DataVersion":1343,"Level":{"DataVersion":100,"xPos":-31,"zPos":0}}),
            ),
            (2, chunk(-30, 0)),
        ],
    )?;
    let other = region(
        &s.world,
        Region(0, 0),
        &[
            (0, chunk(0, 0)),
            (1, nbt!({"Level":{"xPos":1,"zPos":0}})),
            (
                2,
                nbt!({"DataVersion":1343i16,"Level":{"DataVersion":100,"xPos":2,"zPos":0}}),
            ),
        ],
    )?;
    let before = (fs::read(&old)?, fs::read(&other)?);
    let first = s.compare("DataVersion != 100", None, 0)?;
    assert!(!first.contains(-32, 0) && first.contains(-31, 0) && first.contains(-30, 0));
    assert!(first.contains(0, 0) && !first.contains(1, 0) && !first.contains(2, 0));
    let db = Connection::open(&s.db)?;
    let present = |x: i32| {
        db.query_row(
            "SELECT data_version IS NOT NULL FROM coordinate_checks WHERE x=?1",
            [x],
            |row| row.get::<_, bool>(0),
        )
    };
    assert!(present(-1)? && present(0)?);
    assert_eq!(s.compare("DataVersion != 100", None, 2)?, first);
    s.assert_headers(2)?;
    let inverted = s.compare("!(DataVersion = 100)", None, 2)?;
    assert!(!inverted.contains(-32, 0) && inverted.contains(1, 0) && inverted.contains(2, 0));
    // Both regions have verified stages. The short version tag uses
    // the fallback reader, which cannot prove the overlay time layout.
    s.compare("Status = full", None, 2)?;
    assert!(db.query_row(
        "SELECT activity IS NULL AND status IS NOT NULL FROM coordinate_checks WHERE x=0",
        [],
        |row| row.get::<_, bool>(0),
    )?);
    s.compare("InhabitedTime < 1200", None, 1)?;
    let legacy = s.compare("DataVersion = 100", None, 2)?;
    assert!(legacy.contains(-32, 0) && !legacy.contains(-31, 0) && !legacy.contains(2, 0));
    let mut part = Selection::default();
    part.set(-31, 0, true);
    part.set(-30, 0, true);
    let limited = s.compare("DataVersion >= 3000 AND xPos <= -30", Some(&part), 1)?;
    assert!(limited.contains(-30, 0) && !limited.contains(-31, 0));
    assert_eq!(before, (fs::read(old)?, fs::read(other)?));
    Ok(())
}

#[test]
fn legacy_versions_keep_absent_tags_distinct_from_zero_after_reopening() -> Result<()> {
    let s = Session::new()?;
    let absent = |x: i32| nbt!({"Level":{"xPos":x, "zPos":0, "InhabitedTime":15i64}});
    let old = region(
        &s.world,
        Region(-1, 0),
        &[(0, absent(-32)), (31, absent(-1))],
    )?;
    let mixed = region(
        &s.world,
        Region(0, 0),
        &[
            (0, absent(0)),
            (1, nbt!({"DataVersion":0, "Level":{"xPos":1, "zPos":0}})),
            (2, nbt!({"DataVersion":-1, "Level":{"xPos":2, "zPos":0}})),
            (3, nbt!({"DataVersion":"0", "Level":{"xPos":3, "zPos":0}})),
            (4, nbt!({"DataVersion":3465, "xPos":4, "zPos":0})),
        ],
    )?;
    let before = (fs::read(&old)?, fs::read(&mixed)?);
    s.compare("xPos >= 0", None, 0)?;
    let eq = s.compare("DataVersion = 0", None, 2)?;
    assert!(eq.contains(1, 0) && !eq.contains(3, 0) && !eq.contains(-1, 0));
    let ne = s.compare("DataVersion != 0", None, 2)?;
    assert!(ne.contains(2, 0) && ne.contains(4, 0) && !ne.contains(-32, 0) && !ne.contains(0, 0));
    let neg = s.compare("!(DataVersion != 0)", None, 2)?;
    assert!(neg.contains(-1, 0) && neg.contains(0, 0) && neg.contains(3, 0) && !neg.contains(4, 0));
    let mut part = Selection::default();
    for x in [-1, 0, 1, 2, 3] {
        part.set(x, 0, true);
    }
    s.compare("DataVersion < 1 OR xPos = 0", Some(&part), 2)?;
    let db = Connection::open(&s.db)?;
    db.execute(
        "UPDATE coordinate_checks SET data_version=substr(data_version,1,35) WHERE x=0",
        [],
    )?;
    assert_eq!(s.compare("DataVersion = 0", None, 1)?, eq);
    assert_eq!(s.compare("DataVersion = 0", None, 2)?, eq);
    assert_eq!(before, (fs::read(old)?, fs::read(mixed)?));
    Ok(())
}

#[test]
fn version_cache_migrates_and_repairs_only_the_damaged_region() -> Result<()> {
    let s = Session::new()?;
    for (x, version) in [(-32, 3465), (0, 4189)] {
        region(
            &s.world,
            Region(x / 32, 0),
            &[(
                0,
                nbt!({"DataVersion":version, "xPos":x, "zPos":0, "Status":"full"}),
            )],
        )?;
    }
    s.compare("Status = full", None, 0)?;
    let query = "DataVersion >= 4000";
    let expected = s.compare(query, None, 2)?;
    assert!(!expected.contains(-32, 0) && expected.contains(0, 0));
    let db = Connection::open(&s.db)?;
    db.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN data_version")?;
    s.compare("Status = full", None, 2)?;
    assert_eq!(s.compare(query, None, 0)?, expected);
    s.assert_headers(2)?;
    for damage in [
        "(SELECT data_version FROM coordinate_checks WHERE x=-1)",
        "activity",
        "status",
        "substr(data_version,1,33)",
        "NULL",
    ] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET data_version={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare(query, None, 1)?, expected);
        assert_eq!(s.compare(query, None, 2)?, expected);
        s.compare("Status = full AND InhabitedTime = 0", None, 2)?;
    }
    Ok(())
}

#[test]
fn stage_cache_migrates_and_recovers_without_losing_activity() -> Result<()> {
    let s = Session::new()?;
    for x in [-32, 0] {
        let status = if x == 0 { "full" } else { "empty" };
        region(
            &s.world,
            Region(x / 32, 0),
            &[(
                0,
                nbt!({"DataVersion":3465,"xPos":x,"zPos":0,"Status":status,"InhabitedTime":50i64}),
            )],
        )?;
    }
    let query = "Status = full";
    let wanted = s.compare(query, None, 0)?;
    assert!(wanted.contains(0, 0) && !wanted.contains(-32, 0));
    assert_eq!(s.compare(query, None, 2)?, wanted);
    let db = Connection::open(&s.db)?;
    db.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN status")?;
    s.compare("InhabitedTime = 50", None, 2)?;
    assert_eq!(s.compare(query, None, 0)?, wanted);
    assert!(
        db.execute("UPDATE coordinate_checks SET status=42", [])
            .is_err()
    );
    for damage in [
        "(SELECT status FROM coordinate_checks WHERE x=-1)",
        "substr(status,1,33)",
        "activity",
        "NULL",
        "x'2a'",
    ] {
        db.execute_batch(&format!(
            "UPDATE coordinate_checks SET status={damage} WHERE x=0"
        ))?;
        assert_eq!(s.compare(query, None, 1)?, wanted);
        assert_eq!(s.compare(query, None, 2)?, wanted);
        s.compare("InhabitedTime = 50", None, 2)?;
    }
    Ok(())
}

#[test]
fn timestamp_plans_keep_list_order_and_skip_only_decided_payloads() -> Result<()> {
    let s = Session::new()?;
    let pos = Region(-1, 0);
    let dir = s.world.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join(pos.name()))?;
    // Write out of slot order. One payload is deliberately unreadable and
    // the legacy spawn chunk has an unavailable entity list.
    writer.push(1023, i32::MIN as u32, &encode(b"invalid NBT")?)?;
    writer.push(0, 0, &mca_selector::fixture::chunk(-32, 0, true)?)?;
    let spawn = nbt!({"DataVersion":2567,"Level":{
        "xPos":-1,"zPos":1,"Status":"spawn",
        "Entities":fastnbt::LongArray::new(vec![]),
        "Sections":[{"Y":0i8,"Palette":[{"Name":"minecraft:stone"}]}]
    }});
    writer.push(63, 7, &encode(&fastnbt::to_bytes(&spawn)?)?)?;
    writer.finish()?;

    for (expr, slots) in [
        ("Timestamp = -2147483648", &[1023][..]),
        ("Timestamp >= 0 AND Palette contains stone", &[0, 63]),
        ("Palette contains stone AND Timestamp = 7", &[63]),
        ("Timestamp < 0 OR Biome contains plains", &[0, 1023]),
        ("Timestamp = 7 OR (#Entities > 0 AND Timestamp = 0)", &[63]),
        ("Timestamp = 7 AND (#Entities > 0 OR Timestamp = 7)", &[]),
        ("Timestamp = 7 AND (Timestamp = 7 OR #Entities > 0)", &[63]),
    ] {
        let mut expected = Selection::default();
        for &slot in slots {
            let (x, z) = pos.chunk(slot);
            expected.set(x, z, true);
        }
        assert_eq!(s.compare(expr, None, 0)?, expected, "{expr}");
        s.assert_headers(0)?;
    }
    // Widen the timestamp range but exclude the unreadable slot by scope.
    let mut scope = Selection::default();
    scope.set(-1, 1, true);
    scope.set(-32, 2, true); // vacant
    let expr = "Timestamp <= 7 AND Palette contains stone";
    let limited = s.compare(expr, Some(&scope), 0)?;
    scope.set(-32, 2, false);
    assert_eq!(limited, scope);
    assert!(!s.db.exists());
    let csv = s.temp.path().join("bad.csv");
    let result = s
        .cli("select")
        .args(["-q", "Timestamp < 0 AND Palette contains stone", "-o"])
        .arg(&csv)
        .output()?;
    assert!(!result.status.success());
    assert!(!csv.exists());
    Ok(())
}

#[test]
fn timestamp_queries_learn_only_regions_read_in_full_and_use_live_signed_headers() -> Result<()> {
    let s = Session::new()?;
    let dir = s.world.join("region");
    fs::create_dir_all(&dir)?;
    let path = dir.join("r.0.0.mca");
    let mut writer = Writer::create(&path)?;
    for (slot, stamp) in [(0, i32::MIN), (63, -1), (64, 0), (1023, i32::MAX)] {
        let (x, z) = Region(0, 0).chunk(slot);
        writer.push(
            slot,
            stamp as u32,
            &encode(&fastnbt::to_bytes(&chunk(x, z))?)?,
        )?;
    }
    writer.finish()?;
    // The first predicate skips half the slots. A subsequent, wider
    // query needs the original values, including at the signed extremes.
    let positive = "Timestamp >= 0 AND InhabitedTime = 100";
    let subset = s.compare(positive, None, 0)?;
    assert!(subset.contains(0, 2) && subset.contains(31, 31));
    assert!(!subset.contains(0, 0) && !subset.contains(31, 1));
    let full = "Timestamp >= -2147483648 AND InhabitedTime = 100";
    let all = s.compare(full, None, 0)?;
    s.assert_headers(0)?;
    assert!(all.contains(0, 0) && all.contains(31, 1));
    assert_eq!(s.compare(positive, None, 1)?, subset);
    s.assert_headers(1)?;
    // The header and activity alone cannot resolve any of these slots.
    s.compare(
        "Timestamp >= -2147483648 AND InhabitedTime = 100 AND Palette contains stone",
        None,
        0,
    )?;
    s.assert_headers(1)?;
    for expr in [
        full,
        "Timestamp = -1 OR InhabitedTime < 100",
        "!(Timestamp >= 0 OR xPos > 0)",
        "Timestamp != 2147483647 AND zPos > 0",
        "(DataVersion > 0 AND Timestamp < 0) OR (Timestamp = 0 AND Status != full)",
        "Timestamp < 0 AND (InhabitedTime = 100 OR #ProtoEntities > 0)",
    ] {
        s.compare(expr, None, 1)?;
    }
    let mut scope = Selection::default();
    scope.set(0, 0, true);
    scope.set(0, 2, true);
    let limited = s.compare(positive, Some(&scope), 1)?;
    assert!(limited.contains(0, 2) && !limited.contains(31, 31));

    let mut bytes = fs::read(&path)?;
    bytes[4096..4100].copy_from_slice(&17_i32.to_be_bytes());
    fs::write(&path, bytes)?;
    let changed = s.compare(full, None, 0)?;
    assert_eq!(changed, all);
    assert!(s.compare(positive, None, 1)?.contains(0, 0));
    Ok(())
}

#[test]
fn first_timestamp_scan_rechecks_predicted_hits_and_misses_before_publication() -> Result<()> {
    let s = Session::new()?;
    let dir = s.world.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    // The two stored positions are reversed across a mask word boundary.
    // The third record lacks X and the fourth is genuinely aligned.
    for (slot, value) in [
        (63, chunk(0, 2)),
        (64, chunk(31, 1)),
        (96, nbt!({"DataVersion":3465,"zPos":3})),
        (128, chunk(0, 4)),
    ] {
        writer.push(slot, u32::MAX, &encode(&fastnbt::to_bytes(&value)?)?)?;
    }
    // A skipped external record must not be opened or certified.
    writer.push(1023, 0, &[0, 0, 0, 1, 131])?;
    writer.finish()?;
    let expr = "Timestamp < 0 AND (xPos = 0 OR (xPos = 1 AND InhabitedTime > 100))";
    let partial = s.compare(expr, None, 0)?;
    assert!(partial.contains(31, 1) && partial.contains(0, 4));
    assert!(!partial.contains(0, 2) && !partial.contains(0, 3));
    let positive = s.compare("Timestamp = 0 OR xPos = 0", None, 0)?;
    assert!(positive.contains(31, 31) && positive.contains(31, 1));
    assert!(!positive.contains(0, 2) && !positive.contains(0, 3));
    let output = s.temp.path().join("missing.csv");
    let full = "Timestamp <= 0 AND (xPos = 0 OR (xPos = 1 AND InhabitedTime > 100))";
    let result = s
        .cli("select")
        .args(["-q", full, "-o"])
        .arg(&output)
        .output()?;
    assert!(!result.status.success() && !output.exists());
    fs::write(dir.join("c.31.31.mcc"), fastnbt::to_bytes(&chunk(0, 0))?)?;
    let all = s.compare(full, None, 0)?;
    s.assert_headers(0)?;
    assert!(all.contains(31, 1) && all.contains(0, 4) && all.contains(31, 31));
    assert!(!all.contains(0, 2) && !all.contains(0, 3));
    assert_eq!(s.compare(expr, None, 1)?, partial);
    assert_eq!(s.compare(full, None, 1)?, all);
    Ok(())
}

#[test]
fn stored_activity_rechecks_misplaced_and_external_neighbors() -> Result<()> {
    let s = Session::new()?;
    let dir = s.world.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 3, &encode(&fastnbt::to_bytes(&chunk(0, 0))?)?)?;
    // A wrong position and a live external file are both outside the proof.
    writer.push(1, 3, &encode(&fastnbt::to_bytes(&chunk(-2, 0))?)?)?;
    writer.push(2, 3, &[0, 0, 0, 1, 131])?;
    writer.finish()?;
    let external = dir.join("c.2.0.mcc");
    fs::write(&external, fastnbt::to_bytes(&chunk(2, 0))?)?;
    let expr = "InhabitedTime >= 100 AND xPos < 3";
    let first = s.compare(expr, None, 0)?;
    assert!(first.contains(0, 0) && first.contains(1, 0) && first.contains(2, 0));
    let with_header = "Timestamp = 3 AND (xPos < 0 OR InhabitedTime < 100)";
    let original = s.compare(with_header, None, 1)?;
    assert!(!original.contains(0, 0) && original.contains(1, 0) && !original.contains(2, 0));
    assert!(!s.compare("Status = full", None, 1)?.contains(2, 0));
    let changed =
        nbt!({"DataVersion":3465, "xPos":2, "zPos":0, "InhabitedTime":7i64, "Status":"full"});
    fs::write(&external, fastnbt::to_bytes(&changed)?)?;
    let updated = s.compare(with_header, None, 1)?;
    assert!(!updated.contains(0, 0) && updated.contains(1, 0) && updated.contains(2, 0));
    let stages = s.compare("Status = full AND InhabitedTime < 100", None, 1)?;
    assert!(stages.contains(2, 0) && !stages.contains(0, 0) && !stages.contains(1, 0));
    let after = s.compare(expr, None, 1)?;
    assert!(after.contains(0, 0) && after.contains(1, 0) && !after.contains(2, 0));
    let again = s.compare("InhabitedTime >= 100 AND xPos < 0", None, 1)?;
    assert!(!again.contains(0, 0) && again.contains(1, 0) && !again.contains(2, 0));
    Ok(())
}

#[test]
fn first_coordinate_scan_preserves_activity_for_the_next_process() -> Result<()> {
    let s = Session::new()?;
    let west = Region(-1, 0);
    let east = Region(0, 0);
    region(
        &s.world,
        west,
        &[
            (
                0,
                nbt!({"DataVersion":1343, "Level":{"xPos":-32, "zPos":0,"InhabitedTime":-14i32}}),
            ),
            (
                1,
                nbt!({"DataVersion":3465, "xPos":-31, "zPos":0,"InhabitedTime":i64::MAX}),
            ),
            // The region name does not describe this record.
            (
                2,
                nbt!({"DataVersion":3465, "xPos":45, "zPos":0, "InhabitedTime":60i64}),
            ),
            (3, nbt!({"DataVersion":3465,"zPos":0})),
        ],
    )?;
    region(&s.world, east, &[(0, chunk(0, 0)), (1, chunk(1, 0))])?;
    let mut scope = Selection::default();
    scope.set_mask(west, mca_selector::selection::Mask::FULL);
    scope.set(1, 0, true);
    // Both outcomes must come from stored fields. The two exceptional
    // slots are inside the physical area but must be removed from its hits.
    let inside = s.compare("xPos < 0 AND zPos = 0", Some(&scope), 0)?;
    assert!(inside.contains(-32, 0) && inside.contains(-31, 0));
    assert!(!inside.contains(-30, 0) && !inside.contains(-29, 0));
    assert!(s.cli("clear-cache").output()?.status.success());
    fs::remove_file(s.temp.path().join("scope.csv"))?;
    let cold = s.compare("xPos >= 0 AND zPos = 0", Some(&scope), 0)?;
    assert!(cold.contains(-30, 0) && cold.contains(1, 0));
    assert!(!cold.contains(-29, 0) && !cold.contains(0, 0));
    let expr = "InhabitedTime < 80";
    let ticks = s.compare(expr, None, 1)?;
    s.assert_headers(1)?;
    assert!(ticks.contains(-32, 0) && ticks.contains(-30, 0) && ticks.contains(-29, 0));
    assert!(!ticks.contains(-31, 0) && !ticks.contains(1, 0));
    assert_eq!(s.compare(expr, None, 2)?, ticks);
    Ok(())
}

#[test]
fn activity_scans_reuse_values_across_launches_and_repair_only_complete_rows() -> Result<()> {
    let s = Session::new()?;
    let west = Region(-1, 0);
    let east = Region(0, 0);
    let ticks = |x: i32, time: i64| {
        nbt!({
            "DataVersion": 3465, "xPos": x, "zPos": 0, "InhabitedTime": time
        })
    };
    region(
        &s.world,
        west,
        &[(0, ticks(-32, -5)), (1, ticks(-31, i64::MAX))],
    )?;
    let file = region(&s.world, east, &[(0, chunk(0, 0)), (1, ticks(1, 6000))])?;
    let mut limit = Selection::default();
    limit.set(-32, 0, true);
    limit.set_mask(east, mca_selector::selection::Mask::FULL);
    let query = "InhabitedTime < 1200";
    s.compare(query, Some(&limit), 0)?;
    let db = Connection::open(&s.db)?;
    let rows = || -> Result<i64> {
        Ok(db.query_row(
            "SELECT count(*) FROM coordinate_checks WHERE activity IS NOT NULL",
            [],
            |row| row.get(0),
        )?)
    };
    assert_eq!(rows()?, 1);
    let first = s.compare(query, None, 1)?;
    assert!(first.contains(-32, 0) && first.contains(0, 0));
    assert!(!first.contains(-31, 0) && !first.contains(1, 0));
    assert_eq!(rows()?, 2);
    let hits = s.compare("InhabitedTime > 5000 AND xPos < 1", None, 2)?;
    assert!(hits.contains(-31, 0) && !hits.contains(1, 0));
    s.assert_headers(2)?;

    // Each new process validates the file stamp and the cached bytes.
    db.execute_batch("UPDATE coordinate_checks SET activity=x'00' WHERE x=0")?;
    assert_eq!(s.compare(query, None, 1)?, first);
    assert_eq!(s.compare(query, None, 2)?, first);
    let replacement = region(
        &s.temp.path().join("new"),
        east,
        &[(0, ticks(0, 7000)), (1, chunk(1, 0))],
    )?;
    fs::copy(replacement, file)?;
    let changed = s.compare(query, None, 1)?;
    assert!(!changed.contains(0, 0) && changed.contains(1, 0));
    assert_eq!(s.compare(query, None, 2)?, changed);
    Ok(())
}

#[test]
fn rendered_activity_survives_sparse_limits_and_rejects_damaged_or_stale_rows() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles};
    let s = Session::new()?;
    let a = Region(-1, 0);
    let b = Region(0, 0);
    let file = region(
        &s.world,
        a,
        &[
            (
                0,
                nbt!({"DataVersion":1343,"Level":{"xPos":-32,"zPos":0,"InhabitedTime":-9i32,"LastUpdate":91}}),
            ),
            (
                31,
                nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"InhabitedTime": i64::MAX}),
            ),
            (1023, nbt!({"DataVersion":3465,"xPos":-1,"zPos":31})),
        ],
    )?;
    region(&s.world, b, &[(0, chunk(0, 0)), (993, chunk(1, 31))])?;

    // Migrate a database written before activity was recorded. An existing
    // coordinate proof alone must not answer the first activity filter.
    s.compare("xPos > -5", None, 0)?;
    Connection::open(&s.db)?.execute_batch("ALTER TABLE coordinate_checks DROP COLUMN activity")?;
    let expr = "InhabitedTime < 1";
    let reference = s.compare(expr, None, 0)?;
    assert!(reference.contains(-32, 0) && reference.contains(-1, 31));
    assert!(!reference.contains(-1, 0) && !reference.contains(1, 31));
    assert_eq!(s.compare(expr, None, 2)?, reference);
    // The filter itself repopulates complete rows. Clear them to exercise
    // tile-only learning independently, including the old schema.
    Connection::open(&s.db)?.execute_batch(
        "ALTER TABLE coordinate_checks DROP COLUMN activity;
         ALTER TABLE coordinate_checks DROP COLUMN last_update",
    )?;
    let tiles = Tiles::open(&s.world, &s.db, Display::default())?;
    tiles.preview_at(a, None, 16)?;
    let mut within = Selection::default();
    within.set(-32, 0, true);
    assert_eq!(s.total("LastUpdate", Some(&within), 1)?, 91);
    assert_eq!(s.compare(expr, None, 1)?, reference);
    Connection::open(&s.db)?
        .execute_batch("UPDATE coordinate_checks SET activity=NULL WHERE x=0")?;
    tiles.preview_at(b, None, 16)?;
    assert_eq!(s.compare(expr, None, 2)?, reference);
    assert_eq!(s.total("LastUpdate", None, 2)?, 91);
    assert!(s.compare("LastUpdate = 91", None, 2)?.contains(-32, 0));
    s.assert_headers(2)?;
    let mut omit = Selection {
        inverted: true,
        ..Selection::default()
    };
    omit.set(-32, 0, false);
    let mixed = "!(zPos > 0 OR InhabitedTime <= 500) OR xPos = 1";
    let hits = s.compare(mixed, Some(&omit), 2)?;
    assert!(hits.contains(-1, 0) && hits.contains(1, 31) && !hits.contains(-32, 0));
    s.compare(
        "Rectangle contains -32;0;0;3 AND InhabitedTime > 0",
        None,
        2,
    )?;
    s.compare("InhabitedTime < 500 AND Status = full", None, 2)?;

    let db = Connection::open(&s.db)?;
    db.execute_batch("UPDATE coordinate_checks SET activity=(SELECT activity FROM coordinate_checks WHERE x=0) WHERE x=-1")?;
    assert_eq!(s.compare(expr, None, 1)?, reference);
    // The last query repaired the transplanted row. Damage the other
    // one, then both, and check that valid rows keep being used.
    db.execute_batch("UPDATE coordinate_checks SET activity=substr(activity,1,33) WHERE x=0")?;
    assert_eq!(s.compare(expr, None, 1)?, reference);
    db.execute_batch("UPDATE coordinate_checks SET activity=substr(activity,1,33)")?;
    assert_eq!(s.compare(expr, None, 0)?, reference);
    // Activity corruption must leave the independent coordinate check intact.
    s.compare("xPos < 1", None, 2)?;
    db.execute_batch("UPDATE coordinate_checks SET activity=NULL")?;
    tiles.tile(a)?;
    tiles.tile(b)?;
    assert_eq!(s.compare(expr, None, 2)?, reference);
    let old = file.metadata()?;
    std::thread::sleep(std::time::Duration::from_millis(25));
    let updated = region(
        &s.temp.path().join("changed"),
        a,
        &[
            (0, chunk(-32, 0)),
            (31, chunk(-1, 0)),
            (1023, chunk(-1, 31)),
        ],
    )?;
    fs::copy(updated, &file)?;
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(old.modified()?)?;
    assert_eq!(old.len(), file.metadata()?.len());
    let after = s.compare(expr, None, 1)?;
    assert!(!after.contains(-32, 0) && !after.contains(-1, 31));
    assert!(s.cli("clear-cache").output()?.status.success());
    assert_eq!(s.compare(expr, None, 0)?, after);
    Ok(())
}

#[test]
fn render_cache_rechecks_restored_timestamps_and_ignores_a_broken_coordinate_table() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles};
    let s = Session::new()?;
    let pos = Region(0, 0);
    let file = region(&s.world, pos, &[(0, chunk(0, 0))])?;
    fs::create_dir_all(s.db.parent().unwrap())?;
    let tiles = Tiles::open(&s.world, &s.db, Display::default())?;
    let pixels = tiles.tile(pos)?;
    let db = Connection::open(&s.db)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM coordinate_checks", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    let old = file.metadata()?;
    std::thread::sleep(std::time::Duration::from_millis(25));
    let changed = region(&s.temp.path().join("other"), pos, &[(0, chunk(-44, 0))])?;
    fs::copy(changed, &file)?;
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(old.modified()?)?;
    assert_eq!(old.len(), file.metadata()?.len());
    assert_eq!(old.modified()?, file.metadata()?.modified()?);
    let hits = s.compare("xPos < 0", None, 0)?;
    assert!(hits.contains(0, 0));

    // Bad optional cache data cannot suppress rendering or create a hit.
    db.execute_batch("DROP TABLE coordinate_checks; CREATE TABLE coordinate_checks(bad TEXT); DELETE FROM tiles;")?;
    assert_eq!(pixels, tiles.tile(pos)?);
    assert_eq!(hits, s.compare("xPos < 0", None, 0)?);
    Ok(())
}

#[test]
fn rendering_never_promotes_incomplete_or_invalid_query_data() -> Result<()> {
    use mca_selector::tiles::{Display, Tiles};
    let s = Session::new()?;
    let pos = Region(0, 0);
    // The map can ignore a non-string generation status in a chunk
    // without sections. A stored-coordinate query must still reject it.
    region(
        &s.world,
        pos,
        &[
            (0, chunk(0, 0)),
            (
                1,
                nbt!({"DataVersion":3465, "xPos":1, "zPos":0, "Status":7}),
            ),
        ],
    )?;
    region(
        &s.world,
        Region(1, 0),
        &[(0, nbt!({"DataVersion":3465, "xPos":32i64, "zPos":0}))],
    )?;
    let mut writer = Writer::create(&s.world.join("region/r.2.0.mca"))?;
    writer.push(0, 7, &encode(&fastnbt::to_bytes(&chunk(64, 0))?)?)?;
    writer.push(1, 7, &[0, 0, 0, 2, 1, 0])?;
    writer.finish()?;
    fs::create_dir_all(s.db.parent().unwrap())?;
    let tiles = Tiles::open(&s.world, &s.db, Display::default())?;
    tiles.tile(pos)?;
    tiles.tile(Region(1, 0))?;
    assert!(tiles.preview_at(Region(2, 0), None, 16)?.1.is_some());
    let db = Connection::open(&s.db)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM coordinate_checks", [], |r| r
            .get::<_, u32>(0))?,
        0
    );
    let out = s.temp.path().join("invalid.csv");
    let mut limit = Selection::default();
    limit.set(0, 0, true);
    limit.set(1, 0, true);
    let scope = s.temp.path().join("limit.csv");
    limit.save_csv(&scope, &Default::default())?;
    let result = s
        .cli("select")
        .args(["-q", "xPos >= 0", "-s"])
        .arg(scope)
        .arg("-o")
        .arg(&out)
        .output()?;
    assert!(!result.status.success() && !out.exists());
    Ok(())
}

#[test]
fn restored_mtime_and_external_edits_cannot_reuse_stale_coordinates() -> Result<()> {
    let s = Session::new()?;
    let file = region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    region(&s.world, Region(1, 0), &[(0, chunk(32, 0))])?;
    let dir = s.world.join("region");
    let mut writer = Writer::create(&dir.join("r.2.0.mca"))?;
    writer.push(0, 7, &[0, 0, 0, 1, 131])?;
    writer.finish()?;
    let external = dir.join("c.64.0.mcc");
    fs::write(&external, fastnbt::to_bytes(&chunk(64, 0))?)?;
    s.compare("xPos >= 0", None, 0)?;
    s.compare("xPos < 0", None, 2)?;
    let old = file.metadata()?;
    std::thread::sleep(std::time::Duration::from_millis(25));
    let substitute = region(
        &s.temp.path().join("other"),
        Region(0, 0),
        &[(0, chunk(-75, 0))],
    )?;
    fs::copy(substitute, &file)?;
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(old.modified()?)?;
    assert_eq!(old.len(), file.metadata()?.len());
    assert_eq!(old.modified()?, file.metadata()?.modified()?);
    fs::write(&external, fastnbt::to_bytes(&chunk(-76, 0))?)?;
    let negative = s.compare("xPos < 0", None, 1)?;
    assert!(negative.contains(0, 0) && negative.contains(64, 0));
    fs::remove_file(external)?;
    let output = s.temp.path().join("failed.csv");
    assert!(
        !s.cli("select")
            .args(["-q", "xPos = 0", "-o"])
            .arg(&output)
            .output()?
            .status
            .success()
    );
    assert!(!output.exists());
    Ok(())
}

#[test]
fn corrupted_or_locked_database_is_a_cache_miss() -> Result<()> {
    let s = Session::new()?;
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    region(&s.world, Region(1, 0), &[(0, chunk(32, 0))])?;
    s.compare("xPos >= 0", None, 0)?;
    let conn = Connection::open(&s.db)?;
    assert_eq!(conn.execute("UPDATE coordinate_checks SET token=(SELECT token FROM coordinate_checks WHERE x=1) WHERE x=0",[])?,1);
    conn.execute_batch("BEGIN IMMEDIATE")?;
    // A read-only connection can reuse the valid entry but the attempted
    // repair cannot acquire a write lock and must leave both rows alone.
    s.compare("zPos = 0", None, 1)?;
    s.compare("InhabitedTime < 1200", None, 1)?;
    conn.execute_batch("ROLLBACK")?;
    s.compare("zPos = 0", None, 1)?;
    s.compare("zPos = 0", None, 2)?;
    s.compare("InhabitedTime < 1200", None, 2)?;
    drop(conn);
    fs::write(&s.db, b"damaged database")?;
    s.compare("xPos = 32", None, 0)?;
    Ok(())
}

#[test]
fn failed_scan_cannot_publish_a_partially_verified_batch() -> Result<()> {
    let s = Session::new()?;
    region(&s.world, Region(0, 0), &[(0, chunk(0, 0))])?;
    let bad = s.world.join("region/r.1.0.mca");
    let mut writer = Writer::create(&bad)?;
    writer.push(0, 7, &[0, 0, 0, 3, 2, 0, 0])?;
    writer.finish()?;
    let output = s.temp.path().join("bad.csv");
    for query in ["xPos >= 0", "InhabitedTime < 1200"] {
        assert!(
            !s.cli("select")
                .args(["-q", query, "-o"])
                .arg(&output)
                .output()?
                .status
                .success()
        );
        assert!(!output.exists());
    }
    fs::remove_file(bad)?;
    s.compare("xPos >= 0", None, 0)?;
    s.compare("xPos >= 0", None, 1)?;
    s.compare("InhabitedTime < 1200", None, 1)?;
    Ok(())
}
