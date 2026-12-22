use super::*;
use anyhow::{Context as _, Result, ensure};
use mca_selector::{fixture, query::Query};

const FILTER_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
boolean filter(ChunkData c) {
    assert c.selected()
    assert c.location().getZ() == 0
    return c.location().getX() == 1
}";
const SUM_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData c) { return c.location().getX() - 2 }";
const CHANGE_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
void apply(ChunkData c) {
    c.region().getData().putLong('InhabitedTime', c.selected() ? 50001L : 50002L)
}";

fn strip() -> Selection {
    let mut selection = Selection::default();
    for x in [0, 1, 2, 8] {
        selection.set(x, 0, true);
    }
    selection
}

#[test]
fn every_language_has_a_trust_warning_and_explicit_commands() {
    for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
        ui_language::set(i);
        for key in [FILTER, CHANGE, SUM, CHOOSE, WARNING, ONCE] {
            assert_eq!(tr(key) == key, i == 0, "{} {key}", lang.code);
        }
        assert!(tr(WARNING).contains("JAR"), "{}", lang.code);
    }
    ui_language::set(0);
}

#[gpui::test]
fn cancelled_or_stale_trust_prompts_cannot_start_a_job(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Generated");
    fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    let jar = dir.path().join("never-loaded.jar");
    for case in 0..=8 {
        view.update_in(cx, |s, win, cx| {
            s.accept_index(world.clone());
            s.camera.scale = viewport::TERRAIN_SCALE / 2.;
            s.apply(Arc::new(strip()));
            s.filter.query = format!("Script: {FILTER_PROGRAM}");
            s.tools.fields = format!("Script: {CHANGE_PROGRAM}");
            s.map.overlay = Overlay::preset(Metric::Script);
            s.map.data = SUM_PROGRAM.into();
            let run = match case {
                5 | 6 => Run::Change(ChangeScope::Dimension),
                7 | 8 => Run::Sum,
                _ => Run::Filter,
            };
            let request = Request::capture(s, run).unwrap();
            assert!(request.current(s));
            request.confirm(jar.clone(), s, win, cx);
            match case {
                0 => (),
                1 => s.filter.query.push(' '),
                2 => s.filter.radius = "1".into(),
                3 => s.filter.mode = Combine::Add,
                4 => s.filter.within = true,
                5 => s.tools.fields.clear(),
                6 => s.accept_index(Arc::new(World::open(&path).unwrap())),
                7 => s.map.overlay = Overlay::preset(Metric::Timestamp),
                8 => s.apply(Arc::new(Selection::default())),
                _ => unreachable!(),
            }
        });
        cx.simulate_prompt_answer(if case == 0 { "Cancel" } else { ONCE });
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(
                !s.busy && s.scan.is_none() && s.writing.is_none() && !s.error,
                "case {case}"
            );
        });
    }

    // Positive control. Confirming the unchanged request must start exactly
    // one scan. Use a missing JAR so this test never launches a runtime.
    // Keep system threads away from GPUI's simulated executor.
    let (tx, rx) = async_channel::unbounded();
    view.update_in(cx, |s, win, cx| {
        s.tx = tx;
        s.apply(Arc::new(strip()));
        let request = Request::capture(s, Run::Filter).unwrap();
        request.confirm(jar, s, win, cx);
    });
    cx.simulate_prompt_answer(ONCE);
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert!(s.busy && s.scan.is_some() && s.writing.is_none());
    });
    let start = std::time::Instant::now();
    loop {
        if let Ok(message) = rx.try_recv() {
            let Message::Job(Err(error)) = message else {
                panic!("missing JAR should fail validation");
            };
            assert!(format!("{error:#}").contains("Expected a trusted MCA Selector jar"));
            break;
        }
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(rx.is_empty());
}

