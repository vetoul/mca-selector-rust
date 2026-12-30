use super::*;

const TARGETS: [Swatch; 4] = [
    Swatch::Detail,
    Swatch::Highlight(0),
    Swatch::Highlight(1),
    Swatch::Highlight(2),
];

#[test]
fn every_component_round_trips_in_each_slot() {
    let mut style = map_style::Style::default();
    for target in TARGETS {
        let initial = target.current(&style);
        let unchanged = style.clone();
        target.apply(&mut style, initial);
        assert_eq!(style, unchanged);
        for i in 0..4 {
            let mut picker = Picker::new(target, initial);
            for n in 0..=255u8 {
                let mut expected = initial.to_be_bytes();
                expected[i] = n;
                picker.text[i] = n.to_string();
                let next = picker.color().unwrap();
                assert_eq!(next.to_be_bytes(), expected);
                target.apply(&mut style, next);
                assert_eq!(target.current(&style), next);
            }
            for bad in ["", "-1", "+1", "256", "3.5", "1e2", "１２", "9999", "🙂"] {
                picker.text[i] = bad.into();
                assert_eq!(picker.color(), Err(i));
            }
        }
    }
}

#[test]
fn slider_endpoints_and_decimal_steps_round_to_the_same_value() {
    let track = Bounds::new(point(px(12.5), px(3.)), size(px(274.), px(30.)));
    assert_eq!(value_at(track, px(-200.)), 0);
    assert_eq!(value_at(track, px(900.)), 255);
    for n in 0..=255u8 {
        let x = track.left() + px(PAD + width(track) * f32::from(n) / 255.);
        assert_eq!(value_at(track, x), n);
    }
}

#[gpui::test]
fn edit_cancel_correct_and_commit_without_map_commands(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("region")).unwrap();
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.world = Some(Arc::new(World::open(temp.path()).unwrap()));
        s.map.open = true;
        s.map.section = map_controls::Section::Style;
        s.map.style.color = "#010203".into();
        s
    });
    for target in TARGETS {
        let initial = view.read_with(cx, |s, _| s.map.style.clone());
        view.update_in(cx, |s, w, cx| {
            s.open_color(target, w, cx);
            s.replace_text_in_range(None, "999", w, cx);
            assert_eq!(
                s.color_picker.as_ref().unwrap().color(),
                Ok(target.current(&initial))
            );
        });
        cx.simulate_keystrokes("h i pageup f5 ctrl-a tab");
        view.read_with(cx, |s, _| {
            assert!(s.count == 0 && s.undo.is_empty() && !s.map.active && !s.busy);
            assert_eq!(s.display.view, VerticalView::Surface);
        });
        cx.simulate_input("42");
        cx.simulate_keystrokes("tab shift-up shift-tab up");
        view.update_in(cx, |s, w, cx| {
            let p = s.color_picker.as_ref().unwrap();
            assert_eq!(p.text[0], "43");
            assert_eq!(
                p.components()[1],
                target.current(&initial).to_be_bytes()[1].saturating_add(10)
            );
            assert_eq!(s.map.style, initial);
            s.act(Action::Map(Control::ColorReset), w, cx);
            s.act(Action::Edit(Field::MapColor), w, cx);
            assert!(
                s.editing
                    .as_ref()
                    .is_some_and(|edit| edit.field == Field::Channel(0))
            );
        });
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |s, w, cx| {
            assert_eq!(s.map.style, initial);
            assert!(s.color_picker.is_none() && s.editing.is_none());
            s.act(Action::Edit(Field::Channel(3)), w, cx);
            s.replace_text_in_range(None, "123", w, cx);
            assert!(s.editing.is_none() && s.map.style == initial);
            s.open_color(target, w, cx);
        });
        cx.simulate_keystrokes("shift-tab tab");
        cx.simulate_input("256");
        cx.simulate_keystrokes("tab enter");
        view.read_with(cx, |s, _| {
            assert!(s.color_picker.is_some());
            assert_eq!(s.map.style, initial);
            assert!(
                s.editing
                    .as_ref()
                    .is_some_and(|edit| edit.field == Field::Channel(0))
            );
        });
        for n in ["18", "52", "86", "128"] {
            cx.simulate_input(n);
            cx.simulate_keystrokes("tab");
        }
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let mut expected = initial;
            target.apply(&mut expected, 0x12345680);
            assert_eq!(s.map.style, expected);
            assert!(s.editing.is_none() && s.color_picker.is_none());
        });
    }
}

