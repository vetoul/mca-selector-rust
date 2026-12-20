use anyhow::Result;
use mca_selector::{
    fixture,
    query::{FilterIndex, Progress, Query},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, sync::Arc};

#[test]
fn hot_numeric_filters_match_fresh_scans_and_restricted_results() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sample");
    fixture::generate(&path, 2, false)?;
    let world = Arc::new(World::open(&path)?);
    let cache = FilterIndex::default();
    let mut clipped = Selection::default();
    clipped.set(-10, -8, true);
    clipped.set(0, 0, true);
    clipped.set(15, 15, true);
    clipped.inverted = true;
    for (field, a, b) in [
        ("InhabitedTime", "< 1200", ">= 6000"),
        ("DataVersion", ">= 100", "< 2222"),
        ("LastUpdate", "!= 1234568", "= 1234567"),
        ("xPos", "<= -16", "> 15"),
        ("yPos", "> 0", "!= -4"),
        ("zPos", ">= 1", "= 0"),
        ("Compression", "= ZLIB", "!= ZLIB"),
        ("LightPopulated", "= 1", "= 0"),
        ("Border", "= 0", "!= 0"),
    ] {
        let first = Query::parse(&format!("{field} {a}"))?;
        let next = Query::parse(&format!("{field} {b}"))?;
        cache.clear();
        // Restricted input must not create an incomplete index.
        assert_eq!(
            cache.select(&first, &world, Some(&clipped), &Progress::default())?,
            first.run(&world, Some(&clipped))?
        );
        assert_eq!(cache.bytes(), 0);
        assert_eq!(
            cache.select(&first, &world, None, &Progress::default())?,
            first.run(&world, None)?
        );
        assert!(cache.bytes() > 0);
        for limit in [None, Some(&clipped)] {
            let progress = Progress::default();
            assert_eq!(
                cache.select(&next, &world, limit, &progress)?,
                next.run(&world, limit)?,
                "{field}"
            );
            assert_eq!(progress.completed(), world.regions.len());
            assert!(progress.used_index());
        }
    }
    Ok(())
}

#[test]
fn sparse_index_keeps_original_slots_when_filtering_inside_a_selection() -> Result<()> {
    use mca_selector::region::Writer;
    let temp = tempfile::tempdir()?;
    let region = temp.path().join("region");
    fs::create_dir(&region)?;
    let mut subset = Selection::default();
    for (i, stride) in [2, 3, 16, 63, 128, 1023].into_iter().enumerate() {
        let pos = Region(-3, i as i32 - 2);
        let mut writer = Writer::create(&region.join(pos.name()))?;
        // Descending physical order, with holes crossing 64-slot boundaries.
        for slot in (0..1024).rev().step_by(stride) {
            let (x, z) = pos.chunk(slot);
            writer.push(slot, 42, &fixture::chunk(x, z, false)?)?;
            if slot % 5 == 3 || slot == 0 {
                subset.set(x, z, true);
            }
        }
        writer.finish()?;
    }
    let world = Arc::new(World::open(temp.path())?);
    let cache = FilterIndex::default();
    let first = Query::parse("InhabitedTime < 3000")?;
    cache.select(&first, &world, None, &Progress::default())?;
    assert!(cache.bytes() <= world.count as usize * 2 + world.regions.len() * 64);
    for term in ["= 0", "!= 128", "> 4901", "<= 6000", "< 11000", ">= 3000"] {
        let query = Query::parse(&format!("InhabitedTime {term}"))?;
        for inverted in [false, true] {
            subset.inverted = inverted;
            let p = Progress::default();
            let cached = cache.select(&query, &world, Some(&subset), &p)?;
            assert!(p.used_index());
            assert_eq!(cached, query.run(&world, Some(&subset))?);
        }
    }
    Ok(())
}

#[test]
fn edits_reloads_and_cancellation_never_return_stale_selection() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sample");
    fixture::generate(&path, 2, false)?;
    let world = Arc::new(World::open(&path)?);
    let cache = FilterIndex::default();
    let q = Query::parse("InhabitedTime >= 0")?;
    let stopped = Progress::default();
    stopped.cancel();
    assert!(cache.select(&q, &world, None, &stopped).is_err());
    assert_eq!(cache.bytes(), 0);
    let before = cache.select(&q, &world, None, &Progress::default())?;
    assert_eq!(world.count_selected(&before), 4096);
    assert!(cache.select(&q, &world, None, &stopped).is_err());
    fs::remove_file(path.join("region").join(Region(0, 0).name()))?;
    let error = cache
        .select(&q, &world, None, &Progress::default())
        .unwrap_err();
    assert!(error.to_string().contains("Reload"));
    let reload = Arc::new(World::open(&path)?);
    let result = cache.select(&q, &reload, None, &Progress::default())?;
    assert_eq!(reload.count_selected(&result), 3072);
    assert!(!result.contains(0, 0));
    assert_eq!(result, q.run(&reload, None)?);
    Ok(())
}

#[test]
#[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
fn time_threshold_edits() -> Result<()> {
    let path = std::env::var_os("MCA_SELECTOR_SCALE_FIXTURE").unwrap();
    let world = Arc::new(World::open(path.as_ref())?);
    assert_eq!(world.count, 4194304);
    let cache = FilterIndex::default();
    eprintln!("{} workers", rayon::current_num_threads());
    let mut elapsed = [vec![], vec![]];
    for (round, threshold) in [
        1200, 2000, 3000, 4000, 5000, 6000, 7200, 9000, 250, 10, 11999,
    ]
    .into_iter()
    .enumerate()
    {
        let q = Query::parse(&format!("InhabitedTime < {threshold}"))?;
        let mut results = [Selection::default(), Selection::default()];
        let mut times = [0.; 2];
        for which in [round % 2, 1 - round % 2] {
            let progress = Progress::default();
            let start = std::time::Instant::now();
            results[which] = if which == 0 {
                q.run_with_progress(&world, None, &progress)?
            } else {
                cache.select(&q, &world, None, &progress)?
            };
            times[which] = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(progress.used_index(), which == 1 && round > 0);
            if round > 0 {
                elapsed[which].push(times[which]);
            }
        }
        assert_eq!(results[0], results[1]);
        assert!((1..=32 * 1024 * 1024).contains(&cache.bytes()));
        eprintln!(
            "{threshold} ticks, fresh {:.2} ms, index {:.2} ms, {} bytes",
            times[0],
            times[1],
            cache.bytes()
        );
        let selected = &results[1];
        for (&r, m) in &world.regions {
            let row = selected.mask(r);
            for slot in m.indices() {
                let (x, z) = r.chunk(slot);
                let ticks = (193i64 * i64::from(x) + 317i64 * i64::from(z)).rem_euclid(12000);
                assert_eq!(row.contains(slot), ticks < threshold);
            }
        }
    }
    for mut elapsed in elapsed {
        elapsed.sort_by(f64::total_cmp);
        eprintln!(
            "Median {:.2} ms, max {:.2} ms",
            (elapsed[4] + elapsed[5]) / 2.,
            elapsed[9]
        );
    }
    Ok(())
}
