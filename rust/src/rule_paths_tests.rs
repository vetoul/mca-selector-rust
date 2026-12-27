use super::*;
use mca_selector::{fixture, query::Query};
use std::fs;

fn drop_paths(cx: &mut VisualTestContext, paths: &[PathBuf]) {
    let position = point(px(65.), px(275.));
    let paths = ExternalPaths(paths.iter().cloned().collect());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    cx.simulate_event(FileDropEvent::Pending { position });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.simulate_event(FileDropEvent::Ended);
    cx.run_until_parked();
}

fn rules<'a>(
    query: &str,
    world: Arc<World>,
    cx: &'a mut TestAppContext,
) -> (Entity<Studio>, &'a mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.accept_index(world);
        s.filter.query = query.into();
        let mut selection = Selection::default();
        selection.set(3, 4, true);
        s.change(selection);
        s
    });
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Edit::Open), win, cx);
        s.act(Action::Edit(Field::RuleValue), win, cx);
    });
    (view, cx)
}

fn checked_draft<'a>(s: &'a Studio, query: &str) -> &'a Builder {
    assert!(!s.busy && s.writing.is_none() && s.opening_from.is_none());
    assert!(s.selected.contains(3, 4) && s.unsaved_selection());
    assert_eq!(s.filter.query, query);
    let draft = s.builder.as_ref().unwrap();
    assert!(draft.pending_path.is_none());
    draft
}

#[gpui::test]
fn explorer_csv_over_rule_edits_only_the_draft(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Isles");
    fixture::generate(&dir, 2, false).unwrap();
    let world = Arc::new(World::open(&dir).unwrap());
    let csv = tmp.path().join("雪 AND (a;b).CSV");
    let bytes = b"0;0;1;0\n";
    fs::write(&csv, bytes).unwrap();
    let missing = tmp.path().join("missing.csv");
    let query = r#"Selection = "previous.csv""#;
    // GPUI's single-thread test scheduler cannot receive map tile events
    // from Rayon. Evaluate the finished query against the populated fixture
    // separately. The Windows test also drives drops on a live terrain map.
    let empty = tmp.path().join("empty");
    fs::create_dir_all(empty.join("region")).unwrap();
    let (view, cx) = rules(query, Arc::new(World::open(&empty).unwrap()), cx);
    drop_paths(cx, &[dir.clone(), missing.clone()]);
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, query).value(), "previous.csv");
        assert!(s.error && s.editing.is_some());
    });
    drop_paths(cx, &[dir, missing, csv.clone()]);
    cx.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, query).value(), "previous.csv")
    });
    cx.simulate_keystrokes("ctrl-y");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(checked_draft(s, query).value(), csv.to_str().unwrap());
        assert!(!s.error && s.editing.is_none());
        s.act(Action::Rules(Edit::Use), win, cx);
        assert!(s.builder.is_none() && s.selected.contains(3, 4));
        let result = Query::parse(&s.filter.query)
            .unwrap()
            .run(&world, None)
            .unwrap();
        assert!(result.contains(1, 0) && !result.contains(3, 4));
    });
    assert_eq!(fs::read(csv).unwrap(), bytes);
    assert!(!cx.has_pending_prompt());
}

