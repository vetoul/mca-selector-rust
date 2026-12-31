//! Compare the map preview and pointer gestures with the actual import destinations.
use super::*;

#[gpui::test]
fn paste_targets_match_the_import_plan_across_region_edges(cx: &mut TestAppContext) {
    use mca_selector::relocate::Transfer;
    use mca_selector::selection::Mask;

    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("world");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let mut source = World::open(&folder).unwrap();
    for x in -1..=0 {
        for z in -1..=0 {
            source.regions.insert(Region(x, z), Mask::FULL);
        }
    }
    source.count = 4096;
    let source = Arc::new(source);
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let clipboard = jobs::Clipboard::copy(source.clone(), &all).unwrap();
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    view.update(cx, |s, _| {
        s.world = Some(world.clone());
        s.tools.clipboard = Some(clipboard);
        s.camera = Camera {
            x: 0.,
            z: 0.,
            scale: 4.,
            width: 800.,
            height: 800.,
        };
        for offset in [(-1, 1), (31, -29), (0, 0), (-32, -32)] {
            s.place_at(offset);
            for (limited, inverted) in [(false, false), (true, false), (true, true)] {
                let mut scope = Selection {
                    inverted,
                    ..Default::default()
                };
                for (x, z) in [(-1, 0), (0, 0), (31, 31), (32, 1), (-32, -33)] {
                    scope.set(x, z, !inverted);
                }
                s.apply(Arc::new(scope));
                s.tools.limit = limited;
                for overwrite in [false, true] {
                    s.tools.overwrite = overwrite;
                    s.refresh_placement();
                    let mut plan =
                        Transfer::import(&world, &source, &all, offset, overwrite).unwrap();
                    if limited {
                        plan.restrict(&s.selected);
                    }
                    let viewport::Paste::Chunks(targets) = s.paste_preview().unwrap() else {
                        panic!("expected chunk detail")
                    };
                    let mut drawn = Selection::default();
                    let mut total = 0;
                    for (r, cells) in targets {
                        assert!(cells.eligible.intersect(cells.skipped).is_empty());
                        drawn.set_mask(r, cells.eligible);
                        total += cells.eligible.len() + cells.skipped.len();
                    }
                    assert_eq!(total, 4096);
                    assert_eq!(drawn, plan.targets);
                }
            }
        }
        // At high zoom, a remote clipboard must not touch the destination index.
        s.camera.scale = 64.;
        s.place_at((5000, -8000));
        assert!(matches!(s.paste_preview(), Some(viewport::Paste::Chunks(m)) if m.is_empty()));
        // A pending cut must not hide an out-of-world placement error.
        s.place_at((1_874_999, 0));
        s.tools.limit = true;
        s.tools.overwrite = true;
        s.camera.x = 1_874_999.;
        s.refresh_placement();
        s.drag = Some(Rect {
            start: (1_874_998, 0),
            end: (1_874_998, 0),
            whole: false,
            add: false,
        });
        assert!(s.placement_counts().unwrap().is_err());
        assert!(matches!(s.paste_preview(), Some(viewport::Paste::Chunks(m))
            if !m.is_empty() && m.values().all(|p| p.eligible.is_empty())));
        s.cancel_map_gesture();
        s.camera.scale = 0.1;
        assert!(matches!(
            s.paste_preview(),
            Some(viewport::Paste::Footprint(..))
        ));
    });
}

#[gpui::test]
fn right_drag_edits_the_paste_destination_without_moving_the_preview(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("world");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let mut source = Selection::default();
    let mut destination = Selection::default();
    for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        source.set(x, z, true);
        destination.set(x + 16, z + 16, true);
    }
    let clipboard = jobs::Clipboard::copy(world.clone(), &source).unwrap();
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.world = Some(world);
        s.pending.insert((s.epoch, Region(0, 0)));
        s.camera.x = 16.5;
        s.camera.z = 16.5;
        s.camera.scale = 12.;
        s.apply(Arc::new(destination));
        s.tools.clipboard = Some(clipboard);
        s.place_at((16, 16));
        s.tools.limit = true;
        s.tools.overwrite = true;
        s
    });
    let check = |cx: &mut VisualTestContext, count| {
        view.update(cx, |s, _| {
            s.refresh_placement();
            let counts = s.placement_counts().unwrap().as_ref().unwrap();
            assert_eq!(s.count, count);
            assert_eq!((counts.empty, counts.occupied), (0, count));
            assert_eq!(s.can_import(), count > 0);
            assert_eq!(s.tools.offset, Some((16, 16)));
            assert_eq!(s.tools.clipboard.as_ref().unwrap().chunks.as_ref(), &source);
        });
    };
    let a = view.read_with(cx, |s, _| s.bounds.get().center());
    let b = a + point(px(12.), px(0.));
    let c = a + point(px(0.), px(12.));
    let d = b + point(px(0.), px(12.));
    let right = MouseButton::Right;
    let plain = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..plain
    };

    check(cx, 4);
    cx.simulate_mouse_down(a, right, plain);
    cx.simulate_mouse_move(d, right, plain);
    view.read_with(cx, |s, _| {
        assert!(!s.can_import());
        let viewport::Paste::Chunks(targets) = s.paste_preview().unwrap() else {
            panic!()
        };
        let cells = &targets[&Region(0, 0)];
        assert!(cells.eligible.is_empty());
        assert_eq!(cells.skipped.len(), 4);
    });
    cx.simulate_mouse_up(d, right, plain);
    check(cx, 0);
    cx.simulate_keystrokes("ctrl-z");
    check(cx, 4);
    cx.simulate_keystrokes("ctrl-y");
    check(cx, 0);
    cx.simulate_keystrokes("ctrl-z");

    // The brush leaves the bottom-left corner of the rectangle untouched.
    cx.simulate_mouse_down(a, right, shift);
    cx.simulate_mouse_move(b, right, shift);
    view.read_with(cx, |s, _| assert!(!s.can_import()));
    cx.simulate_mouse_up(d, right, shift);
    check(cx, 1);
    cx.simulate_mouse_down(c, right, plain);
    cx.simulate_mouse_up(c, right, plain);
    check(cx, 0);
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    check(cx, 4);

    view.update_in(cx, |s, win, cx| s.act(Action::Pan, win, cx));
    cx.simulate_mouse_down(a, right, plain);
    cx.simulate_mouse_move(b, right, plain);
    cx.simulate_mouse_up(b, right, plain);
    check(cx, 4);
    view.read_with(cx, |s, _| assert_eq!(s.camera.x, 15.5));

    view.update_in(cx, |s, win, cx| s.act(Action::Box, win, cx));
    cx.simulate_mouse_down(b, right, plain);
    cx.simulate_mouse_move(d, right, plain);
    view.read_with(cx, |s, _| assert!(s.drag.is_some()));
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(d, right, plain);
    check(cx, 4);
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        assert!(s.tools.offset.is_none());
        assert!(s.undo.is_empty());
    });

    // Opening another panel must not let a late button-up edit the selection.
    view.update(cx, |s, _| s.place_at((16, 16)));
    cx.simulate_mouse_down(b, right, shift);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_mouse_up(d, right, shift);
    view.read_with(cx, |s, _| {
        assert!(s.tools.offset.is_none() && s.stroke.is_none());
        assert!(s.undo.is_empty());
        assert_eq!(s.count, 4);
    });
}
