use super::*;
use map_controls::Section;
use overlay_controls::{FLIP_BUTTON, UPDATE_BUTTON};

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
    ui_language::set(0);
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("region")).unwrap();
    std::fs::create_dir_all(temp.path().join("DIM-1/region")).unwrap();
    let world = Arc::new(World::open(temp.path()).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.accept_index(world);
        s.map = Settings::default();
        s.control(Control::Section(Section::Overlay));
        s.control(Control::Hues);
        s
    });
    cx.run_until_parked();
    (temp, view, cx)
}

#[test]
fn coincident_handles_remain_independent_and_a_click_keeps_precision() {
    let track = Bounds::new(point(px(37.), px(0.)), size(px(253.), px(32.)));
    let fields = ["0.50000000".to_owned(), "0.5".to_owned()];
    for index in 0..2 {
        let at = center(track, index, 0.5) + point(px(3.), px(0.));
        let drag = Drag::start(track, &fields, at);
        assert_eq!(drag.index, index);
        assert_eq!(drag.at(track, at.x, &fields), fields[index]);
        assert_eq!(drag.at(track, track.right() + px(10.), &fields), "1");
        assert_eq!(drag.at(track, track.left() - px(10.), &fields), "0");
    }
    for text in ["", "NaN", "inf", "1.2", "-0.001"] {
        assert!(parse(text).is_none());
    }
}

#[gpui::test]
fn drag_and_flip_only_edit_the_draft_until_apply(cx: &mut TestAppContext) {
    let (_temp, view, cx) = setup(cx);
    let (track, epoch, applied) = view.read_with(cx, |s, _| {
        (s.gradient.track.get(), s.epoch, s.map.current())
    });
    assert!(track.size.width > px(150.));
    let start = center(track, 1, 0.);
    let end = center(track, 1, 0.875);
    let left = MouseButton::Left;
    cx.simulate_mouse_down(start, left, Default::default());
    for n in 1..=24 {
        cx.simulate_mouse_move(center(track, 1, n as f32 / 32.), left, Default::default());
    }
    view.read_with(cx, |s, _| {
        let fields = s.map.hues.as_ref().unwrap();
        assert_eq!(s.gradient.field(fields, 1), "0.75");
        assert_eq!(fields[1], "0");
        assert_eq!(s.map.current(), applied);
        assert_eq!(s.epoch, epoch);
    });
    cx.simulate_mouse_up(end, left, Default::default());
    cx.simulate_click(FLIP_BUTTON.get().unwrap().center(), Default::default());
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.hues.as_ref().unwrap(), &["0.875", "0.6666667"]);
        assert_eq!(s.epoch, epoch);
        assert_eq!(s.map.current(), applied);
        s.act(Action::Map(Control::Apply), win, cx);
        assert_eq!(s.map.overlay.hues(), Some((0.875, 0.6666667)));
        assert_eq!(s.epoch, epoch + 1);
        assert_eq!(s.count, 0);
    });
}

#[gpui::test]
fn capture_loss_and_escape_discard_the_preview(cx: &mut TestAppContext) {
    let (_temp, view, cx) = setup(cx);
    let (track, fields, epoch) = view.read_with(cx, |s, _| {
        (s.gradient.track.get(), s.map.hues.clone(), s.epoch)
    });
    let start = center(track, 0, 2. / 3.);
    let end = point(track.right() + px(350.), start.y);
    let left = MouseButton::Left;
    for escape in [true, false] {
        cx.simulate_mouse_down(start, left, Default::default());
        cx.simulate_mouse_move(end, left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.gradient.drag.as_ref().unwrap().value, "1")
        });
        if escape {
            cx.simulate_keystrokes("escape");
        } else {
            cx.simulate_mouse_move(end, None, Default::default());
        }
        cx.simulate_mouse_up(end, left, Default::default());
        view.read_with(cx, |s, _| {
            assert!(s.gradient.drag.is_none());
            assert_eq!(s.map.hues, fields);
            assert_eq!(s.epoch, epoch);
        });
    }
    cx.simulate_mouse_down(start, left, Default::default());
    cx.simulate_mouse_up(end, left, Default::default());
    view.read_with(cx, |s, _| {
        assert_eq!(s.map.hues.as_ref().unwrap()[0], "1");
        assert_eq!(s.epoch, epoch);
        assert!(s.map_button().is_none() && s.gradient.drag.is_none());
    });
}