#[gpui::test]
fn player_folder_uses_the_dimension_and_keeps_explicit_overrides(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("DIM-1/region")).unwrap();
    fs::create_dir_all(root.join("dimensions/minecraft/the_nether/region")).unwrap();
    let world =
        Arc::new(World::open_dimension(root, Some("dimensions/minecraft/the_nether")).unwrap());
    let players = root.join("players; 原版");
    fs::create_dir(&players).unwrap();
    let record = players.join("00000000-0000-0002-0000-000000000003.dat");
    let bytes = fastnbt::to_bytes(&fastnbt::nbt!({
        "Dimension":"minecraft:the_nether","Pos":[16.1,64.0,0.0],
        "SpawnDimension":-1,"SpawnX":0,"SpawnZ":16
    }))
    .unwrap();
    fs::write(&record, &bytes).unwrap();
    let fixture_dir = tmp.path().join("Isles");
    fixture::generate(&fixture_dir, 2, false).unwrap();
    let terrain = World::open(&fixture_dir).unwrap();
    let query = "PlayerLocation contains @world";
    let (view, cx) = rules(query, world, cx);
    drop_paths(cx, &[root.to_owned()]);
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, query).value(), "@world");
        assert!(s.error && s.editing.is_some());
    });
    drop_paths(cx, &[root.to_owned(), players.clone()]);
    view.update_in(cx, |s, win, cx| {
        assert!(!s.error && s.editing.is_none());
        assert_eq!(
            *checked_draft(s, query).value(),
            format!("{};minecraft:the_nether", players.display())
        );
        let draft = s.builder.as_ref().unwrap();
        assert_eq!(draft.rule_path(), players.to_str());
        let positions = Query::parse(&draft.root.source().unwrap())
            .unwrap()
            .run(&terrain, None)
            .unwrap();
        assert!(positions.contains(1, 0) && !positions.contains(0, 1));
        s.act(Action::Rules(Edit::CurrentWorld), win, cx);
        assert_eq!(checked_draft(s, query).value(), "@world");
        s.act(Action::Rules(Edit::Cancel), win, cx);
        assert_eq!(s.filter.query, query);
        s.filter.query = r#"PlayerSpawn !contains "old;-1""#.into();
        s.act(Action::Rules(Edit::Open), win, cx);
    });
    drop_paths(cx, std::slice::from_ref(&players));
    view.update_in(cx, |s, win, cx| {
        let draft = checked_draft(s, r#"PlayerSpawn !contains "old;-1""#);
        assert_eq!(*draft.value(), format!("{};-1", players.display()));
        s.act(Action::Rules(Edit::Use), win, cx);
        assert_eq!(
            s.filter.query,
            format!(r#"PlayerSpawn !contains "{};-1""#, players.display())
        );
        let outside_spawn = Query::parse(&s.filter.query)
            .unwrap()
            .run(&terrain, None)
            .unwrap();
        assert!(outside_spawn.contains(1, 0) && !outside_spawn.contains(0, 1));
    });
    assert_eq!(fs::read(&record).unwrap(), bytes);
    assert!(!cx.has_pending_prompt());
}

#[gpui::test]
fn opening_query_rejects_pending_and_dropped_paths(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let csv = tmp.path().join("actual.csv");
    fs::write(&csv, b"0;0").unwrap();
    let original = r#"Selection != "old.csv""#;
    let (view, cx) = rules(original, world, cx);
    view.update_in(cx, |s, win, cx| {
        let files = ExternalPaths([csv.clone()].into_iter().collect());
        s.choose_rule_path(Some(files), win, cx);
        s.act(Action::Rules(Edit::Query), win, cx);
    });
    cx.run_until_parked();
    drop_paths(cx, &[csv]);
    view.read_with(cx, |s, _| {
        let draft = checked_draft(s, original);
        assert_eq!(draft.query.as_deref(), Some(original));
        assert!(draft.source_kind().is_none());
    });
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        let draft = checked_draft(s, original);
        assert_eq!(draft.value(), "old.csv");
        assert!(!draft.available(false));
    });
}

#[gpui::test]
fn late_path_checks_cannot_change_a_newer_edit(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let csv = tmp.path().join("actual.csv");
    fs::write(&csv, b"0;0").unwrap();
    let input = || Some(ExternalPaths([csv.clone()].into_iter().collect()));
    let original = r#"Selection != "old.csv""#;
    let (view, cx) = rules(original, world, cx);
    view.update_in(cx, |s, win, cx| {
        s.choose_rule_path(input(), win, cx);
        s.act(Action::Rules(Edit::Run), win, cx);
        assert!(s.error && !s.busy);
        s.act(Action::Rules(Edit::Cancel), win, cx);
        s.act(Action::Rules(Edit::Open), win, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |s, win, cx| {
        assert_eq!(checked_draft(s, original).value(), "old.csv");
        s.choose_rule_path(input(), win, cx);
        s.act(Action::Edit(Field::RuleValue), win, cx);
        s.replace_text_in_range(None, "typed.csv", win, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, original).value(), "typed.csv")
    });
    view.update_in(cx, |s, win, cx| {
        s.choose_rule_path(input(), win, cx);
        s.act(Action::Rules(Edit::Undo), win, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, original).value(), "old.csv")
    });
    cx.simulate_keystrokes("ctrl-y");
    view.read_with(cx, |s, _| {
        assert_eq!(checked_draft(s, original).value(), "typed.csv")
    });
}