#[gpui::test]
fn a_groovy_total_belongs_to_one_script_selection_and_world(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Generated");
    fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    view.update(cx, |s, _| {
        s.accept_index(world.clone());
        s.apply(Arc::new(strip()));
        s.camera.scale = viewport::TERRAIN_SCALE / 2.;
        let old = s.selected.clone();
        s.map.overlay = Overlay::preset(Metric::Script);
        s.map.data = SUM_PROGRAM.into();
        let stats = Statistics {
            count: 4,
            sum: 3,
            min: -2,
            max: 6,
        };
        s.accept_trusted_sum(old.clone(), SUM_PROGRAM.into(), stats);
        assert_eq!(s.trusted_sum(), Some(stats));
        s.map.data.push(' ');
        assert_eq!(s.trusted_sum(), None);
        s.map.data.pop();
        s.apply(Arc::new(Selection::default()));
        s.accept_trusted_sum(old, SUM_PROGRAM.into(), stats);
        assert_eq!(s.trusted_sum(), None);
        s.apply(Arc::new(strip()));
        s.accept_trusted_sum(s.selected.clone(), SUM_PROGRAM.into(), stats);
        assert_eq!(s.trusted_sum(), Some(stats));
        s.accept_index(world);
        assert_eq!(s.trusted_sum(), None);
    });
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 JAR and Java"]
fn trusted_desktop_operations_match_the_requested_scope() -> Result<()> {
    let jar = PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Specify the trusted 2.9 JAR")?,
    );
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Generated");
    fixture::generate(&root, 1, false)?;
    let world = Arc::new(World::open(&root)?);
    let region = root.join("region/r.0.0.mca");
    let original = std::fs::read(&region)?;
    let selected = Arc::new(strip());
    let filter = filter_panel::Filter {
        within: true,
        mode: Combine::Subtract,
        radius: "1".into(),
        ..Default::default()
    };
    let left =
        filter.trusted_select(&world, &selected, &Default::default(), &jar, FILTER_PROGRAM)?;
    let mut expected = Selection::default();
    expected.set(8, 0, true);
    assert_eq!(left, expected);
    let stats =
        Overlay::trusted_statistics(&jar, SUM_PROGRAM, &world, &selected, &Default::default())?;
    assert_eq!(
        stats,
        Statistics {
            count: 4,
            sum: 3,
            min: -2,
            max: 6
        }
    );
    for (scope, value, count) in [
        (ChangeScope::Selected, 50001, 4),
        (ChangeScope::Dimension, 50002, 1024),
    ] {
        let output = dir.path().join(scope.label());
        let job = jobs::OutputJob {
            writers: 2,
            progress: Arc::default(),
        };
        let update = change(
            &job,
            &world,
            selected.clone(),
            scope,
            &jar,
            CHANGE_PROGRAM,
            &output,
        )?;
        ensure!(matches!(update, Update::Done(_)));
        let copy = World::open(&output)?;
        let changed = Query::parse(&format!("InhabitedTime = {value}"))?.run(&copy, None)?;
        assert_eq!(copy.count_selected(&changed), count);
        if matches!(scope, ChangeScope::Selected) {
            assert_eq!(changed, *selected);
            assert!(
                Query::parse("InhabitedTime = 579")?
                    .run(&copy, None)?
                    .contains(3, 0)
            );
        }
        assert_eq!(std::fs::read(&region)?, original);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU to read back the compact script actions"]
fn compact_trusted_scripts_in_every_language() -> Result<()> {
    compact_layout::compact_async("MCA_SELECTOR_GROOVY_FRAMES", async |cx, handle, output| {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Generated");
        fixture::generate(&path, 1, false)?;
        let world = Arc::new(World::open(&path)?);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            for (name, run, panel) in [
                ("filter", Run::Filter, ScrollPanel::Selection),
                (
                    "change",
                    Run::Change(ChangeScope::Selected),
                    ScrollPanel::Tools,
                ),
                ("sum", Run::Sum, ScrollPanel::View),
            ] {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(index);
                        s.accept_index(world.clone());
                        s.camera.scale = viewport::TERRAIN_SCALE / 2.;
                        s.apply(Arc::new(strip()));
                        s.tools_open = run.target() == ScriptTarget::Change;
                        s.map.open = run.target() == ScriptTarget::Overlay;
                        s.map.section = map_controls::Section::Overlay;
                        s.map.overlay = Overlay::preset(Metric::Script);
                        s.map.data = SUM_PROGRAM.into();
                        s.accept_trusted_sum(
                            s.selected.clone(),
                            SUM_PROGRAM.into(),
                            Statistics {
                                count: 4,
                                sum: 3,
                                min: -2,
                                max: 6,
                            },
                        );
                        s.filter.options = true;
                        s.filter.query = format!("Script: {FILTER_PROGRAM}");
                        s.tools.fields = format!("Script: {CHANGE_PROGRAM}");
                        s.panel_scroll(panel).set_offset(Default::default());
                        s.scripts.recent = Some((run.target(), Vec::new()));
                        s.scripts.reveal.set(true);
                        cx.notify();
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    let scroll = s.panel_scroll(panel);
                    ensure!(
                        !s.scripts.reveal.get() && scroll.max_offset().x <= px(1.),
                        "{} {name} script controls",
                        lang.code
                    );
                    ensure!(Request::capture(s, run).is_some_and(|request| request.current(s)));
                    let frame = win.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{}-{name}.png", lang.code)))?;
                    }
                    Ok(())
                })??;
            }
        }
        Ok(())
    })
}
