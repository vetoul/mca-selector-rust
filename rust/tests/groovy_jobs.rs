//! The ignored tests run only the small trusted programs below against a
//! local MCA Selector 2.9 JAR. Every input is generated in a fresh folder.
use anyhow::{Context, Result, ensure};
use mca_selector::{
    fixture, groovy,
    operations::{Changes, Edit, WriteProgress, apply_tracked},
    overlay::Overlay,
    query::Progress,
    selection::Selection,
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
    let overlay = Overlay::trusted_statistics(jar, "bad", &world, &Selection::default(), &progress);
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
                        Overlay::trusted_statistics(&jar, &program, &world, &mask, &scan)?;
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
