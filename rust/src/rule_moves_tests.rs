use super::super::tests::{QUERY, setup};
use super::*;
use Place::*;
use anyhow::Result;
use mca_selector::{fixture, query::Query};

fn move_to(from: usize, to: usize, place: Place) -> Edit {
    Edit::Move(Move { from, to, place })
}

#[test]
fn keep_the_connector_at_edges_and_adopt_the_group_when_appending() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let folder = tmp.path().join("Isles");
    fixture::generate(&folder, 1, false)?;
    let world = World::open(&folder)?;
    for (query, from, to, place, expected) in [
        (QUERY, 1, 2, Inside, "zPos = 1 OR yPos = 2 OR xPos = 0"),
        (QUERY, 4, 1, Before, "(yPos = 2 OR xPos = 0) AND zPos = 1"),
        (QUERY, 1, 3, After, "zPos = 1 AND xPos = 0 OR yPos = 2"),
        (QUERY, 4, 0, Inside, "xPos = 0 AND zPos = 1 AND yPos = 2"),
        (QUERY, 2, 1, Before, "(zPos = 1 OR yPos = 2) AND xPos = 0"),
        (
            "xPos = 0 AND !(zPos = 1 OR yPos = 2)",
            1,
            2,
            Inside,
            "!(zPos = 1 OR yPos = 2 OR xPos = 0)",
        ),
        (
            "xPos = 0 OR !(zPos = 1)",
            1,
            2,
            Inside,
            "!(zPos = 1 OR xPos = 0)",
        ),
        (
            "xPos = 0 OR !(zPos = 1)",
            2,
            1,
            Before,
            "!(zPos = 1) OR xPos = 0",
        ),
    ] {
        let mut builder = Builder::open(query)?;
        let moved = builder.rows()[from].1.clone();
        builder.edit(move_to(from, to, place))?;
        assert_eq!(*builder.node(&builder.path), moved);
        let text = builder.root.source()?;
        assert_eq!(text, expected);
        assert_eq!(
            Query::parse(&text)?.run(&world, None)?,
            Query::parse(expected)?.run(&world, None)?
        );
    }
    Ok(())
}

fn leaves(draft: &Builder) -> Vec<String> {
    let mut values = draft
        .rows()
        .iter()
        .filter(|(_, rule)| matches!(rule, Rule::Check(..)))
        .map(|(_, rule)| rule.source().unwrap())
        .collect::<Vec<_>>();
    values.sort();
    values
}

#[test]
fn rejected_moves_keep_the_rule_tree_and_explain_the_target_in_each_language() -> Result<()> {
    let mut builder = Builder::open("xPos = 0 AND !(zPos = 1 OR yPos = 2)")?;
    let original = builder.root.clone();
    for (action, message) in [
        (move_to(2, 4, Before), "Cannot move a group into itself"),
        (move_to(3, 1, After), "Move the enclosing NOT rule"),
        (move_to(1, 4, Inside), "Choose a group"),
    ] {
        let reason = builder.edit(action).unwrap_err().to_string();
        assert_eq!(reason, message);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            assert_eq!(
                tr(&reason) == message,
                index == 0,
                "{} {message}",
                lang.code
            );
            if message.contains("NOT") {
                assert!(tr(&reason).contains("NOT"));
            }
        }
        ui_language::set(0);
        assert_eq!(builder.root, original);
        assert!(!builder.available(false));
    }
    Ok(())
}

