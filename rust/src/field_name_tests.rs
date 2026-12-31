use super::*;
use field_editor::Edit as Change;
use mca_selector::changes::fields::Row;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    command: &str,
) -> (tempfile::TempDir, Entity<Studio>, &'a mut VisualTestContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = Arc::new(World::open(tmp.path()).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        ui_language::set(0);
        s.accept_index(world);
        s.tools_open = true;
        s.tools.fields = command.into();
        s
    });
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Change::Open), win, cx)
    });
    (tmp, view, cx)
}

#[gpui::test]
fn replace_in_place_back_cancel_and_undo(cx: &mut TestAppContext) {
    let value = "sand=stone, minecraft:stone = 'minecraft:dirt' ,glass=air";
    let original = format!(r#"ReplaceBlocks="{value}",LastUpdate=17"#);
    let (_tmp, view, cx) = setup(cx, &original);
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Change::ChooseBlocks), win, cx)
    });
    cx.simulate_input("stone");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        let dest = Target::BlockDestination;
        assert_eq!(s.field_search[dest as usize].focused_id(), Some("dirt"));
        // A late click from the source list must not touch a different row.
        s.act(
            Action::Fields(Change::Name(Target::BlockSource, Some("glass"))),
            win,
            cx,
        );
        s.act(Action::Fields(Change::Select(1)), win, cx);
        assert_eq!(s.changes.as_ref().unwrap().value(), value);
        assert_eq!(
            s.changes.as_ref().unwrap().replacement_source(),
            Some("stone")
        );
    });
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.field_search[Target::BlockSource as usize].focused_id(),
            Some("stone")
        )
    });
    cx.simulate_keystrokes("enter enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.changes.as_ref().unwrap().value(), value);
        s.act(Action::Fields(Change::ChooseBlocks), win, cx);
    });
    cx.simulate_input("minecraft:stone");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("#35:14");
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Change::Biome("desert")), win, cx);
        s.act(Action::Fields(Change::Command), win, cx);
    });
    cx.simulate_keystrokes("enter");
    let expected = value.replace("minecraft:dirt", "minecraft:red_wool");
    view.read_with(cx, |s, _| {
        assert_eq!(s.changes.as_ref().unwrap().value(), &expected)
    });
    cx.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |s, _| {
        assert_eq!(s.changes.as_ref().unwrap().value(), value)
    });
    cx.simulate_keystrokes("ctrl-y");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.changes.as_ref().unwrap().value(), &expected);
        assert_eq!(s.tools.fields, original);
        s.act(Action::Fields(Change::ChooseBlocks), win, cx);
    });
    cx.simulate_input("diamond ore");
    cx.simulate_keystrokes("enter escape escape");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.changes.as_ref().unwrap().value(), &expected);
        s.act(Action::Fields(Change::Use), win, cx);
        assert_eq!(
            s.tools.fields,
            original.replace("minecraft:dirt", "minecraft:red_wool")
        );
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[gpui::test]
fn advanced_targets_open_in_text_without_erasing_other_rules(cx: &mut TestAppContext) {
    let original = r#"ReplaceBlocks="stone=chest;{id:chest,Text:\"雪,=\",Items:[]},minecraft:(red|blue)_wool=air,oak_stairs={Name:oak_stairs,Properties:{half:top}}""#;
    let value = Row::parse(original).unwrap().remove(0).value;
    let (_tmp, view, cx) = setup(cx, original);
    for (source, target) in [
        ("stone", r#"chest;{id:chest,Text:"雪,=",Items:[]}"#),
        ("oak stairs", "{Name:oak_stairs,Properties:{half:top}}"),
    ] {
        view.update_in(cx, |s, win, cx| {
            s.act(Action::Fields(Change::ChooseBlocks), win, cx)
        });
        cx.simulate_input(source);
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert_eq!(s.changes.as_ref().unwrap().value(), &value)
        });
        cx.simulate_input("gold_block");
        view.read_with(cx, |s, _| {
            assert_eq!(
                s.changes.as_ref().unwrap().value(),
                &value.replace(target, "gold_block")
            )
        });
        cx.simulate_keystrokes("escape");
    }
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Change::ChooseBlocks), win, cx)
    });
    cx.simulate_input("red wool");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("green wool");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            s.changes.as_ref().unwrap().value(),
            &format!("{value},red_wool=green_wool")
        );
        s.act(Action::Fields(Change::Cancel), win, cx);
        assert_eq!(s.tools.fields, original);
        assert!(s.writing.is_none());
    });
}

