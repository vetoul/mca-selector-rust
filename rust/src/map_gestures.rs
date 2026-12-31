//! Map navigation with the mouse wheel, touchpad and touchscreen.
use super::*;

/// A marker in the overview can select a chunk away from the pointer.
/// Only show a precise block if it belongs to the selected chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MapHover {
    pub(super) chunk: (i32, i32),
    pub(super) block: Option<(i64, i64)>,
}

impl MapHover {
    pub(super) fn at(chunk: (i32, i32), (x, z): (f64, f64)) -> Self {
        // Floor before converting to integers, including west and north of
        // zero. The zoomed-out viewport can exceed the i32 block range.
        let block = ((x * 16.).floor() as i64, (z * 16.).floor() as i64);
        let same = (block.0 >> 4, block.1 >> 4) == (i64::from(chunk.0), i64::from(chunk.1));
        Self {
            chunk,
            block: same.then_some(block),
        }
    }
}

enum Gesture {
    Pan(f64, f64),
    Zoom(f64),
}

impl Gesture {
    fn scroll(event: &ScrollEvent) -> Self {
        // Windows Direct Manipulation reports two-axis motion in logical
        // pixels. A wheel sends lines, including X-only for Shift+wheel.
        let delta = event.delta.pixel_delta(px(24.));
        let x = f64::from(f32::from(delta.x));
        let y = f64::from(f32::from(delta.y));
        if event.source == ScrollSource::Touch
            || (event.delta.precise() && !event.control && !event.platform)
            || (y == 0. && !event.delta.precise())
        {
            Self::Pan(x, y)
        } else {
            Self::Zoom((y * 0.006).clamp(-1., 1.).exp())
        }
    }

    fn apply(self, camera: &mut viewport::Camera, anchor: (f64, f64)) -> bool {
        let before = *camera;
        match self {
            Self::Pan(x, y) if x.is_finite() && y.is_finite() => {
                camera.x -= x / camera.scale;
                camera.z -= y / camera.scale;
                camera.constrain();
            }
            Self::Zoom(factor) if factor.is_finite() && factor > 0. && factor != 1. => {
                camera.zoom(anchor, factor);
            }
            _ => return false,
        }
        *camera != before
    }
}

pub(super) struct PanDrag {
    pub(super) button: MouseButton,
    anchor: (f64, f64),
    // Only a Ctrl+click in the overview can zoom. A keyboard or wheel
    // change to the camera while the button is held invalidates that click.
    click_view: Option<viewport::Camera>,
}

impl Studio {
    pub(super) fn start_pan_drag(&mut self, e: &MouseDownEvent, p: (f64, f64)) -> bool {
        let shortcut = e.button == MouseButton::Left && e.modifiers.control;
        if !shortcut && e.button != MouseButton::Middle && self.pointer != PointerMode::Pan {
            return false;
        }
        let zoom = shortcut && self.camera.region_mode() && self.tools.offset.is_none();
        self.pan_drag = Some(PanDrag {
            button: e.button,
            anchor: p,
            click_view: zoom.then_some(self.camera),
        });
        true
    }

    pub(super) fn finish_map_pointer(&mut self, position: Point<Pixels>) {
        let bounds = self.bounds.get();
        if self.world.is_some() && bounds.contains(&position) {
            self.track_map_pointer(viewport::local(position, bounds));
            if let Some(drag) = &self.pan_drag
                && drag.click_view.is_some()
            {
                // Resolve the original press only once, after ruling out
                // a drag. Picking can search nearby sparse region markers.
                self.camera.reset_zoom(Some(self.hit(drag.anchor).chunk));
                self.hover = None;
            }
        }
        self.pan_drag = None;
    }

    pub(super) fn track_map_pointer(&mut self, p: (f64, f64)) -> bool {
        if let Some(drag) = &mut self.pan_drag {
            let dx = p.0 - drag.anchor.0;
            let dy = p.1 - drag.anchor.1;
            if drag.click_view == Some(self.camera) && dx * dx + dy * dy < 16. {
                // Retain the press point through small pointer jitter.
                return false;
            }
            drag.click_view = None;
            drag.anchor = p;
            Gesture::Pan(dx, dy).apply(&mut self.camera, p);
            self.hover = Some(MapHover::at(self.camera.chunk_at(p), self.camera.at(p)));
        } else {
            let hit = self.hit(p);
            if !self.extend_pointer(hit.chunk) && self.hover == Some(hit) {
                return false;
            }
            self.hover = Some(hit);
        }
        true
    }