#[gpui::test]
fn a_queued_click_cannot_edit_presets_behind_a_chooser_or_after_reset(cx: &mut TestAppContext) {
    let (_temp, view, cx) = setup(cx);
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Map(Control::Smooth), win, cx);
        s.act(Action::Map(Control::Remember), win, cx);
        s.map.high = "500".into();
        let hues = s.map.hues.clone();
        let saved = s.map.presets.clone();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        s.change(selection);
        for png in [true, false] {
            if png {
                let bounds =
                    mca_selector::tiles::PngBounds::measure(s.world.as_ref().unwrap(), &s.selected)
                        .unwrap();
                s.accept_png_size(&s.selected.clone(), bounds);
            } else {
                s.switch_dimension();
            }
            for action in [
                Control::FlipHues,
                Control::Remember,
                Control::UpdatePreset(0),
                Control::Toggle(0),
                Control::Choose(0),
                Control::Remove(0),
            ] {
                s.act(Action::Map(action), win, cx);
                assert_eq!(s.png.is_some(), png);
                assert_eq!(s.dimension_picker.is_some(), !png);
                assert_eq!(s.map.hues, hues);
                assert_eq!(s.map.presets, saved);
                assert_eq!(s.map.high, "500");
            }
            s.png = None;
            s.dimension_picker = None;
        }
        s.act(Action::Map(Control::ResetView), win, cx);
        s.act(Action::Map(Control::UpdatePreset(0)), win, cx);
        assert_eq!(s.map.presets, saved);
        assert!(!s.map.active);
        assert_eq!(s.map.selected_preset, None);
    });
}

#[gpui::test]
fn updating_preserves_rotation_and_rejects_stale_targets(cx: &mut TestAppContext) {
    let (_temp, view, cx) = setup(cx);
    let (before, scroll) = view.update_in(cx, |s, win, cx| {
        for high in 1..=5 {
            s.map.high = high.to_string();
            s.act(Action::Map(Control::Remember), win, cx);
        }
        assert_eq!(s.map.preset_page, 1);
        s.act(Action::Map(Control::Toggle(4)), win, cx);
        s.map.high = "1 hour".into();
        (s.epoch, s.panel_scroll(ScrollPanel::View).clone())
    });
    cx.run_until_parked();
    scroll.set_offset(point(px(0.), -scroll.max_offset().y));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    cx.simulate_click(UPDATE_BUTTON.get().unwrap().center(), Default::default());
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.map.presets.len(), 5);
        assert_eq!(s.map.presets[4].high, 72000);
        assert!(!s.map.presets[4].enabled);
        assert_eq!(s.status, "Preset updated");
        assert_eq!(s.epoch, before + 1);
        let saved = s.map.presets.clone();
        let current = s.map.current();
        let update = Action::Map(Control::UpdatePreset(4));
        s.act(update, win, cx);
        s.map.high = "1".into();
        s.act(update, win, cx);
        assert!(s.error && s.status == "Duplicate saved overlay");
        assert_eq!(s.map.presets, saved);
        assert_eq!(s.map.current(), current);
        s.map.high = "30".into();
        s.act(Action::Map(Control::Page(0)), win, cx);
        s.act(update, win, cx);
        assert_eq!(s.map.presets, saved);
        assert_eq!(s.epoch, before + 1);
        s.act(Action::Map(Control::Remove(1)), win, cx);
        assert!(s.map.editing_preset(3));
        s.act(update, win, cx);
        assert_eq!(s.map.presets[3].high, 72000);
        s.act(Action::Map(Control::Remove(3)), win, cx);
        assert_eq!(s.map.selected_preset, None);
        s.act(Action::Map(Control::Choose(0)), win, cx);
        s.act(Action::Map(Control::Cycle), win, cx);
        assert_eq!(s.map.selected_preset, None);
    });
}