#[gpui::test]
fn scrolling_preserves_keyboard_input_and_clamps_channels(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.focus.focus(win, cx);
        s.color_picker = Some(Box::new(Picker::new(Swatch::Detail, 0x0963ff00)));
        s
    });
    cx.run_until_parked();
    let tracks = view.read_with(cx, |s, _| {
        s.color_picker
            .as_ref()
            .unwrap()
            .tracks
            .each_ref()
            .map(|t| t.get())
    });
    let wheel = |i: usize, dy| ScrollEvent {
        position: tracks[i].center(),
        delta: ScrollDelta::Lines(point(0., dy)),
        ..Default::default()
    };
    cx.simulate_keystrokes("tab");
    cx.simulate_event(wheel(0, 3.));
    cx.simulate_event(wheel(1, 2.));
    cx.simulate_event(wheel(2, 4.));
    cx.simulate_event(wheel(3, -1.));
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.color_picker.as_ref().unwrap().components(),
            [10, 100, 255, 0]
        );
    });
    cx.simulate_input("42");
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.color_picker.as_ref().unwrap().components(),
            [42, 100, 255, 0]
        );
    });
    view.update_in(cx, |s, win, cx| {
        s.replace_and_mark_text_in_range(Some(0..2), "7", None, win, cx);
        assert_eq!(s.marked_text_range(win, cx), Some(0..1));
    });
    cx.simulate_event(wheel(0, 1.));
    cx.simulate_event(wheel(1, -1.));
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.marked_text_range(win, cx), Some(0..1));
        let picker = s.color_picker.as_ref().unwrap();
        assert_eq!(picker.components(), [7, 100, 255, 0]);
    });
}

#[cfg(windows)]
mod native {
    use super::*;
    use anyhow::{Result, ensure};

