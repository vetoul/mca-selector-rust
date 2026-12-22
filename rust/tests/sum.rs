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

#[test]
fn sparse_totals_read_only_selected_slots_across_reordered_layers() -> Result<()> {
    use mca_selector::region::encode_as;
    let tmp = tempfile::tempdir()?;
    for (layer, order) in [
        ("region", [3, 40, 400, 1023]),
        ("entities", [1023, 400, 40, 3]),
        ("poi", [400, 3, 40, 1023]),
    ] {
        let dir = tmp.path().join(layer);
        fs::create_dir(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        for i in order {
            if i == 40 {
                writer.push(i, 0, &encode(b"unselected invalid NBT")?)?;
                continue;
            }
            let value = i as i32;
            let tag = match layer {
                "region" => {
                    nbt!({"DataVersion":3465, "xPos":value % 32, "zPos":value / 32, "score":value})
                }
                "entities" => nbt!({"Entities":[{"id":"minecraft:pig"}], "score":value * 2}),
                _ => nbt!({"Sections":{}, "score":value * 3}),
            };
            writer.push(i, 0, &encode_as(&fastnbt::to_bytes(&tag)?, 3)?)?;
        }
        writer.finish()?;
    }
    let world = World::open(tmp.path())?;
    let mut selection = Selection::default();
    for i in [3, 400, 1023] {
        selection.set(i % 32, i / 32, true);
    }
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    for (overlay, total) in [
        (Overlay::preset(Metric::Entities), 3),
        (
            Overlay::preset(Metric::Path).with_data("poi/score")?,
            3 * 1426,
        ),
        (
            Overlay::preset(Metric::Script).with_data(
                r#"region.getInt("score") + entities.getInt("score") + poi.getInt("score")"#,
            )?,
            6 * 1426,
        ),
    ] {
        let stats = overlay.statistics(&world, &selection, None)?;
        assert_eq!((stats.count, stats.sum), (3, total));
        assert!(overlay.statistics(&world, &all, None).is_err());
    }
    Ok(())
}
