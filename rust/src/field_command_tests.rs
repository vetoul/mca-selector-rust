//! The combined command is a draft within the row editor. Only Use fields
//! can change the main command. Nothing in this editor writes to the world.
use super::*;

const ORIGINAL: &str = "LastUpdate=100,InhabitedTime=300";

fn check_draft(s: &Studio) -> &Draft {
    assert!(!s.busy && s.writing.is_none() && s.count == 0);
    assert_eq!(s.tools.fields, ORIGINAL);
    s.changes.as_ref().unwrap()
}

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.accept_index(world);
        s.tools_open = true;
        s.tools.fields = ORIGINAL.into();
        s
    });
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Edit::Open), win, cx);
        s.act(Action::Fields(Edit::Select(1)), win, cx);
        s.edit(Field::ChangeValue);
    });
    cx.run_until_parked();
    (tmp, view, cx)
}

#[gpui::test]
fn edit_a_combined_command_without_applying_the_draft(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    cx.simulate_input("500");
    cx.simulate_keystrokes("ctrl-n");
    view.read_with(cx, |s, _| {
        assert_eq!(
            check_draft(s).command().unwrap(),
            "LastUpdate=100,InhabitedTime=500"
        )
    });
    cx.simulate_input("LastUpdate=200,");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("InhabitedTime=600");
    view.read_with(cx, |s, _| {
        assert_eq!(
            check_draft(s).command().unwrap(),
            "LastUpdate=200,\nInhabitedTime=600"
        )
    });
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert!(!s.error && s.editing.is_none(), "{}", s.status);
        let draft = check_draft(s);
        assert_eq!(draft.rows[0].value, "200");
        assert_eq!(draft.value(), "600");
        s.act(Action::Fields(Edit::Use), win, cx);
        assert_eq!(s.tools.fields, "LastUpdate=200,InhabitedTime=600");
        assert!(!s.busy && s.writing.is_none() && s.changes.is_none());
    });
}

#[gpui::test]
fn invalid_token_remains_correctable_with_text_history(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    cx.simulate_input("500");
    cx.simulate_keystrokes("ctrl-n");
    let invalid =
        r#"Custom="region.putString(\"Name\", \"雪, 1\")",InhabitedTime = bad,LastUpdate=20"#;
    cx.simulate_input(invalid);
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        let draft = check_draft(s);
        assert!(s.error && s.editing.as_ref().unwrap().field == Field::DraftCommand);
        assert_eq!(draft.value(), "500");
        assert_eq!(draft.command().unwrap(), invalid);
    });
    // Paste as a single native replacement. Simulated typing sends one
    // event per character and therefore creates two undo steps for "12".
    view.update_in(cx, |s, win, cx| {
        s.replace_text_in_range(None, "12", win, cx)
    });
    cx.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |s, _| {
        assert_eq!(check_draft(s).command().unwrap(), invalid)
    });
    cx.simulate_keystrokes("ctrl-y enter");
    view.read_with(cx, |s, _| {
        let draft = check_draft(s);
        assert!(!s.error && draft.command().is_none(), "{}", s.status);
        assert_eq!(draft.value(), "12");
        assert_eq!(draft.rows[0].value, r#"region.putString("Name", "雪, 1")"#);
        assert_eq!(draft.rows[2].value, "20");
    });
}

