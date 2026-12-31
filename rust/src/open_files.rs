//! Launch arguments and Explorer drops share the ordinary world and CSV jobs.
//! Resolve paths on a worker. Even a metadata lookup can block on a network share.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

pub struct Startup {
    path: PathBuf,
    dimension: Option<String>,
    inputs: crate::input_paths::InputPaths,
    selection: Option<PathBuf>,
    query: Option<String>,
    radius: i32,
}

impl Startup {
    pub(crate) fn from_args(args: crate::Args) -> Result<Option<Self>> {
        let Some(path) = args.world else {
            ensure!(
                args.selection.is_none()
                    && args.query.is_none()
                    && args.radius == 0
                    && args.dimension.is_none(),
                "Specify --world to open a selection, dimension or filter in the desktop editor"
            );
            return Ok(None);
        };
        ensure!(
            (0..=128).contains(&args.radius),
            "Enter a radius between 0 and 128 chunks"
        );
        Ok(Some(Self {
            path,
            dimension: args.dimension,
            inputs: args.inputs,
            selection: args.selection,
            query: args.query,
            radius: args.radius,
        }))
    }
}

#[derive(Debug, PartialEq)]
enum DropTarget<'a> {
    World(&'a Path),
    Terrain(&'a Path),
}

// An Anvil file identifies its terrain directory. It does not restrict the map
// to one region. Reject mixed worlds and never treat POI/entity data as terrain.
fn world_path(paths: &[PathBuf]) -> Result<DropTarget<'_>> {
    const DROP_HINT: &str = "Drop a Java world, its region directory or terrain region files";
    let first = paths.first().context(DROP_HINT)?;
    if paths.len() == 1 && first.is_dir() {
        return Ok(DropTarget::World(first));
    }
    let parent = first.parent().context(DROP_HINT)?;
    ensure!(
        paths.iter().all(|p| p.parent() == Some(parent)),
        "Drop files from a single world directory"
    );
    if paths.len() == 1 && first.file_name().is_some_and(|n| n == "level.dat") && first.is_file() {
        return Ok(DropTarget::World(parent));
    }
    if !parent
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("poi") || n.eq_ignore_ascii_case("entities"))
        && paths.iter().all(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(Region::parse)
                .is_some()
                && p.is_file()
        })
    {
        return Ok(DropTarget::Terrain(parent));
    }
    if paths.len() <= 3
        && let Some(region) = paths
            .iter()
            .find(|p| p.file_name().is_some_and(|n| n == "region"))
        && paths.iter().all(|p| {
            matches!(
                p.file_name().and_then(|n| n.to_str()),
                Some("region" | "poi" | "entities")
            ) && p.is_dir()
        })
    {
        // In a known save these paths already select one dimension.
        return Ok(DropTarget::World(if World::has_terrain_parent(region)? {
            region
        } else {
            parent
        }));
    }
    anyhow::bail!(DROP_HINT)
}

impl Studio {
    pub(super) fn open_startup(&mut self, startup: Startup) {
        if let Some(query) = startup.query {
            self.filter.query = query;
        }
        self.filter.radius = startup.radius.to_string();
        self.filter.options = startup.radius != 0;
        self.start_scan(ScanKind::OPEN, move |progress| {
            jobs::open_layers(
                &startup.path,
                startup.dimension.as_deref(),
                &startup.inputs,
                startup.selection,
                progress,
            )
        });
    }

    pub(super) fn load_csv(&mut self, path: PathBuf, mode: Combine) {
        let original = self.selected.clone();
        self.start_scan(ScanKind::Load, move |progress| {
            jobs::read_selection(&path, mode, original, progress)
        });
    }

