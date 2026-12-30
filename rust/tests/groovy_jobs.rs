//! The ignored tests run only the small trusted programs below against a
//! local MCA Selector 2.9 JAR. Every input is generated in a fresh folder.
use anyhow::{Context, Result, ensure};
use mca_selector::{
    fixture, groovy,
    operations::{Changes, Edit, WriteProgress, apply_tracked},
    overlay::Overlay,
    query::Progress,
    selection::Selection,
    tiles::{Display, VerticalView},
    world::World,
};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

fn jar() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR")
            .context("Set MCA_SELECTOR_REFERENCE_JAR to a trusted local 2.9 JAR")?,
    ))
}

fn changed(
    world: &World,
    jar: &Path,
    script: &str,
    output: &Path,
    progress: &WriteProgress,
) -> Result<()> {
    let changes = Changes::trusted_groovy(jar, script, true)?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    apply_tracked(
        world,
        &selected,
        Edit::Change(&changes),
        output,
        1,
        progress,
    )
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn live_sums_visit_vacant_slots_but_map_reads_only_visit_terrain() -> Result<()> {
    use mca_selector::{
        overlay::{MapSession, Metric},
        region::{Writer, encode},
        selection::Region,
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    for (layer, rx) in [("region", 0), ("entities", -1), ("poi", -1)] {
        let dir = root.join(layer);
        fs::create_dir(&dir)?;
        let mut writer = Writer::create(&dir.join(format!("r.{rx}.0.mca")))?;
        let tag = fastnbt::nbt!({"DataVersion":3465, "score":7});
        writer.push(0, 42, &encode(&fastnbt::to_bytes(&tag)?)?)?;
        writer.finish()?;
    }
    let world = World::open(root)?;
    let source = r#"
int get(data) {
    if (!data.selected()) {
        assert data.region() != null
        return 91
    }
    if (data.region() != null) return 2
    if (data.poi() != null && data.entities() != null) return 5
    return 1
}
"#;
    let session = MapSession::open(
        &jar()?,
        source.into(),
        &world,
        Display::default(),
        Default::default(),
    )?;
    let map = session.style(Overlay::preset(Metric::Script))?;
    let mut selection = Selection::default();
    for x in [-32, 1, 64] {
        selection.set(x, 0, true);
    }
    let stats = map.statistics(&world, &selection, None)?;
    assert_eq!((stats.count, stats.sum), (2, 6));
    let mut inverted = Selection {
        inverted: true,
        ..Default::default()
    };
    inverted.set(1, 0, false);
    let stats = map.statistics(&world, &inverted, None)?;
    assert_eq!((stats.count, stats.sum), (2047, 2052));
    let values = map.read(root, Region(0, 0))?;
    assert_eq!(&values[..2], &[91, 0]);
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn groovy_removes_only_explicit_records_and_rolls_back_failed_jobs() -> Result<()> {
    use mca_selector::{
        operations::apply,
        region::{Reader, Writer, encode},
        selection::Region,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("generated");
    let dest = tmp.path().join("copy");
    let jar = jar()?;
    let mut original = Vec::new();
    for layer in ["region", "entities", "poi"] {
        let dir = src.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        for i in 0..4 {
            if layer == "poi" && i != 2 {
                continue;
            }
            let root = fastnbt::nbt!({"DataVersion":3465,"layer":layer,"marker":i as i32});
            let bytes = fastnbt::to_bytes(&root)?;
            if layer == "region" && matches!(i, 0 | 3) {
                writer.push(i, 900 + i as u32, &[0, 0, 0, 1, 0x83])?;
                fs::write(dir.join(format!("c.{i}.0.mcc")), bytes)?;
            } else {
                writer.push(i, 900 + i as u32, &encode(&bytes)?)?;
            }
        }
        writer.finish()?;
        if layer == "entities" {
            // An inline record does not own a namesake external file.
            fs::write(dir.join("c.1.0.mcc"), b"unmanaged")?;
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            original.push((path.clone(), fs::read(path)?));
        }
    }
    let mut selected = Selection::default();
    for x in 0..3 {
        selected.set(x, 0, true);
    }
    let world = World::open(&src)?;
    let script = r#"
void before() {}
void apply(data) {
    assert data.selected()
    switch (data.location().getX()) {
        case 0:
            data.region().setData(null)
            data.entities().getData().putInt("updated",24)
            break
        case 1:
            data.entities().setData(null)
            data.region().getData().putInt("updated",57)
            break
        case 2:
            data.poi().setData(null)
            break
        default:
            throw new IllegalStateException("unselected callback")
    }
}
"#;
    let run = |after: &str| -> Result<()> {
        let job =
            Changes::trusted_groovy(&jar, &format!("{script}\nvoid after() {{ {after} }}"), true)?;
        apply(&world, &selected, Edit::Change(&job), &dest)
    };
    let failure = run("throw new IllegalStateException('rollback after removal')").unwrap_err();
    assert!(
        format!("{failure:#}").contains("rollback after removal"),
        "{failure:#}"
    );
    assert!(!dest.exists());
    run("")?;
    assert!(!dest.join("poi/r.0.0.mca").exists());
    assert!(!dest.join("region/c.0.0.mcc").exists());
    assert_eq!(fs::read(dest.join("entities/c.1.0.mcc"))?, b"unmanaged");
    assert_eq!(
        fs::read(dest.join("region/c.3.0.mcc"))?,
        fs::read(src.join("region/c.3.0.mcc"))?
    );
    for (layer, removed, updated, number) in [("region", 0, 1, 57), ("entities", 1, 0, 24)] {
        let mut before = Reader::open(&src.join(layer), Region(0, 0))?;
        let mut after = Reader::open(&dest.join(layer), Region(0, 0))?;
        let mut expected = before.mask;
        expected.set(removed, false);
        assert_eq!(after.mask, expected);
        for i in expected.indices() {
            assert_eq!(after.slots[i].timestamp, before.slots[i].timestamp);
            if i == updated {
                let mut data = vec![];
                after.decode(i, &mut vec![], &mut data)?;
                let root = fastnbt::from_bytes::<fastnbt::Value>(&data)?;
                assert_eq!(
                    root,
                    fastnbt::nbt!({"DataVersion":3465,"layer":layer,"marker":i as i32,"updated":number})
                );
            } else {
                let (mut old, mut new) = (vec![], vec![]);
                before.raw(i, &mut old)?;
                after.raw(i, &mut new)?;
                assert_eq!(old, new);
            }
        }
    }
    for (path, data) in original {
        assert_eq!(fs::read(path)?, data);
    }
    Ok(())
}

#[test]
fn trusted_changes_validate_the_destination_before_loading_any_code() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("src");
    fixture::generate(&root, 1, false)?;
    let world = World::open(&root)?;
    let out = temp.path().join("occupied");
    fs::create_dir(&out)?;
    let original = fs::read(root.join("region/r.0.0.mca"))?;
    let err = changed(
        &world,
        Path::new("never-loaded.jar"),
        "invalid script",
        &out,
        &WriteProgress::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err.downcast_ref::<mca_selector::world::WorldPathError>(), Some(mca_selector::world::WorldPathError::DestinationExists(path)) if path == &out),
        "{err:#}"
    );
    assert_eq!(fs::read_dir(&out)?.count(), 0);
    assert_eq!(fs::read(root.join("region/r.0.0.mca"))?, original);
    Ok(())
}

#[test]
fn cancelled_script_scans_never_try_to_load_the_jar() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("src");
    fixture::generate(&root, 1, false)?;
    let world = World::open(&root)?;
    let progress = Progress::default();
    progress.cancel();
    let jar = Path::new("never-loaded.jar");
    let filter = groovy::filter_tracked(jar, "bad", &world, None, &progress);
    let overlay = Overlay::trusted_statistics(
        jar,
        "bad",
        &world,
        &Selection::default(),
        Display::default(),
        &progress,
    );
    for result in [filter.map(|_| ()), overlay.map(|_| ())] {
        assert!(result.unwrap_err().to_string().contains("cancelled"));
    }
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn cancel_a_blocked_groovy_job_without_waiting_for_the_script() -> Result<()> {
    let jar = jar()?;
    for (phase, body) in [
        (
            "filter",
            "boolean filter(ChunkData c) { pauseHere(); return true }",
        ),
        ("get", "int get(ChunkData c) { pauseHere(); return 1 }"),
        (
            "before",
            "void before() { pauseHere() }; void apply(ChunkData c) {}",
        ),
        ("apply", "void apply(ChunkData c) { pauseHere() }"),
        (
            "after",
            "void apply(ChunkData c) {}; void after() { pauseHere() }",
        ),
        (
            "exit",
            "void apply(ChunkData c) {}; void after() { Thread.start { pauseHere() } }",
        ),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("src");
        fixture::generate(&root, 1, false)?;
        let world = World::open(&root)?;
        let original = fs::read(root.join("region/r.0.0.mca"))?;
        let out = temp.path().join("copy");
        let flag = temp.path().join("entered");
        let program = format!(
            r#"
import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
void pauseHere() {{
    def dir = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
    new File(dir, 'entered').createNewFile()
    Thread.sleep(30000)
}}
{body}
"#
        );
        let scan = Progress::default();
        let write = WriteProgress::default();
        thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(|| -> Result<()> {
                match phase {
                    "filter" => {
                        groovy::filter_tracked(&jar, &program, &world, None, &scan)?;
                    }
                    "get" => {
                        let mut mask = Selection::default();
                        mask.set(0, 0, true);
                        Overlay::trusted_statistics(
                            &jar,
                            &program,
                            &world,
                            &mask,
                            Display::default(),
                            &scan,
                        )?;
                    }
                    _ => changed(&world, &jar, &program, &out, &write)?,
                }
                Ok(())
            });
            let deadline = Instant::now() + Duration::from_secs(60);
            while !flag.exists() && !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            let started = flag.exists();
            let instant = Instant::now();
            if matches!(phase, "filter" | "get") {
                scan.cancel();
            } else {
                assert!(write.cancel(), "no cancellation in {phase}");
            }
            let result = worker.join().unwrap();
            ensure!(
                started && result.is_err(),
                "{phase} failed to reach or stop the hook: {result:?}"
            );
            ensure!(
                instant.elapsed() < Duration::from_secs(8),
                "{phase} waited for the script"
            );
            println!("{phase} stopped after {:?}", instant.elapsed());
            Ok(())
        })?;
        assert!(!out.exists());
        assert_eq!(fs::read_dir(temp.path())?.count(), 2);
        assert_eq!(fs::read(root.join("region/r.0.0.mca"))?, original);
    }
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn live_map_teardown_interrupts_a_blocked_tile_while_readers_survive() -> Result<()> {
    use mca_selector::overlay::{MapSession, Metric};
    use std::sync::Arc;

    let temp = tempfile::tempdir()?;
    let root = temp.path().join("dimension");
    fixture::generate(&root, 1, false)?;
    let world = World::open(&root)?;
    let original = fs::read(root.join("region/r.0.0.mca"))?;
    let flag = temp.path().join("entered");
    let program = r#"
import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
int get(ChunkData c) {
    def dir = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
    new File(dir, 'entered').createNewFile()
    Thread.sleep(30000)
    return 42
}
"#;
    let stop = Arc::new(Progress::default());
    let session = MapSession::open(
        &jar()?,
        program.into(),
        &world,
        Display::default(),
        stop.clone(),
    )?;
    let overlay = session.style(Overlay::preset(Metric::Script))?;
    let r = *world.regions.keys().next().unwrap();
    let region = world.layers.region.clone();
    thread::scope(|pool| -> Result<()> {
        let task = pool.spawn(|| overlay.read(&root, r));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !flag.exists() && !task.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let start = Instant::now();
        drop(session);
        let result = task.join().unwrap();
        ensure!(
            flag.exists() && result.is_err(),
            "Script never blocked or read escaped shutdown: {:?}",
            result.as_ref().map(|_| ()).map_err(|e| format!("{e:#}"))
        );
        ensure!(stop.cancelled() && start.elapsed() < Duration::from_secs(3));
        println!("Blocked map reader released after {:?}", start.elapsed());
        ensure!(overlay.read(&root, r).is_err());
        Ok(())
    })?;
    assert_eq!(fs::read(region.join("r.0.0.mca"))?, original);
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn live_map_error_reaches_the_owner_and_stops_further_reads() -> Result<()> {
    use mca_selector::overlay::{MapSession, Metric};

    let dir = tempfile::tempdir()?;
    let root = dir.path().join("dimension");
    fixture::generate(&root, 1, true)?;
    let world = World::open(&root)?;
    let original = fs::read(root.join("region/r.0.0.mca"))?;
    let source = r#"
import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData c) { throw new IllegalStateException('deliberate map failure') }
"#;
    let session = MapSession::open(
        &jar()?,
        source.into(),
        &world,
        Display::default(),
        Default::default(),
    )?;
    let overlay = session.style(Overlay::preset(Metric::Script))?;
    let region = *world.regions.keys().next().unwrap();
    thread::scope(|pool| -> Result<()> {
        let task = pool.spawn(|| overlay.read(&root, region));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !task.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if !task.is_finished() {
            drop(session);
            anyhow::bail!("Script failure blocked the region reader");
        }
        let err = task.join().unwrap().err().context("Script should fail")?;
        ensure!(
            format!("{err:#}").contains("deliberate map failure"),
            "{err:#}"
        );
        ensure!(session.stopped());
        let error = session.failure().context("Missing map error")?;
        ensure!(
            error.contains("deliberate map failure") && error.contains("r.0.0.mca"),
            "{error}"
        );
        ensure!(overlay.read(&root, region).is_err());
        Ok(())
    })?;
    assert_eq!(fs::read(root.join("region/r.0.0.mca"))?, original);
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
fn map_values_and_png_match_native_scripts_across_restyles() -> Result<()> {
    use mca_selector::{
        overlay::{MapSession, Metric},
        tiles::{PngExport, PngScale, Tiles},
    };
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Groovy terrain");
    fixture::generate(&root, 1, true)?;
    let original = fs::read(root.join("region/r.0.0.mca"))?;
    let world = World::open(&root)?;
    let db = dir.path().join("tiles.sqlite");
    let display = Display {
        view: VerticalView::Below(62),
        shading: true,
        water: false,
        altitude: false,
    };
    let tiles = Tiles::open_world(&world, &db, display)?;
    let r = *world.regions.keys().next().unwrap();
    let source = r#"
import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
def view = ConfigProvider.WORLD
assert view.renderHeight == 62 && !view.renderLayerOnly && !view.renderCaves
assert view.shade && !view.shadeWater && !view.shadeAltitude
def marker = new File(view.worldDirs.region.parentFile.parentFile, "started")
marker.append('1')
Integer get(ChunkData c) {
    int x = c.location().getX()
    int z = c.location().getZ()
    if (c.selected()) assert (x == 1 && z == 0) || (x == 31 && z == 23) || (x == 7 && z == 1)
    return x % 7 == 0 ? null : x - 2 * z
}
"#;
    let session = MapSession::open(&jar()?, source.into(), &world, display, Default::default())?;
    let mut selection = Selection::default();
    selection.set(1, 0, true);
    selection.set(31, 23, true);
    selection.set(7, 1, true);
    for (index, (stride, smooth, high)) in [(1, false, "30"), (4, true, "15"), (16, false, "5")]
        .into_iter()
        .enumerate()
    {
        let style =
            Overlay::parse(Metric::Script, "-35", high, Some((0.7, 0.11)))?.with_smoothing(smooth);
        let map = session.style(style.clone())?;
        let native = style.with_data("if x % 7 == 0 { 0 } else { x - 2 * z }")?;
        let (a, err) = tiles.preview_at(r, Some(map.clone()), stride)?;
        let (b, _) = tiles.preview_at(r, Some(native.clone()), stride)?;
        ensure!(
            err.is_none() && a.values == b.values && a.pixels == b.pixels,
            "map mismatch at {stride}"
        );
        let samples = a.values.unwrap();
        for (i, &value) in samples.iter().enumerate() {
            let x = (i % 32) as i64;
            let z = (i / 32) as i64;
            assert_eq!(value, if x % 7 == 0 { 0 } else { x - 2 * z });
        }
        let stats = map.statistics(&world, &selection, None)?;
        assert_eq!(
            (stats.count, stats.sum, stats.min, stats.max),
            (3, -14, -15, 1)
        );
        let save = |name: &str, overlay| -> Result<Vec<u8>> {
            let path = dir.path().join(format!("{name}{index}.png"));
            PngExport {
                scale: PngScale::FULL,
                display,
                overlay: Some(overlay),
            }
            .save(&world, &selection, &path, &db, &Default::default())?;
            Ok(fs::read(path)?)
        };
        ensure!(
            save("trusted", &map)? == save("native", &native)?,
            "PNG mismatch at {stride}"
        );
        println!(
            "Stride {stride} verified {} pixels, 1024 samples, sum and selected PNG",
            a.pixels.len() / 4
        );
    }
    drop(session);
    assert_eq!(fs::read(dir.path().join("started"))?, b"1");
    assert_eq!(fs::read(root.join("region/r.0.0.mca"))?, original);
    Ok(())
}
