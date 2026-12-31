use super::*;
use crate::language::LANGUAGES;
use mca_selector::query::Query;
use rule_builder::{Edit as Filter, Pick};

#[test]
fn every_suggestion_is_unique_and_accepted_by_its_filter() -> anyhow::Result<()> {
    for (field, minimum) in [
        ("Palette", 1300),
        ("Entities", 150),
        ("Structures", 30),
        ("StructureStarts", 30),
    ] {
        let target = Target::names(field).unwrap();
        let mut seen = HashSet::new();
        for hit in target.hits("") {
            assert!(seen.insert(hit.id), "{field} {}", hit.id);
            assert_eq!(label_lines(hit.label).collect::<String>(), hit.label);
            assert!(
                label_lines(hit.label).count() + usize::from(hit.detail(target).is_some()) <= 2
            );
            let qualified = format!("minecraft:{}", hit.id);
            for name in [hit.id, qualified.as_str()] {
                let results = target.hits(name);
                assert_eq!(results[0].id, hit.id, "{field} {name}");
                Query::parse(&format!(r#"{field} contains "{name}""#))?;
            }
        }
        assert!(seen.len() >= minimum, "{field} {}", seen.len());
    }
    for field in ["Status", "#Entities", "Custom", "xPos"] {
        assert!(Target::names(field).is_none());
    }
    Ok(())
}

#[test]
fn searches_preserve_distinct_structures_and_legacy_block_variants() {
    let blocks = Target::FilterBlock;
    for (input, id) in [
        ("#35:14", "red_wool"),
        ("35:0", "white_wool"),
        ("56", "diamond_ore"),
        (" MINECRAFT:Grass Block ", "grass_block"),
    ] {
        let hit = blocks.hits(input)[0];
        assert_eq!(hit.id, id);
        assert!(hit.detail(blocks).is_some());
    }
    for input in ["#4096", "#35:16", "35:255", "minecraft:35", "#35:", "-1"] {
        assert!(blocks.hits(input).is_empty(), "{input}");
    }
    let wool = blocks.hits("#35");
    assert!(wool.iter().any(|hit| hit.id == "red_wool"));
    assert!(wool.iter().any(|hit| hit.id == "white_wool"));
    assert!(Target::FilterEntity.hits("#35").is_empty());
    let structures = Target::FilterStructure;
    for (locale, lang) in LANGUAGES.iter().enumerate() {
        ui_language::set(locale);
        for hit in structures.hits("") {
            assert!(
                structures.hits(hit.label).iter().any(|h| h.id == hit.id),
                "{} {}",
                lang.code,
                hit.label
            );
        }
        assert_eq!(
            structures.hits(tr("Plains Village"))[0].id,
            "village_plains",
            "{}",
            lang.code
        );
        assert_eq!(structures.hits("Village")[0].id, "village");
        assert_eq!(structures.hits("MINECRAFT:end_city")[0].id, "end_city");
    }
    ui_language::set(0);
    assert_eq!(structures.existing("'VILLAGE'"), Some("VILLAGE"));
    assert_eq!(structures.existing("Village"), Some("village"));
    assert_eq!(blocks.existing("'stone'"), None);
    assert_eq!(blocks.existing("'minecraft:stone'"), Some("stone"));
}

#[gpui::test]
fn pick_names_with_keyboard_and_mouse_and_apply_to_generated_chunks(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Isles");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(world.clone());
        // Keep the single map tile pending. GPUI's test scheduler cannot
        // receive a render completion from a real Rayon worker.
        studio.pending.insert((studio.epoch, Region(0, 0)));
        studio
    });
    let original = r#"Palette !contains "'mod:ore', minecraft:stone""#;
    let block = Target::FilterBlock;
    view.update_in(cx, |s, win, cx| {
        ui_language::set(0);
        s.filter.query = original.into();
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::Name)), win, cx);
        assert_eq!(s.field_search[block as usize].focused_id(), Some("stone"));
    });
    cx.simulate_keystrokes("pagedown");
    view.read_with(cx, |s, _| {
        let search = &s.field_search[block as usize];
        let pos = search.entries.iter().position(Entry::active).unwrap();
        assert!(search.focus > pos + 1);
    });
    cx.simulate_keystrokes("pageup enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(
            s.builder.as_ref().unwrap().value(),
            "'mod:ore', minecraft:stone"
        );
        s.act(Action::Rules(Filter::Pick(Pick::Name)), win, cx);
    });
    cx.simulate_input("#35:14");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        let replaced = "'mod:ore', minecraft:red_wool";
        assert_eq!(s.builder.as_ref().unwrap().value(), replaced);
        s.act(Action::Rules(Filter::Undo), win, cx);
        assert_eq!(
            s.builder.as_ref().unwrap().value(),
            "'mod:ore', minecraft:stone"
        );
        s.act(Action::Rules(Filter::Redo), win, cx);
        assert_eq!(s.builder.as_ref().unwrap().value(), replaced);
        for name in ["red_wool", "diamond_ore"] {
            s.act(Action::Rules(Filter::Pick(Pick::AddName)), win, cx);
            s.act(Action::Rules(Filter::Name(block, name)), win, cx);
        }
        assert_eq!(s.filter.query, original);
        s.act(Action::Rules(Filter::Use), win, cx);
        assert_eq!(
            s.filter.query,
            r#"Palette !contains "'mod:ore', minecraft:red_wool,diamond_ore""#
        );
        s.filter.query = "Palette contains stone".into();
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::Name)), win, cx);
    });
    cx.simulate_input("grass block");
    let bounds = view.read_with(cx, |s, _| {
        s.field_search[block as usize]
            .scroll
            .0
            .borrow()
            .base_handle
            .bounds()
    });
    cx.simulate_click(bounds.origin + point(px(45.), px(24.)), Default::default());
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Filter::Use), win, cx);
        let selected = Query::parse(&s.filter.query)
            .unwrap()
            .select(&world, None)
            .unwrap();
        for z in 0..32 {
            for x in 0..32 {
                assert_eq!(selected.contains(x, z), (x + z) % 4 != 0, "chunk {x},{z}");
            }
        }
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[gpui::test]
fn preserve_unknown_literals_and_reject_cross_catalog_clicks(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = World::open(tmp.path()).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(Arc::new(world));
        studio
    });
    for (field, current, query, id) in [
        ("Entities", "'pig'", "zombie villager", "zombie_villager"),
        ("Structures", "'VILLAGE'", "village", "village"),
        (
            "StructureStarts",
            "'mod:keep'",
            "plains village",
            "village_plains",
        ),
    ] {
        let original = format!(r#"{field} !intersects "{current}""#);
        let target = Target::names(field).unwrap();
        view.update_in(cx, |s, win, cx| {
            ui_language::set(0);
            s.filter.query = original.clone();
            s.act(Action::Rules(Filter::Open), win, cx);
            s.act(Action::Rules(Filter::Pick(Pick::Name)), win, cx);
            assert!(matches!(
                s.field_search[target as usize].entries.first(),
                Some(Entry::Current(_))
            ));
        });
        cx.simulate_input("nothing found xyz");
        cx.simulate_keystrokes("enter escape enter");
        view.update_in(cx, |s, win, cx| {
            assert_eq!(s.builder.as_ref().unwrap().value(), current);
            s.act(Action::Rules(Filter::Pick(Pick::AddName)), win, cx);
            s.act(
                Action::Rules(Filter::Name(Target::FilterBlock, "sand")),
                win,
                cx,
            );
            assert_eq!(s.builder.as_ref().unwrap().value(), current);
        });
        cx.simulate_input(query);
        cx.simulate_keystrokes("enter");
        view.update_in(cx, |s, win, cx| {
            assert_eq!(s.filter.query, original);
            s.act(Action::Rules(Filter::Use), win, cx);
            assert_eq!(
                s.filter.query,
                format!(r#"{field} !intersects "{current},{id}""#)
            );
            assert!(!s.busy && !s.error && s.writing.is_none());
        });
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_name_picker_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    compact_layout::compact_async("MCA_SELECTOR_NAME_FRAMES", async |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        let enter = Keystroke::parse("enter").unwrap();
        for (locale, lang) in LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                ui_language::set(locale);
                studio.update(cx, |s, _| s.accept_index(world.clone()));
                for (field, original, term, expected) in [
                    ("Palette", "stone", "#35:14", "red_wool"),
                    ("Entities", "pig", "zombie villager", "zombie_villager"),
                    (
                        "Structures",
                        "Village",
                        tr("Plains Village"),
                        "village_plains",
                    ),
                    ("StructureStarts", "village_plains", "village", "village"),
                ] {
                    let target = Target::names(field).unwrap();
                    let query = format!("{field} contains {original}");
                    studio.update(cx, |s, cx| {
                        s.filter.query = query.clone();
                        s.act(Action::Rules(Filter::Open), win, cx);
                    });
                    for page in ["rule", "list", "match"] {
                        studio.update(cx, |s, cx| match page {
                            "list" => s.act(Action::Rules(Filter::Pick(Pick::Name)), win, cx),
                            "match" => s.replace_text_in_range(None, term, win, cx),
                            _ => {}
                        });
                        win.draw(cx).clear(cx);
                        win.draw(cx).clear(cx);
                        let s = studio.read(cx);
                        ensure!(
                            !s.busy && !s.error && s.writing.is_none() && s.filter.query == query,
                            "{} {field} {page}: {}",
                            lang.code,
                            s.status
                        );
                        if page != "rule" {
                            let results = &s.field_search[target as usize];
                            let size = results.scroll.0.borrow().base_handle.bounds().size;
                            ensure!(size.height >= px(340.), "{} {field} {size:?}", lang.code);
                            let id = if page == "list" {
                                target.existing(original)
                            } else {
                                Some(expected)
                            };
                            ensure!(results.focused_id() == id, "{} {field} {page}", lang.code);
                            if page == "list" && (locale == 0 || field == "Structures") {
                                tests::check_labels(win, target, size.width, lang.code)?;
                            }
                        }
                        let frame = win.render_to_image()?;
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{field}-{page}-{}.png", lang.code)))?;
                        }
                    }
                    studio.update(cx, |s, cx| {
                        s.type_key(&enter, win, cx);
                        s.act(Action::Rules(Filter::Use), win, cx);
                    });
                    ensure!(
                        studio.read(cx).filter.query == format!(r#"{field} contains "{expected}""#)
                    );
                }
                Ok(())
            })??;
        }
        Ok(())
    })
}
