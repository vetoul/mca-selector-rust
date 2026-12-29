use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    overlay::{Metric, Overlay, Statistics},
    query::Progress,
    region::{Writer, encode},
    selection::{Region, Selection},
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
    // The three damaged slots are outside the limit. A script visits
    // all other selected slots and contributes zero for missing terrain,
    // whereas an NBT path reports only the three present samples.
    let script = Overlay::preset(Metric::Script).with_data(r#"region.getLong("score")"#)?;
    let path = Overlay::preset(Metric::Path).with_data("region/score")?;
    assert_eq!(
        script.statistics(&w, &inverted, None)?,
        Statistics {
            sum: -24,
            min: -8,
            max: 0,
            count: 3 * 1023
        }
    );
    assert_eq!(
        path.statistics(&w, &inverted, None)?,
        Statistics {
            sum: -24,
            min: -8,
            max: -8,
            count: 3
        }
    );
    let empty = Selection::default();
    assert_eq!(overlay.statistics(&w, &empty, None)?, Statistics::default());
    progress.cancel();
    assert!(overlay.statistics(&w, &sel, Some(&progress)).is_err());
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    assert!(overlay.statistics(&w, &all, None).is_err());
    assert!(script.statistics(&w, &all, None).is_err());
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
fn sums_cover_selected_records_once_even_when_terrain_is_absent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    for layer in ["region", "entities", "poi"] {
        fs::create_dir(root.join(layer))?;
    }
    for (layer, rx, slot, score) in [
        ("region", 0, 0, 19),
        ("entities", 0, 1, 5),
        ("poi", 0, 2, 7),
        ("entities", -1, 31, 11),
        ("poi", -1, 31, 13),
        ("poi", 1, 2, 17),
    ] {
        let path = root.join(layer).join(format!("r.{rx}.0.mca"));
        let mut out = Writer::create(&path)?;
        let tag = nbt!({"DataVersion":3465, "score":score, "Entities":[{"id":"minecraft:pig"}]});
        out.push(slot, 0, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        if layer == "poi" && rx == 1 {
            out.push(3, 0, &encode(b"invalid POI")?)?;
        }
        out.finish()?;
    }
    let world = World::open(root)?;
    let mut selected = Selection::default();
    for x in [-1, 0, 1, 2, 3, 34, 99] {
        selected.set(x, 0, true);
    }
    let mut inverted = Selection {
        inverted: true,
        ..Default::default()
    };
    inverted.set(35, 0, false);
    let script = Overlay::preset(Metric::Script).with_data(
        r#"(region?.getInt("score") ?? 0) + (entities?.getInt("score") ?? 0) + (poi?.getInt("score") ?? 0)"#,
    )?;
    let poi = Overlay::preset(Metric::Path).with_data("poi/score")?;
    let entities = Overlay::preset(Metric::Entities);
    for (selection, slots) in [(&selected, 6), (&inverted, 3071)] {
        for (overlay, count, sum, min, max) in [
            (&script, slots, 72, 0, 24),
            (&poi, 4, 37, 0, 17),
            (&entities, 3, 2, 0, 1),
            (
                &Overlay::preset(Metric::Path).with_data("region/score")?,
                1,
                19,
                19,
                19,
            ),
            (
                &Overlay::preset(Metric::Path).with_data("entities/score")?,
                3,
                16,
                0,
                11,
            ),
        ] {
            let progress = Progress::default();
            let stats = overlay.statistics(&world, selection, Some(&progress))?;
            assert_eq!(
                stats,
                Statistics {
                    count,
                    sum,
                    min,
                    max
                }
            );
            assert_eq!(progress.completed(), progress.total_regions());
        }
    }
    // Map sampling still runs native scripts on generated terrain only.
    assert_eq!(script.read(root, Region(0, 0))?[1], 0);
    let count = Overlay::preset(Metric::Script).with_data("if data.selected() { 1 } else { 0 }")?;
    assert_eq!(count.statistics(&world, &selected, None)?.sum, 6);
    assert_eq!(count.statistics(&world, &inverted, None)?.sum, 3071);
    assert_eq!(count.whole_dimension_statistics(&world, None)?.sum, 1);
    assert_eq!(count.read(root, Region(0, 0))?[0], 0);
    let position = Overlay::preset(Metric::Script).with_data("data.location().getX()")?;
    assert_eq!(position.statistics(&world, &selected, None)?.sum, 39);
    let terrain = Overlay::preset(Metric::Script).with_data(r#"region.getInt("score")"#)?;
    assert_eq!(terrain.statistics(&world, &selected, None)?.sum, 19);
    assert_eq!(script.whole_dimension_statistics(&world, None)?.sum, 19);
    let constant = Overlay::preset(Metric::Script).with_data("7")?;
    assert_eq!(constant.statistics(&world, &inverted, None)?.sum, 7 * 3071);
    let mut only_extra = Selection::default();
    only_extra.set(-1, 0, true);
    assert_eq!(script.statistics(&world, &only_extra, None)?.sum, 24);
    // Force the small-selection lookup path. Look up both sidecars at
    // the same coordinate without scheduling a task per terrain region.
    for x in 2..10 {
        Writer::create(&root.join("region").join(format!("r.{x}.0.mca")))?.finish()?;
    }
    let world = World::open(root)?;
    let progress = Progress::default();
    assert_eq!(
        script.statistics(&world, &only_extra, Some(&progress))?.sum,
        24
    );
    assert_eq!((progress.completed(), progress.total_regions()), (1, 1));
    only_extra.set(35, 0, true);
    assert!(script.statistics(&world, &only_extra, None).is_err());
    assert_eq!(constant.statistics(&world, &only_extra, None)?.sum, 14);
    assert!(poi.statistics(&world, &only_extra, None).is_err());
    assert_eq!(entities.statistics(&world, &only_extra, None)?.sum, 1);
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