#[test]
fn every_drop_preserves_all_conditions_or_rejects_the_whole_move() -> Result<()> {
    let query =
        r#"(xPos = 1 OR !(zPos = 2 AND xPos = 1)) AND (Selection = "a;b.csv" OR !(yPos = 4))"#;
    let original = Builder::open(query)?;
    let rows = original.rows();
    let expected = leaves(&original);
    for (from, (source, moved)) in rows.iter().enumerate() {
        let free = source
            .split_last()
            .is_some_and(|(_, parent)| !matches!(original.node(parent), Rule::Not(..)));
        for (to, (target, dest)) in rows.iter().enumerate() {
            for place in [Before, After, Inside] {
                let mut draft = Builder::open(query)?;
                draft.edit(Edit::Select(4))?;
                let path = draft.path.clone();
                let outcome = draft.edit(move_to(from, to, place));
                if !free
                    || target.starts_with(source)
                    || (place == Inside && matches!(dest, Rule::Check(..)))
                {
                    assert!(outcome.is_err());
                    assert_eq!(draft.root, original.root);
                    assert!(draft.path == path);
                    assert!(!draft.available(false));
                } else {
                    outcome?;
                    assert_eq!(draft.node(&draft.path), *moved);
                    assert_eq!(leaves(&draft), expected);
                    assert_eq!(draft.rows().len(), rows.len());
                    assert_eq!(Rule::parse(&draft.root.source()?)?, draft.root);
                    if draft.root != original.root {
                        let after = (draft.root.clone(), draft.path.clone());
                        draft.edit(Edit::Undo)?;
                        assert_eq!(draft.root, original.root);
                        assert!(draft.path == path);
                        draft.edit(Edit::Redo)?;
                        assert_eq!(draft.root, after.0);
                        assert!(draft.path == after.1);
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn consecutive_value_edits_share_other_lines_but_invalidate_old_drag_handles() -> Result<()> {
    let mut draft = Builder::open(QUERY)?;
    draft.edit(Edit::Select(3))?;
    let before = draft.lines();
    let revision = Rc::downgrade(&draft.revision);
    draft.value_mut().clear();
    draft.value_mut().push('4');
    draft.value_mut().push('2');
    assert!(revision.upgrade().is_none());
    let after = draft.lines();
    assert_eq!(before[3].title.as_ref(), "zPos = 1");
    assert_eq!(after[3].title.as_ref(), "zPos = 42");
    for i in 0..after.len() {
        assert_eq!(Rc::ptr_eq(&before[i], &after[i]), i != 3);
    }
    draft.edit(Edit::Undo)?;
    assert_eq!(draft.lines()[3].title.as_ref(), "zPos = 1");
    draft.edit(Edit::Redo)?;
    assert_eq!(draft.lines()[3].title.as_ref(), "zPos = 42");
    Ok(())
}

#[test]
fn grouping_over_the_token_limit_is_atomic() -> Result<()> {
    let query = (0..128)
        .map(|i| format!("xPos = {i}"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut draft = Builder::open(&query)?;
    draft.edit(Edit::Select(254))?;
    assert!(draft.edit(move_to(254, 253, After)).is_err());
    assert_eq!(draft.value(), "127");
    assert_eq!(draft.root.source()?, query);
    assert!(!draft.available(false));
    Ok(())
}

fn at(draft: &Builder, index: usize, y: f32) -> Result<Point<Pixels>> {
    use anyhow::{Context as _, ensure};
    let state = draft.scroll.0.borrow();
    let bounds = state.base_handle.bounds();
    let count = draft.rows().len();
    let top = if fits(count) {
        state
            .base_handle
            .bounds_for_item(index)
            .context("row has no layout")?
            .top()
    } else {
        let size = state.last_item_size.context("rule list has no layout")?;
        bounds.top() + size.contents.height / count as f32 * index
    };
    let p = point(
        bounds.left() + px(110.),
        top + px(y) + state.base_handle.offset().y,
    );
    ensure!(
        bounds.contains(&p),
        "row {index} at {p:?} is outside {bounds:?}"
    );
    Ok(p)
}

fn begin(cx: &mut VisualTestContext, start: Point<Pixels>, end: Point<Pixels>) {
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(
        point(start.x + px(14.), start.y),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
}

fn release(cx: &mut VisualTestContext, end: Point<Pixels>) {
    cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
    cx.run_until_parked();
}

#[gpui::test]
fn a_new_condition_is_fully_visible_across_list_sizes(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    for step in 0..10 {
        view.update_in(cx, |s, win, cx| {
            s.act(Action::Rules(Edit::Select(0)), win, cx);
            s.act(Action::Rules(Edit::Pick(Pick::And)), win, cx);
        });
        cx.simulate_input("#Entities");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            let draft = s.builder.as_ref().unwrap();
            let index = 6 + 2 * step;
            assert!(draft.lines()[index].active);
            at(draft, index, 1.).unwrap();
            at(draft, index, HEIGHT - 1.).unwrap();
            assert_eq!(s.filter.query, QUERY);
        });
    }
}

#[gpui::test]
fn navigate_and_shrink_back_to_an_unscrolled_tree(cx: &mut TestAppContext) {
    let query = (0..15)
        .map(|i| format!("xPos = {i}"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let (_tmp, view, cx) = setup(&query, cx);
    for (keys, row) in [
        ("ctrl-end", 28),
        ("ctrl-up", 27),
        ("ctrl-down", 28),
        ("ctrl-home", 0),
    ] {
        cx.simulate_keystrokes(keys);
        view.read_with(cx, |s, _| {
            let d = s.builder.as_ref().unwrap();
            assert!(d.lines()[row].active);
            at(d, row, 1.).unwrap();
            at(d, row, HEIGHT - 1.).unwrap();
        });
    }
    cx.simulate_keystrokes("ctrl-end enter");
    cx.simulate_input("999");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        assert_eq!(s.builder.as_ref().unwrap().value(), "999")
    });
    for n in (2..=14).rev() {
        cx.simulate_keystrokes("ctrl-end");
        view.update_in(cx, |s, win, cx| s.act(Action::Rules(Edit::Remove), win, cx));
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            let d = s.builder.as_ref().unwrap();
            assert_eq!(d.lines().len(), 2 * n - 1);
            assert!(d.lines()[0].active);
            at(d, 0, 1.).unwrap();
            if fits(2 * n - 1) {
                at(d, 2 * n - 2, HEIGHT - 1.).unwrap();
            }
            assert_eq!(s.filter.query, query);
        });
    }
}

#[gpui::test]
fn undoing_a_drop_leaves_the_map_selection_alone(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    view.update(cx, |s, _| {
        s.map.java_keys = false;
        let mut selection = Selection::default();
        selection.set(3, 4, true);
        s.change(selection);
    });
    let (start, end) = view.read_with(cx, |s, _| {
        let draft = s.builder.as_ref().unwrap();
        (at(draft, 1, 18.).unwrap(), at(draft, 2, 18.).unwrap())
    });
    begin(cx, start, end);
    release(cx, end);
    let check = |cx: &mut VisualTestContext, query: &str| {
        view.read_with(cx, |s, _| {
            assert_eq!(s.builder.as_ref().unwrap().root.source().unwrap(), query);
            assert!(s.selected.contains(3, 4));
            assert_eq!((s.undo.len(), s.redo.len()), (1, 0));
            assert_eq!(s.filter.query, QUERY);
            assert!(!s.busy && !s.error);
        });
    };
    let moved = "zPos = 1 OR yPos = 2 OR xPos = 0";
    check(cx, moved);
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    check(cx, QUERY);
    cx.simulate_keystrokes("ctrl-y");
    check(cx, moved);
    cx.simulate_keystrokes("escape ctrl-z");
    view.read_with(cx, |s, _| {
        assert!(s.builder.is_none());
        assert!(!s.selected.contains(3, 4));
        assert_eq!((s.undo.len(), s.redo.len()), (0, 1));
    });
}

#[gpui::test]
fn typing_and_draft_history_have_independent_undo_boundaries(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    let check = |cx: &mut VisualTestContext, value: &str, editing: bool| {
        view.read_with(cx, |s, _| {
            assert_eq!(s.builder.as_ref().unwrap().value(), value);
            assert_eq!(s.editing.is_some(), editing);
            assert_eq!(s.filter.query, QUERY);
        });
    };
    cx.simulate_keystrokes("ctrl-end enter");
    cx.simulate_input("37");
    cx.simulate_input("4");
    cx.simulate_keystrokes("ctrl-z");
    check(cx, "37", true);
    cx.simulate_keystrokes("enter ctrl-home ctrl-z");
    check(cx, "2", false);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("80");
    cx.simulate_keystrokes("escape ctrl-shift-z");
    check(cx, "37", false);
    cx.simulate_keystrokes("ctrl-z enter");
    cx.simulate_input("1234");
    cx.simulate_keystrokes("enter ctrl-y");
    check(cx, "1234", false);
    cx.simulate_keystrokes("ctrl-z");
    check(cx, "2", false);
}

#[gpui::test]
fn drag_before_after_and_into_change_the_draft_until_use(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    for (from, to, y, expected) in [
        (2, 1, 5., "(zPos = 1 OR yPos = 2) AND xPos = 0"),
        (1, 2, 30., "(zPos = 1 OR yPos = 2) AND xPos = 0"),
        (2, 3, 31., "(yPos = 2 OR zPos = 1) AND xPos = 0"),
        (4, 1, 18., "yPos = 2 OR zPos = 1 OR xPos = 0"),
    ] {
        let (start, end) = view.read_with(cx, |s, _| {
            let draft = s.builder.as_ref().unwrap();
            (at(draft, from, 18.).unwrap(), at(draft, to, y).unwrap())
        });
        begin(cx, start, end);
        release(cx, end);
        view.read_with(cx, |s, _| {
            assert_eq!(s.filter.query, QUERY);
            assert_eq!(s.builder.as_ref().unwrap().root.source().unwrap(), expected);
            assert!(!s.busy && !s.error);
        });
    }
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Edit::Use), win, cx);
        assert_eq!(s.filter.query, "yPos = 2 OR zPos = 1 OR xPos = 0");
        assert!(s.builder.is_none() && !s.busy);
    });
}

#[gpui::test]
fn escape_edits_and_reopening_the_same_query_all_cancel_a_drag(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    for step in 0..3 {
        let (start, end) = view.read_with(cx, |s, _| {
            let draft = s.builder.as_ref().unwrap();
            (at(draft, 2, 18.).unwrap(), at(draft, 1, 4.).unwrap())
        });
        begin(cx, start, end);
        view.read_with(cx, |_, cx| assert!(cx.has_active_drag()));
        if step == 0 {
            cx.simulate_keystrokes("escape");
        } else {
            view.update_in(cx, |s, win, cx| {
                if step == 1 {
                    s.act(Action::Rules(Edit::Cancel), win, cx);
                    s.act(Action::Rules(Edit::Open), win, cx);
                } else {
                    s.act(Action::Rules(Edit::Select(1)), win, cx);
                    *s.builder.as_mut().unwrap().value_mut() = "27".into();
                }
            });
        }
        release(cx, end);
        view.read_with(cx, |s, cx| {
            assert!(!cx.has_active_drag());
            assert_eq!(s.filter.query, QUERY);
            let expected = if step == 2 {
                QUERY.replace("= 0", "= 27")
            } else {
                QUERY.into()
            };
            assert_eq!(s.builder.as_ref().unwrap().root.source().unwrap(), expected);
        });
    }
}

#[test]
fn edge_scroll_follows_elapsed_time_without_skipping_rows() {
    use std::time::Duration;

    assert_eq!(scroll_step(Duration::ZERO), px(0.));
    // The same 100 ms can arrive in a single callback on a busy desktop.
    let regular = scroll_step(Duration::from_millis(20)) * 5.;
    let delayed = scroll_step(Duration::from_millis(100));
    assert!((regular - delayed).abs() < px(0.01));
    assert!((delayed - px(34.)).abs() < px(0.01));

    // Eight callbacks a second must still traverse the long rule list
    // in the native drag test. A long pause must never skip a whole row.
    let slow = scroll_step(Duration::from_millis(125));
    assert!(slow * 16. >= px(540.));
    assert_eq!(scroll_step(Duration::from_secs(2)), px(STRIDE));
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for rule drag and drop frame readback"]
fn compact_rule_moves_in_every_language() -> Result<()> {
    use anyhow::ensure;
    use std::time::{Duration, Instant};

    let down = |position| {
        MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input()
    };
    let drag = |position| {
        MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Default::default(),
        }
        .to_platform_input()
    };
    let up = |position| {
        MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 1,
        }
        .to_platform_input()
    };

    compact_layout::compact_async(
        "MCA_SELECTOR_RULE_MOVE_FRAMES",
        async move |cx, handle, output| {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("Isles");
            fixture::generate(&root, 1, false)?;
            let world = Arc::new(World::open(&root)?);
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let view = root.downcast::<Studio>().unwrap();
                    view.update(cx, |s, cx| {
                        ui_language::set(locale);
                        s.accept_index(world.clone());
                        s.filter.query = QUERY.into();
                        s.act(Action::Rules(Edit::Open), win, cx);
                    });
                    win.draw(cx).clear(cx);
                    let draft = view.read(cx).builder.as_ref().unwrap();
                    let start = at(draft, 1, 18.)?;
                    let end = at(draft, 2, 18.)?;
                    win.dispatch_event(down(start), cx);
                    win.dispatch_event(drag(point(start.x + px(12.), start.y)), cx);
                    win.dispatch_event(drag(end), cx);
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    ensure!(cx.has_active_drag(), "No drag for {}", lang.code);
                    let before = win.render_to_image()?;
                    win.dispatch_event(up(end), cx);
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let s = view.read(cx);
                    ensure!(
                        !s.busy && !s.error && s.filter.query == QUERY && s.count == 0,
                        "{}",
                        s.status
                    );
                    let draft = s.builder.as_ref().unwrap();
                    ensure!(
                        draft.root.source()? == "zPos = 1 OR yPos = 2 OR xPos = 0",
                        "Drop in {}",
                        lang.code
                    );
                    let after = win.render_to_image()?;
                    if let Some(dir) = &output {
                        before.save(dir.join(format!("inside-{}.png", lang.code)))?;
                        after.save(dir.join(format!("moved-{}.png", lang.code)))?;
                    }
                    for (index, expected) in [QUERY, "zPos = 1 OR yPos = 2 OR xPos = 0"]
                        .iter()
                        .enumerate()
                    {
                        let draft = view.read(cx).builder.as_ref().unwrap();
                        let area = draft.history.buttons.get()[index];
                        let p = area.center();
                        ensure!(
                            area.size.width >= px(24.)
                                && p.y < draft.scroll.0.borrow().base_handle.bounds().top(),
                            "Button {index} in {}",
                            lang.code
                        );
                        win.dispatch_event(down(p), cx);
                        win.dispatch_event(up(p), cx);
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = view.read(cx);
                        ensure!(!s.busy && !s.error && s.filter.query == QUERY && s.count == 0);
                        ensure!(
                            s.builder.as_ref().unwrap().root.source()? == *expected,
                            "History button {index} in {}",
                            lang.code
                        );
                    }
                    view.update(cx, |s, cx| s.act(Action::Rules(Edit::Cancel), win, cx));
                    Ok(())
                })??;
            }
            // Leave the pointer still below the first visible rows. The list
            // must scroll without another mouse move, even on a high-DPI display.
            let query = format!(
                "xPos = 0 OR ({})",
                (1..=9)
                    .map(|i| format!("zPos = {i}"))
                    .collect::<Vec<_>>()
                    .join(" AND ")
            );
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let view = root.downcast::<Studio>().unwrap();
                view.update(cx, |s, cx| {
                    ui_language::set(0);
                    s.filter.query = query.clone();
                    s.act(Action::Rules(Edit::Open), win, cx);
                });
                win.draw(cx).clear(cx);
                let draft = view.read(cx).builder.as_ref().unwrap();
                let start = at(draft, 1, 18.)?;
                let edge = point(
                    start.x + px(90.),
                    draft.scroll.0.borrow().base_handle.bounds().bottom() - px(4.),
                );
                win.dispatch_event(down(start), cx);
                win.dispatch_event(drag(point(start.x + px(12.), start.y)), cx);
                win.dispatch_event(drag(edge), cx);
                win.draw(cx).clear(cx);
                Ok(())
            })??;
            let start = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let (offset, max) = cx.update_window(handle, |root, win, cx| {
                    win.draw(cx).clear(cx);
                    let view = root.downcast::<Studio>().unwrap();
                    let scroll = &view
                        .read(cx)
                        .builder
                        .as_ref()
                        .unwrap()
                        .scroll
                        .0
                        .borrow()
                        .base_handle;
                    (-scroll.offset().y, scroll.max_offset().y)
                })?;
                if max > px(0.) && offset >= max {
                    break;
                }
                ensure!(
                    start.elapsed().as_secs() < 5,
                    "Scroll stalled at {offset:?} of {max:?}"
                );
            }
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let view = root.downcast::<Studio>().unwrap();
                let draft = view.read(cx).builder.as_ref().unwrap();
                let end = at(draft, draft.rows().len() - 1, 26.)?;
                win.dispatch_event(drag(end), cx);
                win.draw(cx).clear(cx);
                win.dispatch_event(up(end), cx);
                win.draw(cx).clear(cx);
                let s = view.read(cx);
                ensure!(!cx.has_active_drag() && !s.error && !s.busy && s.filter.query == query);
                let draft = s.builder.as_ref().unwrap();
                ensure!(
                    draft.root.source()?.ends_with("(zPos = 9 OR xPos = 0)"),
                    "{}",
                    draft.root.source()?
                );
                ensure!(draft.scroll.is_scrolled_to_end() == Some(true));
                Ok(())
            })??;
            Ok(())
        },
    )
}

