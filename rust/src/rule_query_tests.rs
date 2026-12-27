use super::super::tests::{QUERY, setup};
use super::*;
use mca_selector::{fixture, query::Query};

fn draft(s: &Studio) -> &Builder {
    assert!(!s.busy && s.count == 0 && s.scan.is_none());
    assert_eq!(s.filter.query, QUERY);
    s.builder.as_ref().expect("Ctrl+F discarded the rules")
}

#[gpui::test]
fn switching_to_query_keeps_the_unapplied_rules(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    view.update_in(cx, |s, win, cx| s.act(Action::Rules(Edit::Switch), win, cx));
    cx.simulate_keystrokes("ctrl-f");
    view.read_with(cx, |s, _| {
        let b = draft(s);
        assert_eq!(
            b.query.as_deref(),
            Some("xPos = 0\nOR (zPos = 1\nOR yPos = 2)")
        );
        assert!(
            s.editing
                .as_ref()
                .is_some_and(|e| e.field == Field::RuleQuery)
        );
    });
    cx.simulate_input("!(xPos = 0");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("OR zPos = 1");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        assert!(s.error);
        assert_eq!(draft(s).query.as_deref(), Some("!(xPos = 0\nOR zPos = 1"));
        assert_eq!(
            draft(s).root.source().unwrap(),
            "xPos = 0 OR (zPos = 1 OR yPos = 2)"
        );
    });
    // Retry at the same caret. Text undo must not consume the visual edit.
    cx.simulate_keystrokes("ctrl-z ctrl-y");
    cx.simulate_input(")");
    cx.simulate_keystrokes("enter");
    let changed = "!(xPos = 0 OR zPos = 1)";
    let switched = "xPos = 0 OR (zPos = 1 OR yPos = 2)";
    for (keys, expected) in [
        ("", changed),
        ("ctrl-z", switched),
        ("ctrl-z", QUERY),
        ("ctrl-y", switched),
        ("ctrl-y", changed),
    ] {
        if !keys.is_empty() {
            cx.simulate_keystrokes(keys);
        }
        view.read_with(cx, |s, _| {
            assert!(!s.error && s.editing.is_none(), "{}", s.status);
            assert!(draft(s).query.is_none());
            assert_eq!(draft(s).root.source().unwrap(), expected);
        });
    }
    let path = _tmp.path().join("Isles");
    fixture::generate(&path, 1, false).unwrap();
    let world = World::open(&path).unwrap();
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Edit::Use), win, cx);
        assert!(!s.busy && s.count == 0 && s.builder.is_none());
        assert_eq!(s.filter.query, changed);
        let evaluate = |text: &str| Query::parse(text).unwrap().run(&world, None).unwrap();
        assert_eq!(
            evaluate(&s.filter.query),
            evaluate("xPos != 0 AND zPos != 1")
        );
    });
}

#[gpui::test]
fn escape_and_equivalent_text_keep_focus_and_redo(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Edit::Select(3)), win, cx)
    });
    cx.simulate_keystrokes("enter");
    cx.simulate_input("27");
    cx.simulate_keystrokes("ctrl-f");
    view.read_with(cx, |s, _| {
        assert!(draft(s).query.as_ref().unwrap().contains("zPos = 27"))
    });
    cx.simulate_input("xPos = 5");
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| assert_eq!(draft(s).value(), "27"));
    cx.simulate_keystrokes("ctrl-z ctrl-f");
    cx.simulate_input("xpos=0 and (zpos=1 or ypos=2)");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        let b = draft(s);
        assert_eq!(b.value(), "1");
        assert!(!b.available(false) && b.available(true));
    });
    cx.simulate_keystrokes("ctrl-y");
    view.read_with(cx, |s, _| assert_eq!(draft(s).value(), "27"));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        assert_eq!(s.filter.query, QUERY);
        assert!(s.builder.is_none() && !s.busy);
    });
}

