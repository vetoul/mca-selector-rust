use super::*;
use anyhow::{Result, ensure};
use mca_selector::query::Progress;
use std::fs;

fn make_world(root: &Path) -> Result<()> {
    for folder in [
        "region",
        "DIM-1/region",
        "DIM1/region",
        "dimensions/example/sky/islands/region",
    ] {
        fs::create_dir_all(root.join(folder))?;
    }
    Ok(())
}

#[test]
fn discovery_skips_damaged_siblings_and_rechecks_the_requested_id() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    make_world(root)?;
    fs::write(root.join("region/r.0.0.mca"), b"corrupt")?;
    fs::write(root.join("DIM-1/region/r.0.0.mca"), [0; 8192])?;
    let progress = Progress::default();
    let Update::Dimensions(list) = jobs::open(root.into(), &progress)? else {
        panic!()
    };
    assert_eq!(progress.total_regions(), 0);
    assert!(progress.cancellable());
    let ids = list
        .entries()
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "minecraft:overworld",
            "example:sky/islands",
            "minecraft:the_end",
            "minecraft:the_nether"
        ]
    );
    let nether = list.open(Some("minecraft:the_nether"), &progress)?;
    assert_eq!(nether.regions.len(), 1);
    assert_eq!(nether.dimension, 3);
    assert!(World::open(root).is_err());
    // An explicit region folder must try that terrain, even when damaged.
    assert!(jobs::open(root.join("region"), &Progress::default()).is_err());
    fs::rename(root.join("DIM-1"), root.join("retired"))?;
    assert!(
        jobs::open_layers(
            root,
            Some("minecraft:the_nether"),
            &Default::default(),
            None,
            &Progress::default()
        )
        .is_err()
    );
    // A different layout may now have the exact same registry ID.
    fs::create_dir_all(root.join("dimensions/minecraft/the_nether/region"))?;
    assert!(World::open_dimension(root, Some("minecraft:the_nether")).is_ok());
    assert!(jobs::open_picked(root, &nether.root, &Progress::default()).is_err());
    assert_eq!(fs::read(root.join("region/r.0.0.mca"))?, b"corrupt");
    Ok(())
}

#[gpui::test]
fn switching_prompts_only_when_leaving_with_unsaved_edits(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    make_world(temp.path()).unwrap();
    let world = Arc::new(World::open(temp.path()).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.world = Some(world.clone());
        let mut selection = Selection::default();
        selection.set(-2, 3, true);
        s.change(selection);
        s
    });
    view.update_in(cx, |s, win, cx| s.act(Action::Dimensions, win, cx));
    cx.simulate_keystrokes("enter");
    assert!(cx.pending_prompt().is_none());
    view.update_in(cx, |s, win, cx| s.act(Action::Dimensions, win, cx));
    cx.simulate_keystrokes("end enter");
    assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved selection");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    cx.simulate_keystrokes("home down");
    view.read_with(cx, |s, _| {
        assert_eq!(s.dimension_picker.as_ref().unwrap().focus, 1)
    });
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        assert!(s.dimension_picker.is_none() && !s.busy);
        assert!(Arc::ptr_eq(s.world.as_ref().unwrap(), &world));
        assert!(s.unsaved_selection());
        assert_eq!(s.undo.len(), 1);
    });
}

