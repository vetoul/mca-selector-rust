use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    overlay::{Metric, Overlay, Statistics},
    query::Progress,
    region::{Writer, encode},
    selection::Selection,
    world::World,
};
use std::{fs, process::Command};

#[test]
fn sums_are_exact_signed_and_skip_invalid_unselected_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    for x in [-1, 0, 1] {
        let mut out = Writer::create(&dir.join(format!("r.{x}.0.mca")))?;
        let tag =
            nbt!({"DataVersion":3465, "InhabitedTime":i64::MAX,"score":-8i64,"xPos":x*32,"zPos":0});
        out.push(0, 2024, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        out.push(1, 2025, &encode(b"invalid nbt")?)?;
        out.finish()?;
    }
    let w = World::open(tmp.path())?;
    let mut sel = Selection::default();
    for x in [-32, 0, 32] {
        sel.set(x, 0, true);
    }
    let overlay = Overlay::preset(Metric::InhabitedTime);
    let progress = Progress::default();
    assert_eq!(
        overlay.statistics(&w, &sel, Some(&progress))?,
        Statistics {
            sum: 3 * i128::from(i64::MAX),
            min: i64::MAX,
            max: i64::MAX,
            count: 3
        }
    );
    assert_eq!(progress.completed(), 3);
    let mut inverted = Selection {
        inverted: true,
        ..Default::default()
    };
    for x in [-31, 1, 33] {
        inverted.set(x, 0, false);
    }
    for metric in [
        Overlay::preset(Metric::Script).with_data(r#"region.getLong("score")"#)?,
        Overlay::preset(Metric::Path).with_data("region/score")?,
    ] {
        assert_eq!(
            metric.statistics(&w, &inverted, None)?,
            Statistics {
                sum: -24,
                min: -8,
                max: -8,
                count: 3
            }
        );
    }
    let empty = Selection::default();
    assert_eq!(overlay.statistics(&w, &empty, None)?, Statistics::default());
    progress.cancel();
    assert!(overlay.statistics(&w, &sel, Some(&progress)).is_err());
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    assert!(overlay.statistics(&w, &all, None).is_err());
    assert_eq!(
        Overlay::preset(Metric::Timestamp)
            .statistics(&w, &all, None)?
            .sum,
        3 * (2024 + 2025)
    );
    let csv = tmp.path().join("choose.csv");
    sel.write(fs::File::create(&csv)?)?;
    for (metric, want) in [
        ("InhabitedTime", 3 * i128::from(i64::MAX)),
        ("Timestamp", 3 * 2024),
        ("DataVersion", 3 * 3465),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .args(["-m", "sum", "--overlay-type", metric, "--selection"])
            .arg(&csv)
            .arg("--world")
            .arg(tmp.path())
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(String::from_utf8(result.stdout)?.trim(), want.to_string());
    }
    Ok(())
}