    fn down(win: &mut Window, cx: &mut App, position: Point<Pixels>) {
        win.dispatch_event(
            MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
    }

    fn up(win: &mut Window, cx: &mut App, position: Point<Pixels>) {
        win.dispatch_event(
            MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
    }

    fn click(win: &mut Window, cx: &mut App, position: Point<Pixels>) {
        down(win, cx, position);
        up(win, cx, position);
    }

    fn wheel(win: &mut Window, cx: &mut App, position: Point<Pixels>, delta: ScrollDelta) {
        win.dispatch_event(
            ScrollEvent {
                position,
                delta,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
    }

    fn dialog(s: &Studio) -> &Picker {
        s.color_picker.as_deref().expect("opened color picker")
    }

    fn open(view: &Entity<Studio>, win: &mut Window, cx: &mut App, slot: usize) -> Result<()> {
        let panel = view.read(cx).panel_scroll(ScrollPanel::View).clone();
        panel.set_offset(point(
            px(0.),
            -panel.max_offset().y * if slot == 0 { 0.5 } else { 1. },
        ));
        win.draw(cx).clear(cx);
        let swatch = view.read(cx).swatches[slot].get();
        ensure!(
            panel.bounds().contains(&swatch.center()),
            "swatch {slot} at {swatch:?} outside {:?}",
            panel.bounds()
        );
        click(win, cx, swatch.center());
        let p = dialog(view.read(cx));
        ensure!(p.target == TARGETS[slot]);
        let [cancel, ok] = p.buttons.get();
        ensure!(
            cancel.right() < ok.left()
                && cancel.left() >= px(0.)
                && ok.right() <= win.viewport_size().width
                && ok.bottom() < win.viewport_size().height
        );
        for track in p.tracks.iter() {
            let track = track.get();
            ensure!(width(track) >= 255. && track.top() > px(0.) && track.bottom() < cancel.top());
        }
        Ok(())
    }

    fn exercise(view: &Entity<Studio>, win: &mut Window, cx: &mut App, slot: usize) -> Result<()> {
        let target = TARGETS[slot];
        let initial = view.read(cx).map.style.clone();
        let camera = view.read(cx).camera;
        open(view, win, cx, slot)?;
        let panel = view.read(cx).panel_scroll(ScrollPanel::View).clone();
        let offset = panel.offset();
        let outside = point(
            win.viewport_size().width - px(8.),
            win.viewport_size().height / 2.,
        );
        click(win, cx, outside);
        ensure!(view.read(cx).map_button().is_none() && view.read(cx).count == 0);
        for i in 0..4 {
            let track = dialog(view.read(cx)).tracks[i].get();
            down(win, cx, point(track.left(), track.center().y));
            wheel(win, cx, track.center(), ScrollDelta::Lines(point(0., 1.)));
            ensure!(dialog(view.read(cx)).components()[i] == 0);
            win.dispatch_event(
                MouseMoveEvent {
                    position: track.center(),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Default::default(),
                }
                .to_platform_input(),
                cx,
            );
            win.draw(cx).clear(cx);
            ensure!(dialog(view.read(cx)).components()[i] == 128);
            up(win, cx, outside);
            let p = dialog(view.read(cx));
            ensure!(
                p.components()[i] == 255 && p.drag.is_none(),
                "unreleased slider {i}"
            );
            let field = point(track.right() + px(32.), track.center().y);
            let lines = |y| ScrollDelta::Lines(point(0., y));
            let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
            for (position, delta, expected) in [
                (track.center(), lines(-3.), 254),
                (field, pixels(-0.5), 253),
                (field, ScrollDelta::Lines(point(-1., 0.)), 253),
                (track.center(), pixels(16.), 254),
                (field, lines(3.), 255),
            ] {
                wheel(win, cx, position, delta);
                ensure!(
                    dialog(view.read(cx)).components()[i] == expected,
                    "wheel at {position:?} on channel {i} of swatch {slot}, expected {expected}"
                );
            }
        }
        ensure!(panel.offset() == offset);
        let s = view.read(cx);
        ensure!(s.map.style == initial && s.camera == camera && s.count == 0 && s.undo.is_empty());
        let cancel = dialog(s).buttons.get()[0];
        click(win, cx, cancel.center());
        ensure!(view.read(cx).map.style == initial && view.read(cx).color_picker.is_none());
        open(view, win, cx, slot)?;
        let color = 0xd4602880u32;
        for (i, n) in color.to_be_bytes().into_iter().enumerate() {
            let track = dialog(view.read(cx)).tracks[i].get();
            let x = track.left() + px(PAD + width(track) * f32::from(n) / 255.);
            click(win, cx, point(x, track.center().y));
        }
        let p = dialog(view.read(cx));
        ensure!(p.color() == Ok(color));
        let ok = p.buttons.get()[1];
        click(win, cx, ok.center());
        let s = view.read(cx);
        let mut expected = initial;
        target.apply(&mut expected, color);
        ensure!(s.map.style == expected && s.color_picker.is_none() && s.editing.is_none());
        Ok(())
    }
    #[test]
    #[ignore = "requires Windows and a GPU for native GPUI slider input and readback"]
    fn compact_color_picker_in_every_language() -> Result<()> {
        compact_layout::compact_async(
            "MCA_SELECTOR_COLOR_FRAMES",
            async move |cx, handle, output| {
                let temp = tempfile::tempdir()?;
                let path = temp.path().join("Isles");
                mca_selector::fixture::generate(&path, 1, false)?;
                let world = Arc::new(World::open(&path)?);
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let view = root.downcast::<Studio>().unwrap();
                    view.update(cx, |s, _| {
                        s.accept_index(world);
                        s.map.open = true;
                        s.map.section = map_controls::Section::Style;
                        s.map.style.level = 1;
                        s.status = "World ready".into();
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    for slot in 0..4 {
                        exercise(&view, win, cx, slot)?;
                    }
                    println!("All four swatches handled drags, outside releases, Cancel and OK");
                    println!("Verified wheel steps on all four tracks and fields for every swatch");
                    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                        ui_language::set(index);
                        view.update(cx, |s, _| {
                            s.map.style = map_style::Style {
                                level: 1,
                                ..Default::default()
                            }
                        });
                        win.draw(cx).clear(cx);
                        let slot = index % 4;
                        open(&view, win, cx, slot)?;
                        let initial = view.read(cx).map.style.clone();
                        let color = 0xd4602880u32;
                        for (i, n) in color.to_be_bytes().into_iter().enumerate() {
                            let track = dialog(view.read(cx)).tracks[i].get();
                            click(win, cx, point(track.right() + px(32.), track.center().y));
                            view.update(cx, |s, cx| {
                                s.replace_text_in_range(None, &n.to_string(), win, cx)
                            });
                            win.draw(cx).clear(cx);
                        }
                        let p = dialog(view.read(cx));
                        ensure!(
                            p.color() == Ok(color),
                            "numeric edit in {} gave {:?}",
                            lang.code,
                            p.text
                        );
                        let cancel = p.buttons.get()[0];
                        if let Some(dir) = &output {
                            win.render_to_image()?
                                .save(dir.join(format!("picker-{}.png", lang.code)))?;
                        }
                        click(win, cx, cancel.center());
                        ensure!(view.read(cx).map.style == initial);
                    }
                    println!(
                        "Checked numeric channels in {} languages",
                        crate::language::LANGUAGES.len()
                    );
                    Ok(())
                })??;
                Ok(())
            },
        )
    }
}