#[gpui::test]
fn structure_choices_respect_aliases_and_custom_case(cx: &mut TestAppContext) {
    let original = r#"DeleteStructureReference="'mod:Tower', Village, minecraft:fortress""#;
    let (_tmp, view, cx) = setup(cx, original);
    view.update_in(cx, |s, win, cx| {
        s.act(
            Action::Fields(Change::ChooseStructure { append: true }),
            win,
            cx,
        )
    });
    cx.simulate_input("village");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            s.changes.as_ref().unwrap().value(),
            "'mod:Tower', Village, minecraft:fortress"
        );
        s.act(
            Action::Fields(Change::ChooseStructure { append: false }),
            win,
            cx,
        );
        assert_eq!(
            s.field_search[Target::ChangeStructure as usize].focused_id(),
            Some("fortress")
        );
    });
    cx.simulate_input("Plains Village");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            s.changes.as_ref().unwrap().value(),
            "'mod:Tower', Village, minecraft:village_plains"
        );
        s.act(
            Action::Fields(Change::ChooseStructure { append: true }),
            win,
            cx,
        );
    });
    cx.simulate_input("fortress");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.tools.fields, original);
        s.act(Action::Fields(Change::Use), win, cx);
        assert_eq!(
            s.tools.fields,
            r#"DeleteStructureReference="'mod:Tower', Village, minecraft:village_plains,fortress""#
        );
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[gpui::test]
fn choosing_new_fields_only_edits_a_disposable_copy_after_apply(cx: &mut TestAppContext) {
    let (tmp, view, cx) = setup(cx, "");
    cx.simulate_input("ReplaceBlocks");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Fields(Change::ChooseBlocks), win, cx)
    });
    cx.simulate_input("stone");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("gold block");
    let bounds = view.read_with(cx, |s, _| {
        s.field_search[Target::BlockDestination as usize]
            .scroll
            .0
            .borrow()
            .base_handle
            .bounds()
    });
    cx.simulate_click(bounds.origin + point(px(43.), px(22.)), Default::default());
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.changes.as_ref().unwrap().value(), "stone=gold_block");
        s.act(Action::Fields(Change::Choose), win, cx);
    });
    cx.simulate_input("DeleteStructureReference");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        s.act(
            Action::Fields(Change::ChooseStructure { append: false }),
            win,
            cx,
        )
    });
    cx.simulate_input("village");
    cx.simulate_keystrokes("enter");
    let command = view.update_in(cx, |s, win, cx| {
        assert!(s.tools.fields.is_empty());
        s.act(Action::Fields(Change::Use), win, cx);
        assert_eq!(
            s.tools.fields,
            r#"ReplaceBlocks="stone=gold_block",DeleteStructureReference=village"#
        );
        assert!(!s.busy && !s.error && s.writing.is_none());
        s.tools.fields.clone()
    });
    verify_change(tmp.path(), &command).unwrap();
}