#[gpui::test]
fn only_the_latest_path_request_can_change_the_selected_rule(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let original = r#"Selection = "original.csv" AND xPos = 12"#;
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.accept_index(world);
        s.filter.query = original.into();
        s
    });
    let first = tmp.path().join("first.csv");
    let last = tmp.path().join("second.csv");
    fs::write(&first, "0;0").unwrap();
    fs::write(&last, "1;1").unwrap();
    let paths = |file: &Path| Some(ExternalPaths([file.to_owned()].into_iter().collect()));
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Edit::Open), win, cx);
        s.act(Action::Rules(Edit::Select(1)), win, cx);
        s.choose_rule_path(paths(&first), win, cx);
        s.finish_rule_path(Kind::Selection, PathCheck::Cancelled, win);
        assert_eq!(s.builder.as_ref().unwrap().value(), "original.csv");
        s.choose_rule_path(paths(&first), win, cx);
        s.choose_rule_path(paths(&last), win, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |s, win, cx| {
        let draft = s.builder.as_ref().unwrap();
        assert!(draft.pending_path.is_none());
        assert_eq!(draft.value(), last.to_str().unwrap());
        assert_eq!(s.filter.query, original);
        s.choose_rule_path(paths(&first), win, cx);
        s.act(Action::Rules(Edit::Select(2)), win, cx);
    });
    cx.run_until_parked();
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.builder.as_ref().unwrap().value(), "12");
        s.act(Action::Rules(Edit::Use), win, cx);
        assert_eq!(
            s.filter.query,
            format!(r#"Selection = "{}" AND xPos = 12"#, last.display())
        );
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI file drops and readback"]
fn compact_rule_drops_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    use std::time::{Duration, Instant};

    compact_layout::compact_async(
        "MCA_SELECTOR_RULE_PATH_FRAMES",
        async move |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("Isles");
            fixture::generate(&folder, 1, false)?;
            let world = Arc::new(World::open(&folder)?);
            let csv = temp.path().join("North & south.csv");
            let players = temp.path().join("playerdata");
            fs::write(&csv, "0;0;1;0\n")?;
            fs::create_dir(&players)?;
            fs::write(
                players.join("00000000-0000-0002-0000-000000000003.dat"),
                fastnbt::to_bytes(&fastnbt::nbt!({"SpawnX": 0, "SpawnZ": 16}))?,
            )?;
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                for (name, query, path) in [
                    ("selection", r#"Selection = "old.csv""#, &csv),
                    ("players", "PlayerSpawn contains @world", &players),
                ] {
                    let expected = if path == &csv {
                        path.display().to_string()
                    } else {
                        format!("{};minecraft:overworld", path.display())
                    };
                    cx.update_window(handle, |root, win, cx| {
                        let view = root.downcast::<Studio>().unwrap();
                        view.update(cx, |s, cx| {
                            ui_language::set(locale);
                            s.accept_index(world.clone());
                            s.filter.query = query.into();
                            s.act(Action::Rules(Edit::Open), win, cx);
                        });
                        win.draw(cx).clear(cx);
                        let position = point(px(100.), px(260.));
                        let paths = ExternalPaths([path.clone()].into_iter().collect());
                        for event in [
                            FileDropEvent::Entered { position, paths },
                            FileDropEvent::Pending { position },
                            FileDropEvent::Submit { position },
                            FileDropEvent::Ended,
                        ] {
                            win.dispatch_event(event.to_platform_input(), cx);
                        }
                    })?;
                    let start = Instant::now();
                    loop {
                        let done = cx.update_window(handle, |root, _, cx| {
                            root.downcast::<Studio>()
                                .unwrap()
                                .read(cx)
                                .builder
                                .as_ref()
                                .is_none_or(|b| b.pending_path.is_none())
                        })?;
                        if done {
                            break;
                        }
                        ensure!(start.elapsed().as_secs() < 5, "Drop timed out");
                        cx.background_executor()
                            .timer(Duration::from_millis(5))
                            .await;
                    }
                    cx.update_window(handle, |root, win, cx| -> Result<()> {
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let view = root.downcast::<Studio>().unwrap();
                        let s = view.read(cx);
                        ensure!(
                            !s.busy && !s.error && s.filter.query == query && s.count == 0,
                            "{}",
                            s.status
                        );
                        ensure!(
                            s.builder.as_ref().is_some_and(|b| *b.value() == expected),
                            "Missing {name} drop in {}",
                            lang.code
                        );
                        let frame = win.render_to_image()?;
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{name}-{}.png", lang.code)))?;
                        }
                        view.update(cx, |s, cx| s.act(Action::Rules(Edit::Cancel), win, cx));
                        Ok(())
                    })??;
                }
            }
            Ok(())
        },
    )
}