#[gpui::test]
fn query_is_syntax_only_and_does_not_apply_stale_actions(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(QUERY, cx);
    cx.simulate_keystrokes("ctrl-f");
    for text in ["Script: return true", "xPos = 2 AND", "unknown = 5"] {
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(
                s.error
                    && s.editing
                        .as_ref()
                        .is_some_and(|e| e.field == Field::RuleQuery)
            );
            assert_eq!(draft(s).query.as_deref(), Some(text));
            assert!(!draft(s).available(false));
        });
    }
    let source = r#"Selection = "missing 雪 AND α.csv""#;
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(source);
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Edit(Field::RuleValue), win, cx);
        assert!(s.editing.is_none());
        for edit in [
            Edit::Use,
            Edit::Run,
            Edit::Open,
            Edit::Select(1),
            Edit::Undo,
        ] {
            s.act(Action::Rules(edit), win, cx);
            assert_eq!(draft(s).query.as_deref(), Some(source));
        }
    });
    cx.simulate_keystrokes("ctrl-f enter");
    view.read_with(cx, |s, _| {
        assert!(!s.error && draft(s).query.is_none());
        assert_eq!(draft(s).root.source().unwrap(), source);
    });
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Edit(Field::RuleQuery), win, cx);
        assert!(s.editing.is_none());
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for draft query frame readback"]
fn compact_rule_queries_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};

    fn click(view: &Entity<Studio>, button: usize, win: &mut Window, cx: &mut App) -> Result<()> {
        win.draw(cx).clear(cx);
        let bounds = draft(view.read(cx)).query_buttons.get()[button];
        ensure!(
            bounds.size.width >= px(32.)
                && bounds.size.height >= px(26.)
                && bounds.left() >= px(0.)
                && bounds.right() <= px(panel_width())
                && bounds.top() >= px(0.)
                && bounds.bottom() <= win.viewport_size().height,
            "{bounds:?}"
        );
        let position = bounds.center();
        win.dispatch_event(
            MouseDownEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        win.dispatch_event(
            MouseUpEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
        Ok(())
    }

    compact_layout::compact_async(
        "MCA_SELECTOR_RULE_QUERY_FRAMES",
        async move |cx, handle, output| {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("Isles");
            fixture::generate(&path, 1, false)?;
            let world = Arc::new(World::open(&path)?);
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let view = root.downcast::<Studio>().unwrap();
                    view.update(cx, |s, cx| {
                        ui_language::set(locale);
                        s.accept_index(world.clone());
                        s.filter.query = QUERY.into();
                        s.act(Action::Rules(Edit::Open), win, cx);
                    });
                    click(&view, 0, win, cx)?;
                    ensure!(
                        draft(view.read(cx)).query.as_deref()
                            == Some("xPos = 0\nAND (zPos = 1\nOR yPos = 2)")
                    );
                    let editor = win.render_to_image()?;
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(None, "xPos >= 3\nAND !(zPos = 0", win, cx)
                    });
                    click(&view, 1, win, cx)?;
                    ensure!(view.read(cx).error && draft(view.read(cx)).root.source()? == QUERY);
                    view.update(cx, |s, cx| s.replace_text_in_range(None, ")", win, cx));
                    click(&view, 1, win, cx)?;
                    let expected = "xPos >= 3 AND !(zPos = 0)";
                    let s = view.read(cx);
                    ensure!(
                        !s.error && draft(s).query.is_none() && draft(s).root.source()? == expected,
                        "{} {}",
                        lang.code,
                        s.status
                    );
                    let rules = win.render_to_image()?;
                    if let Some(dir) = &output {
                        editor.save(dir.join(format!("query-{}.png", lang.code)))?;
                        rules.save(dir.join(format!("rules-{}.png", lang.code)))?;
                    }
                    click(&view, 0, win, cx)?;
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(None, "xPos = 6", win, cx)
                    });
                    click(&view, 0, win, cx)?;
                    let b = draft(view.read(cx));
                    ensure!(b.query.is_none() && b.root.source()? == expected);
                    let long = "000000000000000000000000000000007";
                    view.update(cx, |s, cx| {
                        s.act(Action::Rules(Edit::Select(1)), win, cx);
                        s.act(Action::Edit(Field::RuleValue), win, cx);
                        s.replace_text_in_range(None, long, win, cx);
                    });
                    win.draw(cx).clear(cx);
                    let value = win.render_to_image()?;
                    if let Some(dir) = &output {
                        value.save(dir.join(format!("value-{}.png", lang.code)))?;
                    }
                    click(&view, 0, win, cx)?;
                    let b = draft(view.read(cx));
                    ensure!(b.query.as_ref().is_some_and(|q| q.contains(long)));
                    click(&view, 0, win, cx)?;
                    ensure!(draft(view.read(cx)).value() == long);
                    view.update(cx, |s, cx| s.act(Action::Rules(Edit::Cancel), win, cx));
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