    // A stationary pointer crosses blocks as the keyboard moves the map.
    // Recompute the preview as well as the readout, without moving the
    // pan anchor. Over a panel, keep the last preview just as mouse-up does.
    pub(super) fn refresh_map_pointer(&mut self, win: &Window) {
        self.invalidate_pan_click();
        let bounds = self.bounds.get();
        let position = win.mouse_position();
        let dragging = self.drag.is_some() || self.stroke.is_some() || self.grab.is_some();
        self.hover = if (dragging || self.hover.is_some()) && bounds.contains(&position) {
            let hit = self.hit(viewport::local(position, bounds));
            if dragging {
                self.extend_pointer(hit.chunk);
            }
            Some(hit)
        } else {
            None
        };
    }

    // A second navigation command can restore the exact camera from
    // mouse-down. That must not turn a cancelled Ctrl+click back on.
    fn invalidate_pan_click(&mut self) {
        if let Some(drag) = &mut self.pan_drag
            && drag.click_view != Some(self.camera)
        {
            drag.click_view = None;
        }
    }

    fn navigate_map(&mut self, position: Point<Pixels>, gesture: Gesture, cx: &mut Context<Self>) {
        let p = viewport::local(position, self.bounds.get());
        if !p.0.is_finite() || !p.1.is_finite() || !gesture.apply(&mut self.camera, p) {
            return;
        }
        self.invalidate_pan_click();
        let hit = self.hit(p);
        self.extend_pointer(hit.chunk);
        self.hover = Some(hit);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn scroll_map(
        &mut self,
        event: &ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_map(event.position, Gesture::scroll(event), cx);
    }

    pub(super) fn pinch_map(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.navigate_map(
            event.position,
            Gesture::Zoom(1. + f64::from(event.delta)),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    #[test]
    fn block_coordinates_floor_negative_positions_and_do_not_follow_snapped_markers() {
        let at = |chunk, p| MapHover::at(chunk, p).block;
        assert_eq!(at((-1, -2), (-0.001, -1.01)), Some((-1, -17)));
        assert_eq!(at((-32, 32), (-32., 32.)), Some((-512, 512)));
        assert_eq!(at((0, 0), (0., 0.999)), Some((0, 15)));
        assert_eq!(at((1, -1), (0., 0.)), None);
        let far = (-300_000_000, 300_000_000);
        assert_eq!(at(far, (-3e8, 3e8)), Some((-4_800_000_000, 4_800_000_000)));
    }

    #[test]
    fn horizontal_wheel_and_touch_motion_keep_the_scale() {
        let mut camera = viewport::Camera::default();
        let origin = (camera.width / 2., camera.height / 2.);
        for (delta, source) in [
            (ScrollDelta::Lines(point(-2., 0.)), ScrollSource::Pointer),
            (
                ScrollDelta::Pixels(point(px(-2.), px(15.))),
                ScrollSource::Touch,
            ),
        ] {
            let event = ScrollEvent {
                delta,
                source,
                ..Default::default()
            };
            assert!(Gesture::scroll(&event).apply(&mut camera, origin));
        }
        close(camera.scale, 10.);
        close(camera.x, 5.);
        close(camera.z, -1.5);
    }

    #[test]
    fn inert_gesture_phases_and_invalid_input_leave_the_camera_alone() {
        let mut camera = viewport::Camera::default();
        let before = camera;
        for gesture in [
            Gesture::Pan(0., 0.),
            Gesture::Zoom(1.),
            Gesture::Zoom(0.),
            Gesture::Zoom(-1.),
            Gesture::Zoom(f64::NAN),
            Gesture::Pan(f64::INFINITY, 7.),
        ] {
            assert!(!gesture.apply(&mut camera, (75., 35.)));
            assert!(camera == before);
        }
        assert!(Gesture::Pan(-1e15, 1e15).apply(&mut camera, (0., 0.)));
        close(camera.x, 128_000_032.);
        close(camera.z, -128_000_032.);
    }

    fn setup(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut app = Studio::empty(None, win, cx);
            app.world = Some(Arc::new(World::open(&path).unwrap()));
            app.pending.insert((app.epoch, Region(0, 0)));
            app.camera.x = 16.5;
            app.camera.z = 16.5;
            app.camera.scale = 12.;
            app
        });
        (tmp, view, cx)
    }

    #[gpui::test]
    fn moving_between_blocks_in_one_chunk_updates_only_the_readout(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let center = view.update(cx, |s, cx| {
            s.camera.scale = 64.;
            s.camera.x = -0.5;
            s.camera.z = 0.5;
            cx.notify();
            s.bounds.get().center()
        });
        let hover = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.hover.unwrap());
        cx.simulate_mouse_move(center, None, Default::default());
        assert_eq!(hover(cx).block, Some((-8, 8)));
        let p = center + point(px(-1.), px(5.));
        cx.simulate_mouse_move(p, None, Default::default());
        let hit = hover(cx);
        assert_eq!(hit.chunk, (-1, 0));
        assert_eq!(hit.block, Some((-9, 9)));
        cx.simulate_event(ScrollEvent {
            position: p,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        });
        assert_eq!(hover(cx), hit);
        view.update(cx, |s, _| {
            let local = viewport::local(p, s.bounds.get());
            assert!(!s.track_map_pointer(local));
            assert!(s.track_map_pointer((local.0 + 6., local.1)));
            assert_eq!(s.hover.unwrap().chunk, hit.chunk);
            assert!(s.undo.is_empty() && s.count == 0);
        });
        cx.simulate_mouse_move(point(px(5.), px(5.)), None, Default::default());
        view.read_with(cx, |s, _| assert!(s.hover.is_none()));
    }