fn verify_change(root: &std::path::Path, command: &str) -> anyhow::Result<()> {
    use fastnbt::{Value, nbt};
    use mca_selector::{
        operations::{Changes, Edit, apply},
        query::get,
        region::{Reader, Writer, encode},
        selection::{Region, Selection},
    };
    use std::fs;
    let src = root.join("input");
    let dst = root.join("output");
    fs::create_dir_all(src.join("region"))?;
    let path = src.join("region/r.0.0.mca");
    let mut writer = Writer::create(&path)?;
    let mut original = Vec::new();
    for x in [0, 1] {
        let tag = nbt!({"DataVersion":3465,"xPos":x,"yPos":-4,"zPos":0,"Status":"minecraft:full",
            "sections":[{"Y":3i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]},
                "biomes":{"palette":["minecraft:plains"]}}],
            "structures":{"starts":{"Village":{"id":"village"},"minecraft:village_plains":{"id":"village"}},
                "References":{"minecraft:village":[L;0i64],"minecraft:village_plains":[L;1i64]}}});
        original.push(fastnbt::to_bytes(&tag)?);
        writer.push(x as usize, 77, &encode(&original[x as usize])?)?;
    }
    writer.finish()?;
    let before = fs::read(&path)?;
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    apply(
        &World::open(&src)?,
        &selected,
        Edit::Change(&Changes::parse(command, false)?),
        &dst,
    )?;
    assert_eq!(before, fs::read(path)?);
    let mut reader = Reader::open(&dst.join("region"), Region(0, 0))?;
    let mut data = Vec::new();
    reader.decode(1, &mut Vec::new(), &mut data)?;
    assert_eq!(data, original[1]);
    reader.decode(0, &mut Vec::new(), &mut data)?;
    let changed: Value = fastnbt::from_bytes(&data)?;
    let structures = get(&changed, "structures").unwrap();
    for table in ["starts", "References"] {
        let Value::Compound(entries) = get(structures, table).unwrap() else {
            panic!()
        };
        assert_eq!(entries.len(), 1);
        assert!(entries.contains_key("minecraft:village_plains"));
    }
    let Value::List(sections) = get(&changed, "sections").unwrap() else {
        panic!()
    };
    assert_eq!(
        get(&sections[0], "block_states"),
        Some(&nbt!({"palette":[{"Name":"minecraft:gold_block"}]}))
    );
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_field_names_in_every_language() -> anyhow::Result<()> {
    use crate::language::LANGUAGES;
    use anyhow::{Result, ensure};
    compact_layout::compact_async(
        "MCA_SELECTOR_FIELD_NAME_FRAMES",
        async |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("Isles");
            mca_selector::fixture::generate(&folder, 1, false)?;
            let world = Arc::new(World::open(&folder)?);
            let enter = Keystroke::parse("enter").unwrap();
            let original = r#"ReplaceBlocks="stone=dirt",DeleteStructureReference=Village"#;
            let source = "waxed_weathered_copper_golem_statue";
            let expected = format!(
                concat!(
                    r#"ReplaceBlocks="stone=dirt,{}=red_wool","#,
                    r#"DeleteStructureReference="Village,village_plains""#
                ),
                source
            );
            for (locale, lang) in LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    ui_language::set(locale);
                    studio.update(cx, |s, cx| {
                        s.accept_index(world.clone());
                        s.tools_open = true;
                        s.tools.fields = original.to_string();
                        s.act(Action::Fields(Change::Open), win, cx);
                    });
                    for (page, picker) in [
                        ("blocks", None),
                        ("source", Some((Target::BlockSource, source))),
                        ("destination", Some((Target::BlockDestination, "red_wool"))),
                        ("replacement", None),
                        ("structures", None),
                        (
                            "structure",
                            Some((Target::ChangeStructure, "village_plains")),
                        ),
                        ("result", None),
                    ] {
                        studio.update(cx, |s, cx| match page {
                            "source" => {
                                s.act(Action::Fields(Change::ChooseBlocks), win, cx);
                                s.replace_text_in_range(None, source, win, cx);
                            }
                            "destination" => {
                                s.type_key(&enter, win, cx);
                                s.replace_text_in_range(None, "#35:14", win, cx);
                            }
                            "replacement" | "result" => s.type_key(&enter, win, cx),
                            "structures" => s.act(Action::Fields(Change::Select(1)), win, cx),
                            "structure" => {
                                s.act(
                                    Action::Fields(Change::ChooseStructure { append: true }),
                                    win,
                                    cx,
                                );
                                s.replace_text_in_range(None, tr("Plains Village"), win, cx);
                            }
                            _ => {}
                        });
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = studio.read(cx);
                        ensure!(
                            s.tools.fields == original
                                && !s.busy
                                && !s.error
                                && s.writing.is_none(),
                            "{} {page} {}",
                            lang.code,
                            s.status
                        );
                        let draft = s.changes.as_ref().unwrap();
                        if let Some((target, id)) = picker {
                            let results = &s.field_search[target as usize];
                            ensure!(results.focused_id() == Some(id), "{} {page}", lang.code);
                            let bounds = results.scroll.0.borrow().base_handle.bounds();
                            ensure!(
                                bounds.size.height >= px(300.),
                                "{} {page} {:?}",
                                lang.code,
                                bounds.size
                            );
                            if target == Target::BlockDestination {
                                ensure!(draft.replacement_source() == Some(source));
                            }
                        } else {
                            ensure!(
                                draft.editing_value() && draft.scroll.max_offset().x == px(0.),
                                "{} {page}",
                                lang.code
                            );
                        }
                        let frame = win.render_to_image()?;
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{page}-{}.png", lang.code)))?;
                        }
                    }
                    studio.update(cx, |s, cx| s.act(Action::Fields(Change::Use), win, cx));
                    let s = studio.read(cx);
                    ensure!(s.tools.fields == expected, "{} {}", lang.code, s.status);
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