#[gpui::test]
fn new_selection_invalidates_previous_confirmation(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    make_world(temp.path()).unwrap();
    let list = DimensionList::discover(temp.path(), &Progress::default()).unwrap();
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.opening_from = Some(Arc::downgrade(&s.selected));
        s.inbox
            .push_back(Message::Job(Ok(Update::Dimensions(list))));
        s.poll(cx);
        let mut selection = Selection::default();
        selection.set(3, 4, true);
        s.change(selection);
        s
    });
    cx.simulate_keystrokes("down enter");
    assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved selection");
    view.update(cx, |s, _| s.dimension_picker = None);
    cx.simulate_prompt_answer("Discard selection");
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert!(!s.busy && s.unsaved_selection()));
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_dimensions_in_every_language() -> Result<()> {
    use std::time::{Duration, Instant};
    // Exercise real background opens without touching the user's recent worlds.
    if std::env::var_os("MCA_SELECTOR_DIMENSION_TEST_CHILD").is_none() {
        let local = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "desktop::dimension_picker::tests::compact_dimensions_in_every_language",
                "--ignored",
                "--nocapture",
            ])
            .env("LOCALAPPDATA", local.path())
            .env("MCA_SELECTOR_DIMENSION_TEST_CHILD", "1")
            .status()?;
        ensure!(status.success() && local.path().join("MCA Selector/recent.sqlite").is_file());
        return Ok(());
    }
    compact_layout::compact_async(
        "MCA_SELECTOR_DIMENSION_FRAMES",
        async |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let path = temp.path().join("Windward Isles");
            make_world(&path)?;
            fs::create_dir_all(path.join("dimensions/minecraft/the_nether/region"))?;
            fs::create_dir_all(path.join("DIM-42/region"))?;
            fs::write(path.join("DIM-42/region/r.0.0.mca"), [0; 8192])?;
            fs::write(path.join("region/r.0.0.mca"), b"corrupt")?;
            for i in 0..40 {
                fs::create_dir_all(
                    path.join(format!("dimensions/sky/archipelago/island_{i:02}/region")),
                )?;
            }
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                let list = DimensionList::discover(&path, &Progress::default())?;
                cx.update_window(handle, |root, window, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(index);
                        s.inbox
                            .push_back(Message::Job(Ok(Update::Dimensions(list))));
                        s.poll(cx);
                        let picker = s.dimension_picker.as_ref().unwrap();
                        assert_eq!(picker.source.layout(0), None);
                        assert_eq!(picker.source.layout(3), Some(tr("Old layout")));
                        assert_eq!(picker.source.layout(4), Some(tr("New layout")));
                        assert_eq!(title(&picker.source.entries()[3].0), tr("The Nether"));
                        assert_eq!(title(&picker.source.entries()[4].0), tr("The Nether"));
                        assert_eq!(title(&picker.source.entries()[1].0), "example:sky/islands");
                        assert_eq!(title(&picker.source.entries()[45].0), "DIM-42");
                    });
                    window.draw(cx).clear(cx);
                    for (label, keys, expected) in [
                        ("home", "home", 0),
                        ("mixed", "down ctrl-down down down down", 4),
                        ("end", "end", 45),
                    ] {
                        for key in keys.split_whitespace() {
                            window.dispatch_keystroke(Keystroke::parse(key)?, cx);
                        }
                        window.draw(cx).clear(cx);
                        window.draw(cx).clear(cx);
                        let picker = studio.read(cx).dimension_picker.as_ref().unwrap();
                        ensure!(picker.scroll.is_scrollable());
                        ensure!(picker.scroll.is_scrolled_to_end() == Some(label == "end"));
                        ensure!(picker.focus == expected);
                        let frame = window.render_to_image()?;
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{}-{label}.png", lang.code)))?;
                        }
                    }
                    Ok(())
                })??;
            }
            ensure!(crate::recent::list()?.is_empty());
            for (i, (keys, id)) in [
                ("end up", "sky:archipelago/island_39"),
                ("end", "DIM-42"),
                ("home down down down", "minecraft:the_nether"),
                ("down", "dimensions/minecraft/the_nether"),
            ]
            .into_iter()
            .enumerate()
            {
                cx.update_window(handle, |root, window, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(0);
                        if i > 0 {
                            s.act(Action::Dimensions, window, cx);
                        }
                    });
                    window.draw(cx).clear(cx);
                    window.dispatch_keystroke(Keystroke::parse("ctrl-f")?, cx);
                    ensure!(studio.read(cx).dimension_picker.is_some());
                    for key in keys.split_whitespace() {
                        window.dispatch_keystroke(Keystroke::parse(key)?, cx);
                    }
                    if i == 0 {
                        studio.update(cx, |s, cx| s.act(Action::OpenDimension, window, cx));
                    } else {
                        window.dispatch_keystroke(Keystroke::parse("enter")?, cx);
                    }
                    Ok(())
                })??;
                let start = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                    if cx.update_window(handle, |root, window, cx| -> Result<bool> {
                        window.draw(cx).clear(cx);
                        let studio = root.downcast::<Studio>().unwrap();
                        let s = studio.read(cx);
                        if s.busy {
                            return Ok(false);
                        }
                        ensure!(!s.error && s.dimension_picker.is_none(), "{}", s.status);
                        let world = s.world.as_ref().unwrap();
                        ensure!(world.dimensions[world.dimension].0 == id);
                        ensure!(s.recent.len() == i + 1 && s.recent[0].dimension == id);
                        Ok(true)
                    })?? {
                        break;
                    }
                    ensure!(start.elapsed().as_secs() < 10, "Opening {id} timed out");
                }
                let recent = crate::recent::list()?;
                ensure!(recent.len() == i + 1 && recent[0].dimension == id);
            }
            ensure!(fs::read(path.join("region/r.0.0.mca"))? == b"corrupt");
            Ok(())
        },
    )
}
