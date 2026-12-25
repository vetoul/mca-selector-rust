//! Exercise per-operation sharing in GPUI and in the real Java worker.
use super::*;

#[gpui::test]
fn only_disclosed_drafts_are_part_of_a_trusted_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    view.update(cx, |s, _| {
        let active = ScriptTarget::Filter;
        s.filter.query = format!("Script: {FILTER_PROGRAM}");
        s.tools.fields = "InhabitedTime=12".into();
        s.map.overlay = Overlay::preset(Metric::Script);
        s.map.data = Metric::Script.default_data().unwrap().into();
        let plain = s.script_view(active);
        let mut notice = String::new();
        assert!(s.offer_drafts(active, &mut notice).is_none());
        assert!(notice.is_empty());
        s.tools.fields = "Script:   Ω secret draft".into();
        s.map.data = SUM_PROGRAM.into();
        let path = dir.path().join("雪.groovy");
        s.finish_script(
            ScriptTarget::Overlay,
            SUM_PROGRAM.into(),
            path.clone(),
            Ok(()),
        );
        s.map
            .install(Overlay::preset(Metric::Timestamp), String::new());
        let mut approved = plain.clone();
        let offered = s.offer_drafts(active, &mut notice).unwrap();
        assert!(notice.contains("雪.groovy") && !notice.contains("secret draft"));
        assert!(offered.filter.is_none());
        let change = offered.change.as_ref().unwrap();
        assert_eq!(change.text, "  Ω secret draft");
        assert!(change.file.is_none());
        let overlay = offered.overlay.as_ref().unwrap();
        assert_eq!(overlay.text, SUM_PROGRAM);
        assert!(
            overlay
                .file
                .as_ref()
                .is_some_and(|f| f.saved && *f.path == path)
        );
        approved.desktop.as_mut().unwrap().shared = Some(offered);
        assert!(s.matches_script_view(active, &approved));
        s.tools.fields.push('!');
        assert!(!s.matches_script_view(active, &approved));
        assert!(s.matches_script_view(active, &plain));
        assert!(!path.exists());
    });
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 JAR and Java"]
fn desktop_approval_shares_drafts_only_for_one_requested_run() -> Result<()> {
    use crate::recent::scripts as recent;
    use ScriptTarget::{Change, Filter, Overlay as OverlayScript};

    // Keep script history in an isolated child, even when run outside the
    // optional-test harness. No existing databases are opened or cleared.
    const CHILD: &str = "MCA_SELECTOR_HISTORY_TEST_DIR";
    let Some(profile) = std::env::var_os(CHILD) else {
        let tmp = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--nocapture",
                "desktop_approval_shares_drafts_only_for_one_requested_run",
            ])
            .env("LOCALAPPDATA", tmp.path())
            .env("APPDATA", tmp.path())
            .env(CHILD, tmp.path())
            .status()?;
        ensure!(status.success() && tmp.path().join("MCA Selector/recent.sqlite").is_file());
        return Ok(());
    };
    ensure!(Some(profile.clone()) == std::env::var_os("LOCALAPPDATA"));
    ensure!(
        !PathBuf::from(profile)
            .join("MCA Selector/recent.sqlite")
            .exists()
    );
    let jar = PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Specify the trusted 2.9 JAR")?,
    );
    let dir = tempfile::tempdir()?;
    let terrain = dir.path().join("Generated");
    fixture::generate(&terrain, 1, false)?;
    let original = std::fs::read(terrain.join("region/r.0.0.mca"))?;
    let world = Arc::new(World::open(&terrain)?);
    let file = dir.path().join("雪.groovy");
    let disk = "throw new AssertionError('file reopened')";
    std::fs::write(&file, disk)?;
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|win, cx| Studio::empty(None, win, cx));
    // Record a save with a mixed dimension layout, then disconnect it.
    // The Java worker must receive the original list without probing it.
    let other = dir.path().join("離線");
    let newer = other.join("dimensions/minecraft/the_nether");
    let older = other.join("DIM-1");
    std::fs::create_dir_all(newer.join("region"))?;
    std::fs::create_dir_all(older.join("region"))?;
    let past = World::open_dimension(&other, Some("dimensions/minecraft/the_nether"))?;
    let hidden = dir.path().join("offline");
    let missing = dir.path().join("missing");
    recent::record(Filter, &file)?;
    recent::record(Filter, &missing.join("new.groovy"))?;
    recent::record(Change, &missing.join("change.groovy"))?;
    // Each permission is independent. The ordinary run following a shared
    // one cannot inherit paths, source text, or a worker's map mutations.
    for (button, paths, worlds) in [
        (drafts::WITH_DRAFTS, true, true),
        (drafts::WITH_DRAFTS, false, false),
        (ONCE, true, false),
        (ONCE, false, true),
        (ONCE, false, false),
    ] {
        crate::recent::record(&past)?;
        crate::recent::record(&world)?;
        std::fs::rename(&other, &hidden)?;
        let shared = button == drafts::WITH_DRAFTS;
        recent::record(OverlayScript, &missing.join("overlay.groovy"))?;
        let (tx, rx) = async_channel::unbounded();
        view.update_in(cx, |s, win, cx| {
            ui_language::set(0);
            s.accept_index(world.clone());
            s.camera.scale = viewport::TERRAIN_SCALE / 2.;
            s.apply(Arc::new(strip()));
            s.filter.query = "Script:   throw new AssertionError()".into();
            s.finish_script(
                ScriptTarget::Filter,
                "  throw new AssertionError()".into(),
                file.clone(),
                Ok(()),
            );
            s.tools.fields = "Script: // change draft Δ".into();
            s.map.overlay = Overlay::preset(Metric::Script);
            s.map.data = format!(
                r#"{SUM_PROGRAM}
                assert net.querz.mcaselector.config.ConfigProvider.DEFAULT_WORLD == null
                def g = net.querz.mcaselector.config.ConfigProvider.GLOBAL
                assert g.overlayScript.text().startsWith('import ')
                if ({worlds}) {{
                    def recent = g.getRecentWorlds()
                    assert recent.size()==2 && recent.lastKey() instanceof Long
                    assert recent.lastEntry().value.recentWorld().name == 'Generated'
                    def past = recent.firstEntry().value
                    assert past.recentWorld().name == 'the_nether'
                    assert past.dimensionDirectories()*.name == ['the_nether','DIM-1']
                    recent.clear()
                }} else {{
                    assert g.getRecentWorlds().isEmpty()
                }}
                if ({paths}) {{
                    def filters = g.getRecentFilterScripts()
                    assert filters.descendingMap().values()*.name == ['new.groovy', '雪.groovy']
                    assert filters.lastKey() instanceof Long && filters.lastKey() > 1000000000000L
                    assert g.getRecentChangeScripts().values()*.name == ['change.groovy']
                    assert g.getRecentOverlayScripts().values()*.name == ['overlay.groovy']
                    filters.clear()
                }} else {{
                    assert g.getRecentFilterScripts().isEmpty()
                    assert g.getRecentChangeScripts().isEmpty()
                    assert g.getRecentOverlayScripts().isEmpty()
                }}
                if ({shared}) {{
                    assert g.filterScript.text() == '  throw new AssertionError()'
                    assert g.filterScript.saved() && g.filterScript.file().name == '雪.groovy'
                    assert g.changeScript.text() == '// change draft Δ'
                    assert !g.changeScript.saved() && g.changeScript.file() == null
                }} else {{
                    assert g.filterScript.text().empty && g.filterScript.file() == null
                    assert g.changeScript.text().empty && g.changeScript.file() == null
                }}"#
            );
            s.tx = tx;
            Request::capture(s, Run::Sum)
                .unwrap()
                .confirm(jar.clone(), s, win, cx);
        });
        if paths || worlds {
            cx.simulate_prompt_answer(RECENT_PATHS);
            cx.run_until_parked();
            cx.simulate_prompt_answer(match (paths, worlds) {
                (true, true) => history::BOTH,
                (true, false) => history::SCRIPT_PATHS,
                _ => history::WORLD_PATHS,
            });
            cx.run_until_parked();
            let (_, notice) = cx.pending_prompt().context("Missing history approval")?;
            assert_eq!(
                notice.contains(SHARE_PATHS) && notice.contains("Filter chunks · 2"),
                paths
            );
            assert_eq!(
                notice.contains(history::SHARE_WORLDS) && notice.contains("World folders · 2"),
                worlds
            );
            view.read_with(cx, |s, _| assert!(!s.busy && s.scan.is_none()));
        }
        cx.simulate_prompt_answer(button);
        cx.run_until_parked();
        let start = std::time::Instant::now();
        // Background tile and marker replies can arrive before the JVM starts.
        let result = loop {
            match rx.try_recv() {
                Ok(Message::Job(result)) => break result,
                Ok(Message::Tiles { .. } | Message::Markers(..)) => (),
                Ok(_) => anyhow::bail!("Unexpected job while summing"),
                Err(async_channel::TryRecvError::Closed) => anyhow::bail!("Job channel closed"),
                Err(async_channel::TryRecvError::Empty) => (),
            }
            ensure!(
                start.elapsed().as_secs() < 90,
                "No job result after {button}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let Update::TrustedSum(selection, source, display, stats) = result? else {
            anyhow::bail!("Expected an overlay sum");
        };
        let settings = display.desktop.as_ref().unwrap();
        assert_eq!(settings.shared.is_some(), shared);
        assert_eq!(settings.history.is_some(), paths);
        assert_eq!(settings.worlds.is_some(), worlds);
        assert_eq!(crate::recent::worlds::snapshot()?.entries.len(), 2);
        assert!(!other.exists());
        std::fs::rename(&hidden, &other)?;
        assert_eq!(recent::list(Filter)?.len(), 2);
        view.update(cx, |s, _| {
            s.busy = false;
            s.scan = None;
            s.accept_trusted_sum(selection, source, *display, stats);
            assert_eq!(s.trusted_sum().unwrap().sum, 3);
        });
        recent::clear(OverlayScript)?;
        view.read_with(cx, |s, _| assert_eq!(s.trusted_sum().is_none(), paths));
        crate::recent::clear()?;
        view.read_with(cx, |s, _| {
            assert_eq!(s.trusted_sum().is_none(), paths || worlds)
        });
        while let Ok(message) = rx.try_recv() {
            assert!(matches!(
                message,
                Message::Tiles { .. } | Message::Markers(..)
            ));
        }
    }
    // Approval after the displayed snapshot changed must be discarded.
    view.update_in(cx, |s, win, cx| {
        Request::capture(s, Run::Sum)
            .unwrap()
            .confirm(jar, s, win, cx);
    });
    cx.simulate_prompt_answer(RECENT_PATHS);
    cx.run_until_parked();
    cx.simulate_prompt_answer(history::SCRIPT_PATHS);
    cx.run_until_parked();
    recent::clear(Filter)?;
    cx.simulate_prompt_answer(ONCE);
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert!(!s.busy && s.scan.is_none()));
    assert!(!missing.exists());
    app.quit();
    assert_eq!(std::fs::read(terrain.join("region/r.0.0.mca"))?, original);
    assert_eq!(std::fs::read_to_string(file)?, disk);
    Ok(())
}