    pub(super) fn drop_files(
        &mut self,
        files: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.dialog_open() || files.paths().is_empty() || self.inspector.is_some() {
            return;
        }
        if let [path] = files.paths()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
        {
            if self.world.is_some() {
                self.dimension_picker = None;
                self.png = None;
                self.load_csv(path.clone(), self.filter.mode);
            } else {
                self.error = true;
                self.status = tr("Open a Java world or region directory").into();
            }
        } else {
            let files = files.clone();
            self.guard_open(window, cx, move |s, _, _| {
                s.dimension_picker = None;
                s.png = None;
                s.editing = None;
                s.opening_from = Some(Arc::downgrade(&s.selected));
                s.start_scan(ScanKind::OPEN, move |progress| {
                    match world_path(files.paths())? {
                        DropTarget::World(path) => jobs::open(path.to_owned(), progress),
                        DropTarget::Terrain(dir) if World::has_terrain_parent(dir)? => {
                            // A nested world is never the target of a file drop.
                            ensure!(!dir.join("region").is_dir(), "Ambiguous region directory");
                            jobs::open(dir.to_owned(), progress)
                        }
                        DropTarget::Terrain(dir) => jobs::open_terrain(dir, progress),
                    }
                });
            });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::fs;

    #[test]
    fn desktop_arguments_keep_paths_and_filters_together() {
        let parse = |args: &[&str]| Startup::from_args(crate::Args::try_parse_from(args).unwrap());
        assert!(parse(&["app"]).unwrap().is_none());
        assert!(parse(&["app", "-s", "unbound.csv"]).is_err());
        assert!(parse(&["app", "-w", "world", "-r", "129"]).is_err());
        let launch = parse(&[
            "app",
            "-w",
            "A world",
            "--dimension",
            "the_nether",
            "--region",
            "terrain",
            "-s",
            "A selection.csv",
            "-q",
            "xPos < 1",
            "-r",
            "4",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(launch.path, Path::new("A world"));
        assert_eq!(launch.dimension.as_deref(), Some("the_nether"));
        assert_eq!(launch.inputs.region.as_deref(), Some(Path::new("terrain")));
        assert_eq!(
            launch.selection.as_deref(),
            Some(Path::new("A selection.csv"))
        );
        assert_eq!(launch.query.as_deref(), Some("xPos < 1"));
        assert_eq!(launch.radius, 4);
    }

    #[test]
    fn explicit_open_uses_the_same_world_and_keeps_custom_sidecars() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("世界 1");
        mca_selector::fixture::generate(&root, 1, false)?;
        let terrain = root.join("region");
        let poi = tmp.path().join("custom poi");
        let entities = tmp.path().join("entity data");
        fs::create_dir(&poi)?;
        fs::create_dir(&entities)?;
        for (key, folder) in [("--world", &root), ("--region", &terrain)] {
            let mut args = crate::Args::try_parse_from([
                "app",
                "--mode",
                "open",
                key,
                folder.to_str().unwrap(),
                "--poi",
                poi.to_str().unwrap(),
                "--entities",
                entities.to_str().unwrap(),
                "--selection",
                "my selection.csv",
                "--query",
                "xPos < 8",
            ])?;
            args.resolve_inputs()?;
            assert!(args.opens_editor());
            let startup = Startup::from_args(args)?.unwrap();
            let world = World::open_layers(
                &startup.path,
                startup.dimension.as_deref(),
                startup.inputs.paths(),
            )?;
            assert_eq!(world.base, root.canonicalize()?);
            assert_eq!(world.layers.region, terrain.canonicalize()?);
            assert_eq!(world.layers.poi, poi.canonicalize()?);
            assert_eq!(world.layers.entities, entities.canonicalize()?);
            assert_eq!(world.count, 1024);
            assert_eq!(
                startup.selection.as_deref(),
                Some(Path::new("my selection.csv"))
            );
            assert_eq!(startup.query.as_deref(), Some("xPos < 8"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires Windows and GPUI"]
    fn open_region_in_the_editor_then_apply_the_startup_csv() -> Result<()> {
        use std::time::{Duration, Instant};
        // Keep recent worlds, settings and preview databases out of the user's profile.
        if std::env::var_os("MCA_SELECTOR_OPEN_TEST_CHILD").is_none() {
            let tmp = tempfile::tempdir()?;
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "desktop::open_files::tests::open_region_in_the_editor_then_apply_the_startup_csv",
                    "--ignored",
                    "--nocapture",
                ])
                .env("LOCALAPPDATA", tmp.path())
                .env("APPDATA", tmp.path())
                .env("MCA_SELECTOR_OPEN_TEST_CHILD", "1")
                .status()?;
            ensure!(status.success() && tmp.path().join("MCA Selector/recent.sqlite").is_file());
            return Ok(());
        }
        compact_layout::compact_async(None, async |cx, handle, _| {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("世界 1");
            mca_selector::fixture::generate(&root, 1, false)?;
            let selection = tmp.path().join("selected chunks.csv");
            fs::write(&selection, "0;0;7;10\n0;0;8;10\n")?;
            let mut args = crate::Args::try_parse_from([
                "app",
                "-m",
                "open",
                "--region",
                root.join("region").to_str().unwrap(),
                "--selection",
                selection.to_str().unwrap(),
                "-q",
                "xPos < 1",
                "-r",
                "3",
            ])?;
            args.resolve_inputs()?;
            let startup = Startup::from_args(args)?.unwrap();
            cx.update_window(handle, |app, _, cx| {
                app.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                    s.open_startup(startup);
                    cx.notify();
                });
            })?;
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                let done = cx.update_window(handle, |app, window, cx| -> Result<bool> {
                    window.draw(cx).clear(cx);
                    let studio = app.downcast::<Studio>().unwrap();
                    let s = studio.read(cx);
                    ensure!(!s.error, "{}", s.status);
                    if s.busy || s.ready_tiles != 1 {
                        return Ok(false);
                    }
                    ensure!(s.world.as_ref().unwrap().base == root.canonicalize()?);
                    ensure!(
                        s.count == 2 && s.selected.contains(7, 10) && s.selected.contains(8, 10)
                    );
                    ensure!(
                        s.filter.query == "xPos < 1" && s.filter.radius == "3" && s.filter.options
                    );
                    Ok(true)
                })??;
                if done {
                    return Ok(());
                }
                ensure!(Instant::now() < deadline, "Editor startup timed out");
            }
        })
    }

    #[test]
    fn terrain_drops_never_guess_a_world_from_a_sibling_folder() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let backup = tmp.path().join("terrain-backup");
        fs::create_dir(&backup)?;
        for x in [0, 1] {
            fs::write(backup.join(Region(x, 0).name()), [0; 8192])?;
        }
        let first = backup.join("r.0.0.mca");
        let second = backup.join("r.1.0.mca");
        assert_eq!(
            world_path(&[first.clone(), second])?,
            DropTarget::Terrain(&backup)
        );
        for name in ["poi", "ENTITIES"] {
            let other = tmp.path().join(name);
            fs::create_dir(&other)?;
            let path = other.join("r.0.0.mca");
            fs::write(&path, [0; 8192])?;
            assert!(world_path(&[first.clone(), path.clone()]).is_err());
            assert!(world_path(&[path]).is_err());
        }
        Ok(())
    }

    #[test]
    fn explorer_files_resolve_one_world_without_guessing_across_layers() {
        let tmp = tempfile::tempdir().unwrap();
        let world = tmp.path().join("世界 1");
        let terrain = world.join("region");
        let poi = world.join("poi");
        let entities = world.join("entities");
        for folder in [&terrain, &poi, &entities] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("r.-1.0.mca"), []).unwrap();
        }
        fs::write(world.join("level.dat"), []).unwrap();
        fs::write(terrain.join("r.3.2.mca"), []).unwrap();
        assert_eq!(
            world_path(std::slice::from_ref(&world)).unwrap(),
            DropTarget::World(&world)
        );
        assert_eq!(
            world_path(&[world.join("level.dat")]).unwrap(),
            DropTarget::World(&world)
        );
        assert_eq!(
            world_path(&[poi.clone(), terrain.clone(), entities.clone()]).unwrap(),
            DropTarget::World(&terrain)
        );
        let a = terrain.join("r.-1.0.mca");
        assert_eq!(
            world_path(&[a.clone(), terrain.join("r.3.2.mca")]).unwrap(),
            DropTarget::Terrain(&terrain)
        );
        assert!(world_path(&[a.clone(), poi.join("r.-1.0.mca")]).is_err());
        assert!(world_path(&[entities.join("r.-1.0.mca")]).is_err());
        assert!(world_path(&[terrain.join("r.0.7.mca")]).is_err());
        assert!(world_path(&[a, terrain.join("bad.csv")]).is_err());
        assert!(world_path(&[poi, entities]).is_err());
    }

    #[gpui::test]
    fn external_drops_respect_unsaved_selection(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        let drop_file = |cx: &mut VisualTestContext, path: &str| {
            let position = point(px(450.), px(290.));
            let paths = ExternalPaths([PathBuf::from(path)].into_iter().collect());
            cx.simulate_event(FileDropEvent::Entered { position, paths });
            cx.simulate_event(FileDropEvent::Pending { position });
            cx.simulate_event(FileDropEvent::Submit { position });
            cx.simulate_event(FileDropEvent::Ended);
        };
        drop_file(cx, "sample.CSV");
        view.update(cx, |s, _| {
            assert!(s.error && !s.busy);
            let mut edit = Selection::default();
            edit.set(0, 0, true);
            s.change(edit);
        });
        drop_file(cx, "other world");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(!s.busy && s.opening_from.is_none());
            assert!(s.selected.contains(0, 0) && s.unsaved_selection());
        });
    }

    #[test]
    fn csv_modes_require_an_existing_coordinate_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("selection.csv");
        let progress = Default::default();
        for text in ["0;0;4;7\n", "inverted\n0;0;4;7\n"] {
            fs::write(&path, text)?;
            let expected = Selection::read(text.as_bytes())?;
            for mode in [Combine::Subtract, Combine::Intersect, Combine::Add] {
                let empty = Arc::new(Selection::default());
                let result = jobs::read_selection(&path, mode, empty.clone(), &progress)?;
                let Update::LoadedSelection(before, loaded) = result else {
                    panic!("{mode:?} failed to open the first CSV as a saved selection");
                };
                assert!(Arc::ptr_eq(&before, &empty));
                assert_eq!(loaded, expected);
            }
        }

        // An inverted selection with no region entries covers every coordinate.
        fs::write(&path, "0;0;4;7\n")?;
        let all = Selection::read("inverted\n".as_bytes())?;
        let result = jobs::read_selection(&path, Combine::Subtract, Arc::new(all), &progress)?;
        let Update::Selection(_, remaining) = result else {
            panic!("expected to subtract from the inverted selection");
        };
        assert!(remaining.inverted && !remaining.contains(4, 7) && remaining.contains(4, 8));
        Ok(())
    }

    #[gpui::test]
    fn csv_modes_and_errors_preserve_the_last_saved_snapshot(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("one.csv");
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, cx| {
            let mut read = |s: &mut Studio, mode, text: &str| {
                fs::write(&path, text).unwrap();
                let result =
                    jobs::read_selection(&path, mode, s.selected.clone(), &Default::default());
                s.inbox.push_back(Message::Job(result));
                s.poll(cx);
            };
            read(s, Combine::Replace, "0;0;1;2\n");
            assert!(s.selected.contains(1, 2) && !s.unsaved_selection());
            assert_eq!(s.count, 0); // No terrain, but the CSV still has a selection.
            read(s, Combine::Add, "-1;0;-1;1\n");
            assert!(
                s.selected.contains(1, 2) && s.selected.contains(-1, 1) && s.unsaved_selection()
            );
            read(s, Combine::Subtract, "-1;0;-1;1\n");
            assert!(
                s.selected.contains(1, 2) && !s.selected.contains(-1, 1) && !s.unsaved_selection()
            );
            let before = s.selected.clone();
            read(s, Combine::Replace, "0;0;3;4\ninvalid\n");
            assert!(s.error && Arc::ptr_eq(&before, &s.selected));
            assert_eq!(s.undo.len(), 3);
        });
    }
}