    #[gpui::test]
    fn selecting_across_empty_terrain_offers_a_move_and_undo_clears_it(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let start = view.update(cx, |s, cx| {
            s.include_empty = true;
            s.camera.x = 31.5;
            cx.notify();
            s.bounds.get().center()
        });
        let end = start + point(px(12.), px(0.));
        // Drag from the empty slot back to terrain. Selection order does
        // not decide which chunk gets moved.
        cx.simulate_mouse_down(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(start, MouseButton::Left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 1);
            for cmd in [Command::Swap, Command::SwapLinked] {
                assert_eq!(
                    cmd.move_route(s.world.as_deref(), &s.selected).as_deref(),
                    Some("(31, 16) → (32, 16)")
                );
            }
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert!(s.selected.regions.is_empty());
            assert!(
                Command::Swap
                    .move_route(s.world.as_deref(), &s.selected)
                    .is_none()
            );
        });
    }

    #[gpui::test]
    fn release_finishes_a_rectangle_or_the_last_brush_segment(cx: &mut TestAppContext) {
        use MouseButton::{Left, Right};
        let (_tmp, view, cx) = setup(cx);
        let start = view.read_with(cx, |s, _| s.bounds.get().center());
        let corner = start + point(px(24.), px(0.));
        let end = corner + point(px(0.), px(24.));
        for (shift, count) in [(false, 9), (true, 5)] {
            let mods = Modifiers {
                shift,
                ..Default::default()
            };
            for button in [Left, Right] {
                cx.simulate_mouse_down(start, button, mods);
                if shift {
                    cx.simulate_mouse_move(corner, button, mods);
                }
                // No intervening move at the release point.
                cx.simulate_mouse_up(end, button, mods);
                view.read_with(cx, |s, _| {
                    assert_eq!(s.count, if button == Left { count } else { 0 });
                    assert_eq!(s.selected.contains(18, 18), button == Left);
                    assert_eq!(s.selected.contains(18, 17), button == Left);
                    assert_eq!(s.selected.contains(17, 17), !shift && button == Left);
                    assert_eq!(s.undo.len(), if button == Left { 1 } else { 2 });
                });
            }
            cx.simulate_keystrokes("ctrl-z");
            view.read_with(cx, |s, _| assert_eq!(s.count, count));
            cx.simulate_keystrokes("ctrl-z");
            view.read_with(cx, |s, _| assert_eq!(s.count, 0));
        }
    }

    #[gpui::test]
    fn release_over_the_sidebar_keeps_the_last_map_preview(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let bounds = view.read_with(cx, |s, _| s.bounds.get());
        let start = bounds.center();
        let end = start + point(px(24.), px(0.));
        let outside = point(bounds.left() - px(2.), start.y);
        let left = MouseButton::Left;
        cx.simulate_mouse_down(start, left, Default::default());
        cx.simulate_mouse_move(end, left, Default::default());
        cx.simulate_mouse_up(outside, left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 3);
            assert!(s.selected.contains(18, 16));
            assert!(s.map_button().is_none());
        });
    }

    #[gpui::test]
    fn oversized_release_rejects_the_entire_empty_position_edit(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        view.update(cx, |s, cx| {
            s.include_empty = true;
            s.camera.scale = 0.000004;
            cx.notify();
        });
        let start = view.read_with(cx, |s, _| s.bounds.get().center());
        let end = start + point(px(64.), px(64.));
        for shift in [false, true] {
            let mods = Modifiers {
                shift,
                ..Default::default()
            };
            cx.simulate_mouse_down(start, MouseButton::Left, mods);
            cx.simulate_mouse_up(end, MouseButton::Left, mods);
            view.read_with(cx, |s, _| {
                assert!(s.error && s.status == viewport::POSITIONS_TOO_LARGE);
                assert!(s.selected.regions.is_empty());
                assert!(s.undo.is_empty());
                assert!(s.map_button().is_none());
            });
        }
    }

    #[gpui::test]
    fn only_the_starting_button_can_finish_a_selection(cx: &mut TestAppContext) {
        use MouseButton::{Left, Middle, Right};
        let (_tmp, view, cx) = setup(cx);
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let b = a + point(px(24.), px(0.));
        let c = b + point(px(24.), px(0.));
        for (button, other, before, after) in [(Left, Middle, 0, 5), (Right, Left, 5, 0)] {
            let mods = Modifiers {
                shift: button == Right,
                ..Default::default()
            };
            cx.simulate_mouse_down(a, button, mods);
            cx.simulate_mouse_move(b, button, mods);
            cx.simulate_mouse_down(b, other, mods);
            cx.simulate_mouse_up(b, other, mods);
            view.read_with(cx, |s, _| assert_eq!(s.count, before));
            cx.simulate_mouse_move(c, button, mods);
            cx.simulate_mouse_up(c, button, mods);
            view.read_with(cx, |s, _| assert_eq!(s.count, after));
        }
        view.read_with(cx, |s, _| assert_eq!(s.undo.len(), 2));
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| assert_eq!(s.count, 5));
    }

    fn ctrl() -> Modifiers {
        Modifiers {
            control: true,
            ..Default::default()
        }
    }

    #[gpui::test]
    fn ctrl_drag_pans_without_painting_or_repositioning_a_paste(cx: &mut TestAppContext) {
        use MouseButton::{Left, Right};
        let (_tmp, view, cx) = setup(cx);
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let end = a + point(px(24.), px(-12.));
        cx.simulate_mouse_down(a, Left, Default::default());
        cx.simulate_mouse_up(a, Left, Default::default());
        for (mode, offset) in [
            (PointerMode::Select, None),
            (PointerMode::Brush, None),
            (PointerMode::Select, Some((7, -9))),
        ] {
            let before = view.update(cx, |s, _| {
                s.pointer = mode;
                s.tools.offset = offset;
                s.camera
            });
            cx.simulate_mouse_down(a, Left, ctrl());
            // Ctrl may be released before the mouse. Other buttons and
            // their releases must not convert this drag into a selection.
            cx.simulate_mouse_down(a, Right, Default::default());
            cx.simulate_mouse_up(a, Right, Default::default());
            cx.simulate_mouse_up(end, Left, Default::default());
            view.read_with(cx, |s, _| {
                close(s.camera.x, before.x - 2.);
                close(s.camera.z, before.z + 1.);
                close(s.camera.scale, before.scale);
                assert!(s.pointer == mode && s.map_button().is_none());
                assert_eq!(s.tools.offset, offset);
                assert_eq!(s.count, 1);
                assert!(s.selected.contains(16, 16));
                assert_eq!(s.undo.len(), 1);
            });
        }
    }

    #[gpui::test]
    fn overview_ctrl_click_uses_the_press_point_and_drag_never_zooms(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        view.update(cx, |s, _| s.camera.scale = 2.);
        let left = MouseButton::Left;
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let b = a + point(px(3.), px(0.));
        let c = a + point(px(12.), px(-6.));
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_mouse_move(b, left, ctrl());
        view.read_with(cx, |s, _| {
            close(s.camera.scale, 2.);
            close(s.camera.x, 16.5);
        });
        cx.simulate_mouse_move(c, left, ctrl());
        view.read_with(cx, |s, _| {
            close(s.camera.x, 10.5);
            close(s.camera.z, 19.5);
        });
        cx.simulate_mouse_up(a, left, ctrl());
        view.read_with(cx, |s, _| close(s.camera.scale, 2.));
        // Windows can coalesce all motion into the release.
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_mouse_up(c, left, ctrl());
        view.read_with(cx, |s, _| {
            close(s.camera.x, 10.5);
            close(s.camera.z, 19.5);
            close(s.camera.scale, 2.);
        });
        cx.simulate_mouse_down(c, left, ctrl());
        cx.simulate_mouse_up(c + point(px(3.), px(0.)), left, ctrl());
        view.read_with(cx, |s, _| {
            close(s.camera.scale, 16.);
            close(s.camera.x, 16.5);
            close(s.camera.z, 16.5);
            assert!(s.hover.is_none() && s.map_button().is_none());
            assert!(s.undo.is_empty());
        });
    }

    #[gpui::test]
    fn overview_zoom_requires_an_uninterrupted_ctrl_click_on_the_map(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let bounds = view.update(cx, |s, _| {
            s.camera.scale = 2.;
            s.bounds.get()
        });
        let a = bounds.center();
        let left = MouseButton::Left;
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_mouse_up(point(bounds.left() - px(2.), a.y), left, ctrl());
        view.read_with(cx, |s, _| close(s.camera.scale, 2.));
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(a, left, ctrl());
        view.read_with(cx, |s, _| close(s.camera.scale, 2.));
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_keystrokes("= -");
        cx.simulate_mouse_up(a, left, ctrl());
        view.read_with(cx, |s, _| close(s.camera.scale, 2.));
        cx.simulate_mouse_down(a, left, ctrl());
        cx.simulate_event(ScrollEvent {
            position: a,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        });
        cx.simulate_mouse_up(a, left, ctrl());
        view.read_with(cx, |s, _| {
            close(s.camera.scale, 2. * 0.144_f64.exp());
            assert!(s.map_button().is_none() && s.undo.is_empty());
        });
    }

    #[gpui::test]
    fn panning_cannot_start_a_selection_with_a_second_button(cx: &mut TestAppContext) {
        use MouseButton::{Left, Middle};
        let (_tmp, view, cx) = setup(cx);
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let b = a + point(px(24.), px(0.));
        cx.simulate_mouse_down(a, Middle, Default::default());
        cx.simulate_mouse_down(a, Left, Default::default());
        cx.simulate_mouse_up(a, Left, Default::default());
        cx.simulate_mouse_move(a + point(px(12.), px(0.)), Middle, Default::default());
        cx.simulate_mouse_up(b, Middle, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 0);
            assert!(s.undo.is_empty());
            close(s.camera.x, 14.5);
        });
    }

    #[gpui::test]
    fn placement_survives_an_unrelated_button_release(cx: &mut TestAppContext) {
        use MouseButton::{Left, Right};
        let (_tmp, view, cx) = setup(cx);
        view.update(cx, |s, _| s.tools.offset = Some((0, 0)));
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let b = a + point(px(24.), px(-12.));
        cx.simulate_mouse_down(a, Left, Default::default());
        cx.simulate_mouse_down(a, Right, Default::default());
        cx.simulate_mouse_up(a, Right, Default::default());
        cx.simulate_mouse_up(b, Left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.tools.offset, Some((2, -1)));
            assert!(s.undo.is_empty());
        });
    }

    #[gpui::test]
    fn deactivation_discards_the_preview_before_a_late_release(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        cx.update(|win, _| win.activate_window());
        cx.run_until_parked();
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        cx.simulate_mouse_down(a, MouseButton::Left, Default::default());
        view.read_with(cx, |s, _| assert!(s.drag.is_some()));
        cx.deactivate_window();
        cx.run_until_parked();
        cx.simulate_mouse_up(a, MouseButton::Left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 0);
            assert!(s.undo.is_empty());
        });
    }

    #[gpui::test]
    fn block_motion_coalesces_until_the_next_display_frame(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let start = view.read_with(cx, |s, _| s.bounds.get().center());
        cx.simulate_mouse_move(start, None, Default::default());
        let events = Rc::new(Cell::new(0));
        let _watch = cx.update(|_, cx| {
            let events = events.clone();
            cx.observe(&view, move |_, _| events.set(events.get() + 1))
        });
        // Dispatch all samples before drawing, like a high polling rate mouse.
        cx.update(|win, cx| {
            for dx in 1..=100 {
                let event = MouseMoveEvent {
                    position: start + point(px(dx as f32 / 25.), px(0.)),
                    ..Default::default()
                };
                win.dispatch_event(event.to_platform_input(), cx);
            }
        });
        view.read_with(cx, |app, _| {
            assert_eq!(app.hover.unwrap().block, Some((269, 264)));
            assert!(app.block_frame_pending);
        });
        assert_eq!(events.get(), 0);
        cx.update(|win, cx| win.simulate_next_frame(cx));
        cx.run_until_parked();
        assert_eq!(events.get(), 1);
        view.read_with(cx, |app, _| assert!(!app.block_frame_pending));
    }

    #[gpui::test]
    fn drag_only_notifies_when_the_preview_changes(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let events = Rc::new(Cell::new(0));
        let _watch = cx.update(|_, cx| {
            let events = events.clone();
            cx.observe(&view, move |_, _| events.set(events.get() + 1))
        });
        for shift in [false, true] {
            let mods = Modifiers {
                shift,
                ..Default::default()
            };
            let left = MouseButton::Left;
            cx.simulate_mouse_move(a, None, mods);
            cx.simulate_mouse_down(a, left, mods);
            events.set(0);
            for dx in 1..=100 {
                cx.simulate_mouse_move(a + point(px(dx as f32 / 25.), px(0.)), left, mods);
            }
            assert_eq!(events.get(), 0);
            let b = a + point(px(12.), px(0.));
            cx.simulate_mouse_move(b, left, mods);
            assert_eq!(events.get(), 1);
            // The button can be released outside the application. A move
            // over the same cell with no button must clear the stale preview.
            cx.simulate_mouse_move(b, None, mods);
            assert_eq!(events.get(), 2);
            cx.simulate_mouse_up(b, left, mods);
            view.read_with(cx, |s, _| assert!(s.undo.is_empty()));
        }
    }

    #[gpui::test]
    fn escape_cancels_a_stroke_before_closing_an_open_panel(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        cx.simulate_keystrokes("f1");
        let a = view.read_with(cx, |s, _| s.bounds.get().center());
        let mods = Modifiers {
            shift: true,
            ..Default::default()
        };
        cx.simulate_mouse_down(a, MouseButton::Left, mods);
        view.read_with(cx, |s, _| {
            assert!(s.stroke.is_some() && s.sidebar == Sidebar::Help)
        });
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(a, MouseButton::Left, mods);
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 0);
            assert!(s.undo.is_empty());
            assert!(s.sidebar == Sidebar::Help);
        });
    }

    #[gpui::test]
    fn pan_pinch_and_wheel_use_the_map_under_the_pointer(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = setup(cx);
        let bounds = view.read_with(cx, |app, _| app.bounds.get());
        let position = bounds.center() + point(px(30.), px(-18.));
        let local = viewport::local(position, bounds);
        let camera = |cx: &mut VisualTestContext| view.read_with(cx, |app, _| app.camera);
        let scroll = |delta| ScrollEvent {
            position,
            delta,
            ..Default::default()
        };
        let pan = scroll(ScrollDelta::Pixels(point(px(24.), px(-12.))));
        cx.simulate_event(pan.clone());
        let moved = camera(cx);
        close(moved.scale, 12.);
        close(moved.x, 14.5);
        close(moved.z, 17.5);
        let anchor = moved.at(local);
        cx.simulate_event(PinchEvent {
            position,
            delta: 0.5,
            phase: TouchPhase::Moved,
            ..Default::default()
        });
        close(camera(cx).scale, 18.);
        cx.simulate_event(scroll(ScrollDelta::Lines(point(0., 1.))));
        close(camera(cx).scale, 18. * 0.144_f64.exp());
        cx.simulate_event(ScrollEvent {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            ..pan
        });
        let zoomed = camera(cx);
        close(zoomed.scale, 18. * 0.072_f64.exp());
        close(zoomed.at(local).0, anchor.0);
        close(zoomed.at(local).1, anchor.1);
        view.read_with(cx, |app, _| {
            assert_eq!(app.hover, Some(app.hit(local)));
            assert_eq!(app.count, 0);
            assert!(app.undo.is_empty());
        });
        // Pan while dragging a selection. Its anchor stays fixed in the world.
        let center = bounds.center();
        cx.simulate_mouse_down(center, MouseButton::Left, Default::default());
        cx.simulate_event(ScrollEvent {
            position: center,
            delta: ScrollDelta::Pixels(point(px(-39.), px(0.))),
            ..Default::default()
        });
        cx.simulate_mouse_up(center, MouseButton::Left, Default::default());
        view.read_with(cx, |app, _| {
            assert_eq!(app.count, 3);
            assert_eq!(app.undo.len(), 1);
        });
    }
}
