use super::*;

fn press(key: &str) -> Input {
    Input::Press(PanKey::parse(key).unwrap(), false)
}

fn release(key: &str) -> Input {
    Input::Release(PanKey::parse(key).unwrap())
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
}

#[test]
fn held_distance_uses_elapsed_time_across_refresh_rates_and_zoom() {
    let start = Instant::now();
    for hz in [30, 60, 120, 144, 240] {
        for scale in [0.001, 0.5, 12., 160.] {
            let mut camera = Camera {
                scale,
                ..Camera::default()
            };
            let mut pan = KeyboardPan::default();
            pan.update(press("w"), start, &mut camera);
            pan.update(press("right"), start, &mut camera);
            for frame in 1..=hz {
                let time = start + Duration::from_secs_f64(frame as f64 / hz as f64);
                pan.update(Input::Frame, time, &mut camera);
            }
            let distance = 5. + 5000. / 33.;
            close(camera.x * scale, distance);
            close(camera.z * scale, -distance);
        }
    }
}

#[test]
fn alternate_bindings_share_an_axis_and_opposites_pause_without_backlog() {
    let now = Instant::now();
    let mut camera = Camera::default();
    let mut pan = KeyboardPan::default();
    pan.update(press("a"), now, &mut camera);
    pan.update(press("left"), now, &mut camera);
    pan.update(release("a"), now + TICK, &mut camera);
    pan.update(press("d"), now + 2 * TICK, &mut camera);
    assert!(pan.last.is_none());
    close(camera.x * camera.scale, -15.);
    pan.update(release("left"), now + 200 * TICK, &mut camera);
    pan.update(release("d"), now + 201 * TICK, &mut camera);
    close(camera.x * camera.scale, -10.);
    assert!(pan.last.is_none());
    assert_eq!(pan.held, 0);
}

#[test]
fn shift_changes_mid_frame_and_late_frames_are_bounded() {
    let now = Instant::now();
    let mut camera = Camera::default();
    let mut pan = KeyboardPan::default();
    pan.update(press("s"), now, &mut camera);
    pan.update(Input::Shift(true), now + TICK / 2, &mut camera);
    pan.update(Input::Shift(false), now + TICK, &mut camera);
    close(camera.z * camera.scale, 12.5);
    pan.update(Input::Frame, now + Duration::from_secs(30), &mut camera);
    close(camera.z * camera.scale, 22.5);
    camera.z = 128_000_032.;
    pan.update(release("s"), now + Duration::from_secs(31), &mut camera);
    assert_eq!(camera.z, 128_000_032.);
}

fn down(key: &'static str, is_held: bool) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held,
        prefer_character_input: false,
    }
}

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("world");
    mca_selector::fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut app = Studio::empty(None, win, cx);
        app.world = Some(world);
        app.pending.insert((app.epoch, Region(0, 0)));
        app.camera.x = 16.5;
        app.camera.z = 16.5;
        app.camera.scale = 12.;
        app
    });
    // GPUI's in-memory TestWindow starts inactive and has no display clock.
    cx.update(|win, _| win.activate_window());
    cx.run_until_parked();
    cx.update(|win, cx| {
        assert!(win.is_window_active());
        win.draw(cx).clear(cx);
    });
    (tmp, view, cx)
}

fn frame(cx: &mut VisualTestContext) {
    cx.update(|win, cx| win.draw(cx).clear(cx));
    cx.background_executor.advance_clock(TICK);
    cx.update(|win, cx| win.simulate_next_frame(cx));
    cx.run_until_parked();
    cx.update(|win, cx| win.draw(cx).clear(cx));
}

#[gpui::test]
fn frames_move_without_repeats_and_stop_on_key_up_or_deactivation(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    let distance = |cx: &mut VisualTestContext| {
        view.read_with(cx, |app, _| (16.5 - app.camera.z) * app.camera.scale)
    };
    cx.simulate_event(down("w", false));
    close(distance(cx), 5.);
    cx.simulate_event(down("w", true));
    close(distance(cx), 5.);
    frame(cx);
    close(distance(cx), 10.);
    cx.simulate_event(ModifiersChangedEvent {
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
        ..Default::default()
    });
    frame(cx);
    close(distance(cx), 20.);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("w").unwrap(),
    });
    frame(cx);
    close(distance(cx), 20.);
    cx.simulate_event(down("up", false));
    close(distance(cx), 25.);
    cx.deactivate_window();
    frame(cx);
    close(distance(cx), 25.);
    view.read_with(cx, |app, _| assert_eq!(app.navigation.held, 0));
}

#[gpui::test]
fn drag_tracks_the_stationary_pointer_and_undo_restores_the_selection(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    let center = view.read_with(cx, |app, _| {
        let origin = app.bounds.get().origin;
        gpui::point(
            origin.x + px(app.camera.width as f32 / 2.),
            origin.y + px(app.camera.height as f32 / 2.),
        )
    });
    cx.simulate_mouse_move(center, None, Default::default());
    cx.simulate_mouse_down(center, MouseButton::Left, Default::default());
    view.read_with(cx, |app, _| {
        assert_eq!(app.drag.as_ref().unwrap().start, (16, 16))
    });
    cx.simulate_event(down("right", false));
    frame(cx);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("right").unwrap(),
    });
    view.read_with(cx, |app, _| {
        assert_eq!(app.drag.as_ref().unwrap().end, (17, 16))
    });
    cx.simulate_mouse_up(center, MouseButton::Left, Default::default());
    view.read_with(cx, |app, _| {
        assert_eq!(app.count, 2);
        assert_eq!(app.undo.len(), 1);
    });
    cx.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |app, _| assert_eq!(app.count, 0));
}

#[gpui::test]
fn paste_arrows_and_shortcuts_do_not_leave_the_map_moving(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    view.update(cx, |app, _| app.tools.offset = Some((0, 0)));
    cx.simulate_event(down("right", false));
    cx.simulate_event(down("right", true));
    frame(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tools.offset, Some((2, 0)));
        assert_eq!(app.camera.x, 16.5);
        assert_eq!(app.navigation.held, 0);
    });
    cx.simulate_event(down("a", false));
    cx.simulate_event(ModifiersChangedEvent {
        modifiers: Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    });
    frame(cx);
    view.read_with(cx, |app, _| {
        close((16.5 - app.camera.x) * app.camera.scale, 5.);
        assert_eq!(app.navigation.held, 0);
    });
}
