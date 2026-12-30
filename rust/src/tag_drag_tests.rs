use super::*;
use crate::desktop::tag_editor::tests::editor_fixture;

fn list(n: usize) -> String {
    format!(
        "[{}]",
        (0..n).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
    )
}

fn begin(cx: &mut VisualTestContext, start: Point<Pixels>, end: Point<Pixels>) {
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(
        point(start.x + px(12.), start.y),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
}

fn row_position(editor: &Editor, offset: usize, x: f32, y: f32) -> Point<Pixels> {
    let area = editor.table_bounds();
    area.origin + point(px(x), px(offset as f32 * scroll::STRIDE + y))
}

fn check_values(doc: &Document, count: i32, from: usize, to: usize) {
    let mut expected = (0..count).map(Value::Int).collect::<Vec<_>>();
    let moved = expected.remove(from);
    expected.insert(to, moved);
    let actual = doc.get("region", &["sample".into()]).unwrap();
    assert_eq!(actual.as_ref(), &Value::List(expected));
}

#[gpui::test]
fn list_insertions_match_java_and_reopen_in_saved_copies(cx: &mut TestAppContext) {
    use mca_selector::operations::{Edit, apply};
    // Same gaps as TagMoveOracle. The first and last quarters of the
    // target row pick opposite sides even when the drag began offscreen.
    for (from, target, dy, to) in [
        (1, 52, 4., 51),
        (1, 52, 32., 52),
        (52, 1, 4., 1),
        (52, 1, 32., 2),
        (0, 63, 32., 63),
        (63, 0, 4., 0),
        (0, 1, 4., 0),
        (1, 0, 32., 1),
    ] {
        let (tmp, view, cx) = editor_fixture(cx, &list(64));
        cx.simulate_keystrokes("home");
        let file = tmp.path().join("test/region/r.0.0.mca");
        let original = std::fs::read(&file).unwrap();
        let row = |cx: &mut VisualTestContext, index, y| {
            let point = view.update(cx, |s, cx| {
                let e = s.inspector.as_mut().unwrap();
                e.scroll_to(index, &mut s.tags).unwrap();
                cx.notify();
                row_position(e, index - e.view.first, 50., y)
            });
            cx.run_until_parked();
            point
        };
        let start = row(cx, from, 18.);
        begin(cx, start, start);
        let end = row(cx, target, dy);
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        let (world, doc) = view.read_with(cx, |s, _| {
            assert!(!s.error, "{}", s.status);
            let e = s.inspector.as_ref().unwrap();
            check_values(&e.doc, 64, from, to);
            assert_eq!(e.history.cursor, usize::from(from != to));
            if from != to {
                assert_eq!(e.selected.as_ref(), Some(&to.to_string()));
            }
            (s.world.clone().unwrap(), e.doc.clone())
        });
        if from != to {
            cx.simulate_keystrokes("ctrl-z");
            view.read_with(cx, |s, _| {
                check_values(&s.inspector.as_ref().unwrap().doc, 64, 0, 0)
            });
            cx.simulate_keystrokes("ctrl-y");
            view.read_with(cx, |s, _| {
                check_values(&s.inspector.as_ref().unwrap().doc, 64, from, to)
            });
        }
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let dst = tmp.path().join("edited");
        apply(&world, &selection, Edit::Tags(&doc), &dst).unwrap();
        let reopened = Document::open(&World::open(&dst).unwrap(), &selection).unwrap();
        check_values(&reopened, 64, from, to);
        assert_eq!(std::fs::read(file).unwrap(), original);
    }
}

#[gpui::test]
fn gaps_accept_drops_only_in_indexed_containers(cx: &mut TestAppContext) {
    for (original, expected) in [
        ("[0,1,2,3]", "[1,2,0,3]"),
        ("[I;0,1,2,3]", "[I;1,2,0,3]"),
        ("{a:0,b:1,c:2,d:3}", "{a:0,b:1,c:2,d:3}"),
    ] {
        let (_tmp, view, cx) = editor_fixture(cx, original);
        cx.simulate_keystrokes("home");
        let (start, end) = view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            (
                row_position(e, 0, 60., 18.),
                row_position(e, 2, 60., scroll::HEIGHT + scroll::GAP / 2.),
            )
        });
        begin(cx, start, end);
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        view.read_with(cx, |s, _| {
            assert!(!s.error, "{}", s.status);
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.history.cursor, usize::from(original != expected));
            assert_eq!(
                e.doc.get(e.layer, &e.path).unwrap().as_ref(),
                &fastsnbt::from_str::<Value>(expected).unwrap()
            );
        });
    }
}

#[gpui::test]
fn row_edges_take_priority_over_nested_values(cx: &mut TestAppContext) {
    for (dy, expected) in [(4., "[{b:2},{a:1},{c:3}]"), (32., "[{b:2},{c:3},{a:1}]")] {
        let (_tmp, view, cx) = editor_fixture(cx, "[{a:1},{b:2},{c:3}]");
        cx.simulate_keystrokes("home");
        let (start, end) = view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            (row_position(e, 0, 60., 18.), row_position(e, 2, 340., dy))
        });
        begin(cx, start, end);
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(!s.error, "{}", s.status);
            assert_eq!(e.path, ["sample"]);
            assert_eq!(
                e.doc.get(e.layer, &e.path).unwrap().as_ref(),
                &fastsnbt::from_str::<Value>(expected).unwrap()
            );
        });
    }
}