#[gpui::test]
fn delimiter_fixes_preserve_the_draft_and_its_undo_history(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    cx.simulate_keystrokes("ctrl-n");
    for (broken, correction, fixed) in [
        ("Biome=\"plains", "\"", "Biome=\"plains\""),
        ("LastUpdate=123]", "", "LastUpdate=123"),
        (
            r#"ReplaceBlocks="stone={Name:\"dirt\"]""#,
            "}",
            r#"ReplaceBlocks="stone={Name:\"dirt\"}""#,
        ),
    ] {
        let prefix = "Custom=\"region.putString(\\\"名前\\\", \\\"🌍, x=y\\\")\",\n";
        let invalid = format!("{prefix}{broken}");
        cx.simulate_keystrokes("ctrl-a");
        view.update_in(cx, |s, win, cx| {
            s.replace_text_in_range(None, &invalid, win, cx)
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(s.error && s.status.starts_with("Field 2"), "{}", s.status);
            assert_eq!(check_draft(s).command().unwrap(), &invalid);
            assert_eq!(check_draft(s).value(), "300");
        });
        view.update_in(cx, |s, win, cx| {
            s.replace_text_in_range(None, correction, win, cx)
        });
        let corrected = format!("{prefix}{fixed}");
        view.read_with(cx, |s, _| {
            assert_eq!(check_draft(s).command().unwrap(), &corrected)
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert_eq!(check_draft(s).command().unwrap(), &invalid)
        });
        cx.simulate_keystrokes("ctrl-y");
        view.read_with(cx, |s, _| {
            assert_eq!(check_draft(s).command().unwrap(), &corrected)
        });
    }
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |s, _| {
        assert!(
            !s.error && check_draft(s).command().is_none(),
            "{}",
            s.status
        );
        assert_eq!(check_draft(s).rows[1].value, r#"stone={Name:"dirt"}"#);
    });
}

#[gpui::test]
fn correct_delimiters_in_the_main_input_and_decoded_row(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    let raw = r#"Timestamp=42,ReplaceBlocks="stone={Name:\"dirt\"]"#;
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Edit::Cancel), win, cx);
        s.tools.fields = raw.into();
        s.act(Action::Fields(Edit::Open), win, cx);
        assert!(s.error && s.changes.is_none() && !s.busy);
        assert!(s.editing.as_ref().unwrap().field == Field::Changes);
        assert_eq!(s.tools.fields, raw);
    });
    cx.simulate_input("\"");
    view.update_in(cx, |s, win, cx| {
        let closed = format!("{raw}\"");
        assert_eq!(s.tools.fields, closed);
        s.act(Action::Fields(Edit::Open), win, cx);
        s.act(Action::Fields(Edit::Use), win, cx);
        assert!(s.error && s.editing.as_ref().unwrap().field == Field::ChangeValue);
        assert_eq!(s.tools.fields, closed);
        assert_eq!(
            s.changes.as_ref().unwrap().value(),
            r#"stone={Name:"dirt"]"#
        );
    });
    cx.simulate_input("}");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            s.changes.as_ref().unwrap().value(),
            r#"stone={Name:"dirt"}"#
        );
        s.act(Action::Fields(Edit::Use), win, cx);
        assert!(!s.error && s.changes.is_none() && !s.busy, "{}", s.status);
        assert_eq!(
            s.tools.fields,
            r#"Timestamp=42,ReplaceBlocks="stone={Name:\"dirt\"}""#
        );
        assert!(s.writing.is_none());
    });
}

#[gpui::test]
fn late_clicks_and_escape_never_apply_old_rows(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = setup(cx);
    cx.simulate_input("501");
    cx.simulate_keystrokes("ctrl-n");
    cx.simulate_input("Script: return true");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert!(s.error);
        for action in [
            Action::Fields(Edit::Use),
            Action::Fields(Edit::Remove),
            Action::Fields(Edit::Select(0)),
            Action::Edit(Field::ChangeValue),
        ] {
            s.act(action, win, cx);
            let draft = check_draft(s);
            assert_eq!(draft.command().unwrap(), "Script: return true");
            assert_eq!(draft.value(), "501");
            assert!(
                s.editing
                    .as_ref()
                    .is_some_and(|e| e.field == Field::DraftCommand)
            );
        }
    });
    cx.simulate_keystrokes("escape");
    view.update_in(cx, |s, win, cx| {
        assert!(check_draft(s).editing_value());
        assert_eq!(check_draft(s).value(), "501");
        s.act(Action::Edit(Field::DraftCommand), win, cx);
        s.act(Action::Fields(Edit::Update), win, cx);
        assert!(s.editing.is_none());
        assert_eq!(check_draft(s).value(), "501");
    });
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        assert!(s.changes.is_none());
        assert_eq!(s.tools.fields, ORIGINAL);
    });
}

