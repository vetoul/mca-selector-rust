use super::*;
use map_controls::Section;
use mca_selector::overlay::Overlay;

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
    ui_language::set(0);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.accept_index(world);
        s.map = Settings::default();
        s.control(Control::Section(Section::Overlay));
        s
    });
    (tmp, view, cx)
}

fn find(target: Target) -> Action {
    Action::Map(Control::FindOverlay(target))
}

#[gpui::test]
fn choose_metric_once_without_rendering_intermediate_overlays(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    let epoch = view.update_in(cx, |s, _, cx| {
        s.map.overlay.smooth = true;
        s.map.high = "1 hour".into();
        s.map.remember().unwrap();
        s.map.high = "unfinished".into();
        cx.notify();
        s.epoch
    });
    cx.run_until_parked();
    let button = overlay_controls::METRIC_BUTTON
        .get()
        .expect("visible metric");
    cx.simulate_click(button.center(), Default::default());
    view.read_with(cx, |s, _| {
        assert!(s.overlay_search() == Some(Target::OverlayMetric))
    });
    cx.simulate_input("nothing here");
    cx.simulate_keystrokes("enter escape pagedown pageup escape");
    view.update_in(cx, |s, win, cx| {
        assert!(s.overlay_search().is_none());
        assert_eq!(s.map.high, "unfinished");
        assert_eq!(s.epoch, epoch);
        s.act(find(Target::OverlayMetric), win, cx);
    });
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.high, "unfinished");
        assert_eq!(s.epoch, epoch);
        s.act(find(Target::OverlayMetric), win, cx);
    });
    cx.simulate_input("#blocks");
    let bounds = view.read_with(cx, |s, _| {
        assert_eq!(s.epoch, epoch);
        let results = &s.field_search[Target::OverlayMetric as usize];
        assert_eq!(results.focused_id(), Some("#Blocks"));
        results.scroll.0.borrow().base_handle.bounds()
    });
    cx.simulate_click(bounds.origin + point(px(45.), px(24.)), Default::default());
    view.update_in(cx, |s, win, cx| {
        assert!(s.map.active && s.map.overlay.smooth && s.editing.is_none());
        assert_eq!(s.epoch, epoch + 1);
        assert_eq!(s.map.overlay.metric, Metric::Blocks);
        assert_eq!(s.map.data, "stone");
        assert_eq!(s.map.high, "16384");
        assert_eq!(s.map.presets.len(), 1);
        s.act(Action::Map(Control::Cycle), win, cx);
        assert_eq!(s.map.overlay.metric, Metric::Path);
        s.act(Action::Map(Control::Group), win, cx);
        assert!(!s.map.active);
        s.act(Action::Map(Control::Group), win, cx);
        assert_eq!(s.map.overlay.metric, Metric::InhabitedTime);
        assert!(s.map.active);
    });
}

#[gpui::test]
fn preserve_scripts_and_ignore_clicks_after_leaving_the_view(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    let draft = "unfinished(\n// 雪";
    view.update_in(cx, |s, win, cx| {
        s.install_metric(Metric::Script);
        s.map.data = draft.into();
        s.act(find(Target::OverlayMetric), win, cx);
    });
    cx.simulate_input("average height");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.overlay.metric, Metric::AverageHeight);
        assert_eq!(s.map.script_source(), draft);
        s.act(find(Target::OverlayMetric), win, cx);
    });
    cx.simulate_input("script");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.overlay.metric, Metric::Script);
        assert_eq!(s.map.data, draft);
        assert!(!s.map.active && s.scripts.map_session.is_none());
        let epoch = s.epoch;
        s.act(find(Target::OverlayBlock), win, cx);
        assert!(s.editing.is_none());
        s.act(find(Target::OverlayMetric), win, cx);
        s.act(Action::Map(Control::Panel), win, cx);
        s.act(
            Action::Map(Control::PickOverlay(Target::OverlayMetric, Some("Path"))),
            win,
            cx,
        );
        assert_eq!(s.epoch, epoch);
        assert_eq!(s.map.data, draft);
        assert!(s.overlay_search().is_none() && !s.map.open && !s.busy);
    });
}

#[gpui::test]
fn block_picker_edits_only_the_draft_until_applied(cx: &mut TestAppContext) {
    let (tmp, view, cx) = setup(cx);
    let original = "'mod:ore', 'minecraft:stone'  ";
    let expected = "'mod:ore', 'minecraft:red_wool'  ";
    let (epoch, before) = view.update_in(cx, |s, win, cx| {
        s.install_metric(Metric::Blocks);
        s.map.data = original.into();
        s.act(find(Target::OverlayBlock), win, cx);
        assert_eq!(
            s.field_search[Target::OverlayBlock as usize].focused_id(),
            Some("stone")
        );
        (s.epoch, s.map.current().unwrap())
    });
    cx.simulate_input("#35:14");
    view.update_in(cx, |s, win, cx| {
        s.act(
            Action::Map(Control::PickOverlay(Target::OverlayAdd, Some("sand"))),
            win,
            cx,
        );
        s.act(Action::Map(Control::Cycle), win, cx);
    });
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| assert_eq!(s.map.data, expected));
    cx.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |s, _| assert_eq!(s.map.data, original));
    cx.simulate_keystrokes("ctrl-y");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.data, expected);
        assert_eq!(s.map.current().unwrap(), before);
        s.act(find(Target::OverlayAdd), win, cx);
    });
    cx.simulate_input("red wool");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.data, expected);
        s.act(find(Target::OverlayAdd), win, cx);
    });
    cx.simulate_input("gold block");
    cx.simulate_keystrokes("enter escape");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.data, expected);
        s.act(find(Target::OverlayAdd), win, cx);
    });
    cx.simulate_input("gold block");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        assert_eq!(s.map.data, format!("{expected},gold_block"));
        assert_eq!(s.epoch, epoch);
        assert_eq!(s.map.current().unwrap(), before);
    });
    cx.simulate_keystrokes("enter");
    let after = view.read_with(cx, |s, _| {
        assert!(!s.error && !s.busy && s.writing.is_none(), "{}", s.status);
        assert_eq!(s.epoch, epoch + 1);
        s.map.current().unwrap()
    });
    check_counts(tmp.path(), before, after).unwrap();
}