#[gpui::test]
fn holding_the_edge_scrolls_and_escape_keeps_the_editor_open(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = editor_fixture(cx, &list(120));
    cx.simulate_keystrokes("home");
    let first = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| s.inspector.as_ref().unwrap().view.first)
    };
    let tick = |cx: &mut VisualTestContext| {
        cx.background_executor
            .advance_clock(Duration::from_millis(90));
        cx.run_until_parked();
    };
    let (top, middle, bottom, outside) = view.read_with(cx, |s, _| {
        let e = s.inspector.as_ref().unwrap();
        let top = row_position(e, 0, 50., 4.);
        (
            top,
            row_position(e, 2, 50., 18.),
            row_position(e, e.view.capacity - 1, 50., 32.),
            point(e.table_bounds().left() - px(4.), top.y),
        )
    });
    begin(cx, middle, bottom);
    tick(cx);
    assert_eq!(first(cx), 0);
    for _ in 0..6 {
        tick(cx);
    }
    let shifted = first(cx);
    assert!(shifted >= 4, "Only moved {shifted} rows");
    for position in [middle, outside] {
        cx.simulate_mouse_move(position, MouseButton::Left, Default::default());
        for _ in 0..3 {
            tick(cx);
        }
        assert_eq!(first(cx), shifted);
    }
    cx.simulate_mouse_move(top, MouseButton::Left, Default::default());
    for _ in 0..4 {
        tick(cx);
    }
    let back = first(cx);
    assert!(back < shifted);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(top, MouseButton::Left, Default::default());
    for _ in 0..4 {
        tick(cx);
    }
    view.read_with(cx, |s, cx| {
        assert!(!cx.has_active_drag());
        let e = s.inspector.as_ref().unwrap();
        assert_eq!(back, e.view.first);
        assert_eq!(e.history.cursor, 0);
        check_values(&e.doc, 120, 0, 0);
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for GPUI drag and drop frame readback"]
fn native_tag_drag_scrolls_without_mouse_moves() -> Result<()> {
    use mca_selector::fixture;
    use std::time::Instant;

    const N: usize = 29;
    compact_layout::compact_async(
        "MCA_SELECTOR_TAG_DRAG_FRAMES",
        async move |cx, handle, output| {
            let tmp = tempfile::tempdir()?;
            let src = tmp.path().join("world");
            fixture::generate(&src, 1, false)?;
            let world = Arc::new(World::open(&src)?);
            let mut sel = Selection::default();
            sel.set(0, 0, true);
            let mut doc = Document::open(&world, &sel)?;
            doc.change("region", &[], Mutation::Insert("sample", &list(N)))?;
            cx.update_window(handle, |root, win, cx| {
                root.downcast::<Studio>().unwrap().update(cx, |s, _| {
                    s.world = Some(world);
                    let mut editor = Editor::new(doc);
                    editor.path.push("sample".into());
                    s.inspector = Some(editor);
                });
                win.draw(cx).clear(cx);
                win.draw(cx).clear(cx);
            })?;
            for down in [true, false] {
                let edge = cx.update_window(handle, |root, win, cx| -> Result<_> {
                    let view = root.downcast::<Studio>().unwrap();
                    let editor = view.read(cx).inspector.as_ref().unwrap();
                    let last = editor.view.capacity - 1;
                    ensure!(last < N - 2);
                    let start = row_position(editor, if down { 0 } else { last }, 54., 18.);
                    let edge = if down {
                        // Hover in the unused space below the last full row.
                        let table = editor.table_bounds();
                        let y = table.bottom() - px(2.);
                        ensure!(y > row_position(editor, last, 0., scroll::HEIGHT).y);
                        point(table.left() + px(120.), y)
                    } else {
                        row_position(editor, 0, 120., 4.)
                    };
                    win.dispatch_event(
                        MouseDownEvent {
                            position: start,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    for position in [point(start.x + px(15.), start.y), edge] {
                        win.dispatch_event(
                            MouseMoveEvent {
                                position,
                                pressed_button: Some(MouseButton::Left),
                                ..Default::default()
                            }
                            .to_platform_input(),
                            cx,
                        );
                    }
                    win.draw(cx).clear(cx);
                    ensure!(cx.has_active_drag());
                    Ok(edge)
                })??;
                // Send no further movement while the timer scrolls multiple screens.
                let start = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    let (first, last) = cx.update_window(handle, |root, win, cx| {
                        win.draw(cx).clear(cx);
                        let view = root.downcast::<Studio>().unwrap();
                        let table = &view.read(cx).inspector.as_ref().unwrap().view;
                        (table.first, N - table.capacity)
                    })?;
                    if first == if down { last } else { 0 } {
                        break;
                    }
                    ensure!(
                        start.elapsed() < Duration::from_secs(8),
                        "Drag stalled at {first} of {last}"
                    );
                }
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let view = root.downcast::<Studio>().unwrap();
                    let name = if down { "down" } else { "up" };
                    let before = win.render_to_image()?;
                    win.dispatch_event(
                        MouseUpEvent {
                            position: edge,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let state = view.read(cx);
                    ensure!(!cx.has_active_drag() && !state.error, "{}", state.status);
                    let editor = state.inspector.as_ref().unwrap();
                    let to = if down { N - 1 } else { 0 };
                    ensure!(
                        editor.selected.as_ref() == Some(&to.to_string()),
                        "Wrong selection: {:?}",
                        editor.selected
                    );
                    check_values(&editor.doc, N as i32, 0, to);
                    let after = win.render_to_image()?;
                    ensure!(before != after);
                    if let Some(dir) = &output {
                        before.save(dir.join(format!("{name}-drag.png")))?;
                        after.save(dir.join(format!("{name}-drop.png")))?;
                    }
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