#[test]
fn incomplete_rows_and_repeated_fields_keep_their_places() -> anyhow::Result<()> {
    let mut draft = Draft::open("LastUpdate=1,LastUpdate=")?;
    draft.edit(Edit::Select(1))?;
    draft.page = Page::Command(Row::editor_source(&draft.rows)?);
    assert!(draft.update_rows(false).is_err());
    assert_eq!(draft.value(), "");
    *draft.command_mut().unwrap() = "Status=full,LastUpdate=3,LastUpdate=4".into();
    draft.update_rows(false)?;
    assert_eq!(draft.selected, 2);
    assert_eq!(draft.value(), "4");
    draft.page = Page::Command("InhabitedTime=0".into());
    draft.update_rows(false)?;
    assert_eq!(draft.selected, 0);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for draft command frame readback"]
fn compact_field_commands_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    fn click(view: &Entity<Studio>, index: usize, win: &mut Window, cx: &mut App) -> Result<()> {
        draft_text::click_button(
            check_draft(view.read(cx)).command_buttons.clone(),
            index,
            win,
            cx,
        )
    }
    compact_layout::compact_async(
        "MCA_SELECTOR_FIELD_COMMAND_FRAMES",
        async move |cx, handle, output| {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("Isles");
            mca_selector::fixture::generate(&path, 1, false)?;
            let world = Arc::new(World::open(&path)?);
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let view = root.downcast::<Studio>().unwrap();
                    view.update(cx, |s, cx| {
                        ui_language::set(locale);
                        s.accept_index(world.clone());
                        s.tools_open = true;
                        s.tools.fields = ORIGINAL.into();
                        s.act(Action::Fields(Edit::Open), win, cx);
                    });
                    click(&view, 0, win, cx)?;
                    ensure!(check_draft(view.read(cx)).command().unwrap() == ORIGINAL);
                    let command = win.render_to_image()?;
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(
                            None,
                            "LastUpdate=200,\nInhabitedTime=oops",
                            win,
                            cx,
                        )
                    });
                    click(&view, 1, win, cx)?;
                    ensure!(view.read(cx).error && check_draft(view.read(cx)).value() == "100");
                    let error = win.render_to_image()?;
                    view.update(cx, |s, cx| s.replace_text_in_range(None, "600", win, cx));
                    click(&view, 1, win, cx)?;
                    let s = view.read(cx);
                    let draft = check_draft(s);
                    ensure!(
                        !s.error
                            && draft.editing_value()
                            && draft.value() == "200"
                            && draft.rows[1].value == "600",
                        "{} {}",
                        lang.code,
                        s.status
                    );
                    let fields = win.render_to_image()?;
                    if let Some(dir) = &output {
                        for (label, img) in
                            [("command", command), ("error", error), ("fields", fields)]
                        {
                            img.save(dir.join(format!("{label}-{}.png", lang.code)))?;
                        }
                    }
                    click(&view, 0, win, cx)?;
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(
                            None,
                            "LastUpdate=200,\nReplaceBlocks=\"stone={Name:'dirt']\"",
                            win,
                            cx,
                        )
                    });
                    click(&view, 1, win, cx)?;
                    let s = view.read(cx);
                    ensure!(s.error && check_draft(s).rows[1].value == "600");
                    let hint = tr("Replace {found} with {expected}")
                        .replace("{found}", "]")
                        .replace("{expected}", "}");
                    ensure!(
                        s.status.lines().next().unwrap().ends_with(&hint),
                        "{}",
                        s.status
                    );
                    let delimiter = win.render_to_image()?;
                    if let Some(dir) = &output {
                        delimiter.save(dir.join(format!("delimiter-{}.png", lang.code)))?;
                    }
                    view.update(cx, |s, cx| s.replace_text_in_range(None, "}", win, cx));
                    click(&view, 1, win, cx)?;
                    ensure!(!view.read(cx).error);
                    ensure!(check_draft(view.read(cx)).rows[1].value == "stone={Name:'dirt'}");
                    click(&view, 0, win, cx)?;
                    view.update(cx, |s, cx| {
                        s.replace_text_in_range(None, "DeleteEntities=1", win, cx)
                    });
                    click(&view, 0, win, cx)?;
                    let draft = check_draft(view.read(cx));
                    ensure!(draft.command().is_none() && draft.value() == "200");
                    view.update(cx, |s, cx| s.act(Action::Fields(Edit::Cancel), win, cx));
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