fn check_counts(root: &std::path::Path, before: Overlay, after: Overlay) -> anyhow::Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};
    let path = root.join("region/r.0.0.mca");
    let mut out = Writer::create(&path)?;
    for (x, name) in [
        "minecraft:stone",
        "minecraft:red_wool",
        "minecraft:gold_block",
        "mod:ore",
        "minecraft:air",
    ]
    .into_iter()
    .enumerate()
    {
        let tag = nbt!({"DataVersion":3465, "xPos":x as i32,"zPos":0,"Status":"minecraft:full",
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":name}]}}]});
        out.push(x, 77, &encode(&fastnbt::to_bytes(&tag)?)?)?;
    }
    out.finish()?;
    let bytes = std::fs::read(&path)?;
    assert_eq!(&before.read(root, Region(0, 0))?[..5], &[4096, 0, 0, 0, 0]);
    assert_eq!(
        &after.read(root, Region(0, 0))?[..5],
        &[0, 4096, 4096, 4096, 0]
    );
    assert_eq!(bytes, std::fs::read(&path)?);
    Ok(())
}

#[test]
fn overlay_search_finds_every_translated_title_and_command_id() {
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        ui_language::set(index);
        let target = Target::OverlayMetric;
        let all = target.hits("");
        assert_eq!(all.len(), Metric::ALL.len());
        for (metric, hit) in Metric::ALL.into_iter().zip(all) {
            assert_eq!(hit.id, metric.name());
            assert_eq!(hit.label, ui_language::metric_label(metric));
            for query in [hit.id, hit.label] {
                assert_eq!(target.hits(query)[0].id, hit.id, "{} {query}", lang.code);
            }
        }
    }
    ui_language::set(0);
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_overlay_picker_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    compact_layout::compact_async(
        "MCA_SELECTOR_OVERLAY_PICKER_FRAMES",
        async |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("Isles");
            mca_selector::fixture::generate(&folder, 1, true)?;
            let world = Arc::new(World::open(&folder)?);
            let enter = Keystroke::parse("enter").unwrap();
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    let epoch = studio.update(cx, |s, cx| {
                        ui_language::set(locale);
                        s.accept_index(world.clone());
                        s.map = Settings::default();
                        s.act(Action::Map(Control::Section(Section::Overlay)), win, cx);
                        s.epoch
                    });
                    let metric = Target::OverlayMetric;
                    let add = Target::OverlayAdd;
                    for (page, picker, refreshes) in [
                        ("panel", None, 0),
                        ("metrics", Some((metric, "InhabitedTime")), 0),
                        ("blocks", None, 1),
                        ("names", Some((add, "red_wool")), 1),
                        ("chosen", None, 1),
                        ("applied", None, 2),
                    ] {
                        studio.update(cx, |s, cx| match page {
                            "metrics" => s.act(find(metric), win, cx),
                            "blocks" => {
                                let title = ui_language::metric_label(Metric::Blocks);
                                s.replace_text_in_range(None, title, win, cx);
                                s.type_key(&enter, win, cx);
                            }
                            "names" => {
                                s.act(find(add), win, cx);
                                s.replace_text_in_range(None, "#35:14", win, cx);
                            }
                            "chosen" | "applied" => s.type_key(&enter, win, cx),
                            _ => {}
                        });
                        overlay_controls::METRIC_BUTTON.set(None);
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = studio.read(cx);
                        ensure!(s.epoch == epoch + refreshes, "{} {page} refresh", lang.code);
                        ensure!(
                            !s.error && !s.busy && s.writing.is_none(),
                            "{} {page} {}",
                            lang.code,
                            s.status
                        );
                        if let Some((target, name)) = picker {
                            let results = &s.field_search[target as usize];
                            ensure!(results.focused_id() == Some(name), "{} {page}", lang.code);
                            let bounds = results.scroll.0.borrow().base_handle.bounds();
                            ensure!(bounds.size.height >= px(300.));
                            tests::check_labels(win, target, bounds.size.width, lang.code)?;
                        } else {
                            let scroll = s.panel_scroll(ScrollPanel::View);
                            ensure!(
                                scroll.max_offset().x == px(0.),
                                "{} {page} overflow",
                                lang.code
                            );
                            if page == "panel" {
                                let button = overlay_controls::METRIC_BUTTON.get().unwrap();
                                ensure!(scroll.bounds().contains(&button.center()));
                                tests::check_labels(win, metric, button.size.width, lang.code)?;
                            }
                        }
                        let frame = win.render_to_image()?;
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{page}-{}.png", lang.code)))?;
                        }
                    }
                    let s = studio.read(cx);
                    ensure!(
                        s.map.overlay.metric == Metric::Blocks && s.map.data == "stone,red_wool"
                    );
                    ensure!(s.map.active && s.editing.is_none());
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