/// Measure the same visible rows with a short and a maximum-length text query.
/// Force full view updates, excluding presentation, readback and world loading.
#[cfg(windows)]
#[test]
#[ignore = "requires a Windows GPUI window"]
fn measure_rule_list_redraw() -> Result<()> {
    use std::time::Instant;
    compact_layout::compact_async(None, async |cx, handle, _| {
        let tmp = tempfile::tempdir()?;
        std::fs::create_dir(tmp.path().join("region"))?;
        let world = Arc::new(World::open(tmp.path())?);
        for count in [3, 128] {
            let query = (0..count)
                .map(|i| format!("xPos = {i}"))
                .collect::<Vec<_>>()
                .join(" AND ");
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let view = root.downcast::<Studio>().unwrap();
                view.update(cx, |s, cx| {
                    s.accept_index(world.clone());
                    s.filter.query = query.clone();
                    s.act(Action::Rules(Edit::Open), win, cx);
                });
                win.draw(cx).clear(cx);
                let mut times = Vec::new();
                for frame in 0..104 {
                    let start = Instant::now();
                    win.refresh();
                    win.draw(cx).clear(cx);
                    if frame >= 8 {
                        times.push(start.elapsed().as_nanos());
                    }
                }
                let draft = view.read(cx).builder.as_ref().unwrap();
                anyhow::ensure!(draft.root.source()? == query);
                anyhow::ensure!(draft.rows().len() == 2 * count - 1);
                times.sort_unstable();
                println!(
                    "conditions={count} redraw_ns={} p95_ns={}",
                    (times[47] + times[48]) / 2,
                    times[91]
                );
                view.update(cx, |s, cx| {
                    s.act(Action::Rules(Edit::Select(count - 1)), win, cx);
                    s.act(Action::Edit(Field::RuleValue), win, cx);
                });
                win.draw(cx).clear(cx);
                times.clear();
                for frame in 0..104 {
                    let text = if frame % 2 == 0 { "9" } else { "0" };
                    let start = Instant::now();
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(Some(0..1), text, win, cx);
                    });
                    win.refresh();
                    win.draw(cx).clear(cx);
                    if frame >= 8 {
                        times.push(start.elapsed().as_nanos());
                    }
                    let draft = view.read(cx).builder.as_ref().unwrap();
                    anyhow::ensure!(draft.value() == text);
                    anyhow::ensure!(
                        draft.lines()[count - 1].title.as_ref() == format!("xPos = {text}")
                    );
                }
                let draft = view.read(cx).builder.as_ref().unwrap();
                anyhow::ensure!(draft.root.source()? == query);
                times.sort_unstable();
                println!(
                    "conditions={count} input_ns={} p95_ns={}",
                    (times[47] + times[48]) / 2,
                    times[91]
                );
                view.update(cx, |s, cx| s.act(Action::Rules(Edit::Cancel), win, cx));
                Ok(())
            })??;
        }
        Ok(())
    })
}
