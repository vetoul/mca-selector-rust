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
    // Make two approvals against the same editor. The second run must not
    // inherit any of the first worker's shared text or file associations.
    for (button, shared) in [(drafts::WITH_DRAFTS, true), (ONCE, false)] {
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
                def g = net.querz.mcaselector.config.ConfigProvider.GLOBAL
                assert g.overlayScript.text().startsWith('import ')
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
        assert_eq!(display.desktop.as_ref().unwrap().shared.is_some(), shared);
        view.update(cx, |s, _| {
            s.busy = false;
            s.scan = None;
            s.accept_trusted_sum(selection, source, display, stats);
            assert_eq!(s.trusted_sum().unwrap().sum, 3);
        });
        while let Ok(message) = rx.try_recv() {
            assert!(matches!(
                message,
                Message::Tiles { .. } | Message::Markers(..)
            ));
        }
    }
    app.quit();
    assert_eq!(std::fs::read(terrain.join("region/r.0.0.mca"))?, original);
    assert_eq!(std::fs::read_to_string(file)?, disk);
    Ok(())
}
