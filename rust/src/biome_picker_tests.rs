use super::*;
use crate::language::LANGUAGES;
use field_editor::Edit as Change;
use rule_builder::{Edit as Filter, Pick};

#[test]
fn all_biome_results_round_trip_as_names() -> anyhow::Result<()> {
    use mca_selector::{changes::Changes, query::Query};
    let names = Target::FilterBiome.hits("");
    assert!(names.len() > 150);
    let mut distinct = HashSet::new();
    for hit in &names {
        assert!(distinct.insert(hit.id));
        let input = format!("MINECRAFT:{}", hit.id.replace('_', " ").to_uppercase());
        let result = Target::ChangeBiome.hits(&input)[0];
        assert_eq!(result.index, hit.index);
        assert_eq!(result.id, hit.id);
        Query::parse(&format!("Biome contains {}", hit.id))?;
        Changes::parse(&format!("Biome={}", hit.id), false)?;
    }
    let three = Target::FilterBiome.hits("#3");
    assert_eq!(three[0].id, "windswept_hills");
    for old in ["mountains", "extreme_hills"] {
        let hit = *three.iter().find(|hit| hit.id == old).unwrap();
        assert!(biomes::detail(hit).ends_with("→ windswept_hills"));
    }
    assert!(Target::ChangeBiome.hits("-1").is_empty());
    assert!(Target::ChangeBiome.hits("minecraft:3").is_empty());
    assert_eq!(Target::ChangeBiome.hits("ice-caves")[0].id, "ice_caves");
    assert_eq!(Target::FilterBiome.hits("forest")[0].id, "forest");
    assert_eq!(
        biomes::detail(Target::ChangeBiome.hits("cherry grove")[0]),
        "DataVersion ≥ 3442"
    );
    Ok(())
}

#[gpui::test]
fn biome_search_preserves_drafts_lists_and_undo(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = World::open(tmp.path()).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(Arc::new(world));
        studio
    });
    let original = r#"Biome !contains "'mod:valley', minecraft:plains""#;
    view.update_in(cx, |s, win, cx| {
        ui_language::set(0);
        s.filter.query = original.into();
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::Biome)), win, cx);
        let search = &s.field_search[Target::FilterBiome as usize];
        assert_eq!(search.hits[search.focus].id, "plains");
    });
    cx.simulate_input("missing biome");
    cx.simulate_keystrokes("down enter escape escape");
    view.update_in(cx, |s, win, cx| {
        assert!(s.editing.is_none());
        assert_eq!(
            s.builder.as_ref().unwrap().value(),
            "'mod:valley', minecraft:plains"
        );
        s.act(Action::Rules(Filter::Pick(Pick::Biome)), win, cx);
    });
    cx.simulate_input("3");
    cx.simulate_keystrokes("down up enter");
    view.update_in(cx, |s, win, cx| {
        let value = "'mod:valley', minecraft:windswept_hills";
        assert_eq!(s.builder.as_ref().unwrap().value(), value);
        s.act(Action::Rules(Filter::Undo), win, cx);
        assert_eq!(
            s.builder.as_ref().unwrap().value(),
            "'mod:valley', minecraft:plains"
        );
        s.act(Action::Rules(Filter::Redo), win, cx);
        assert_eq!(s.builder.as_ref().unwrap().value(), value);
        s.act(Action::Rules(Filter::Pick(Pick::AddBiome)), win, cx);
    });
    cx.simulate_input("cherry grove");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.filter.query, original);
        s.act(Action::Rules(Filter::Pick(Pick::AddBiome)), win, cx);
        s.act(Action::Rules(Filter::Biome("windswept_hills")), win, cx);
        s.act(Action::Rules(Filter::Use), win, cx);
        assert_eq!(
            s.filter.query,
            r#"Biome !contains "'mod:valley', minecraft:windswept_hills,cherry_grove""#
        );
        s.act(Action::Tools, win, cx);
        s.tools.fields = "LastUpdate=7,Biome=plains".into();
        s.act(Action::Fields(Change::Open), win, cx);
        s.act(Action::Fields(Change::Select(1)), win, cx);
        s.act(Action::Fields(Change::ChooseBiome), win, cx);
    });
    cx.simulate_input("bad name");
    cx.simulate_keystrokes("escape escape");
    view.update_in(cx, |s, win, cx| {
        let draft = s.changes.as_ref().unwrap();
        assert!(draft.editing_value() && draft.value() == "plains");
        s.act(Action::Fields(Change::ChooseBiome), win, cx);
    });
    cx.simulate_input("minecraft:cherry-grove");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.tools.fields, "LastUpdate=7,Biome=plains");
        assert_eq!(s.changes.as_ref().unwrap().value(), "cherry_grove");
        // A second click from the previous picker must not replace another field.
        s.act(Action::Fields(Change::Select(0)), win, cx);
        s.act(Action::Fields(Change::Biome("desert")), win, cx);
        s.act(Action::Fields(Change::Use), win, cx);
        assert_eq!(s.tools.fields, "LastUpdate=7,Biome=cherry_grove");
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_biome_picker_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    compact_layout::compact_async("MCA_SELECTOR_BIOME_FRAMES", async |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        let enter = Keystroke::parse("enter").unwrap();
        for (locale, lang) in LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                let original = r#"Biome contains "plains,forest""#;
                studio.update(cx, |s, cx| {
                    ui_language::set(locale);
                    s.accept_index(world.clone());
                    if s.tools_open {
                        s.act(Action::Tools, win, cx);
                    }
                    s.filter.query = original.into();
                    s.act(Action::Rules(Filter::Open), win, cx);
                });
                for page in ["rule", "ids", "names", "change"] {
                    studio.update(cx, |s, cx| match page {
                        "ids" => {
                            s.act(Action::Rules(Filter::Pick(Pick::AddBiome)), win, cx);
                            s.replace_text_in_range(None, "3", win, cx);
                        }
                        "names" => {
                            s.type_key(&enter, win, cx);
                            s.act(Action::Rules(Filter::Use), win, cx);
                            s.act(Action::Tools, win, cx);
                            s.tools.fields = "Biome=plains".into();
                            s.act(Action::Fields(Change::Open), win, cx);
                            s.act(Action::Fields(Change::ChooseBiome), win, cx);
                            s.replace_text_in_range(None, "grove", win, cx);
                        }
                        "change" => s.type_key(&enter, win, cx),
                        _ => {}
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    ensure!(
                        !s.busy && !s.error && s.writing.is_none(),
                        "{} {page}: {}",
                        lang.code,
                        s.status
                    );
                    if matches!(page, "rule" | "ids") {
                        ensure!(s.filter.query == original && s.builder.is_some());
                    } else {
                        ensure!(
                            s.filter.query == r#"Biome contains "plains,forest,windswept_hills""#
                        );
                        ensure!(s.tools.fields == "Biome=plains");
                    }
                    if matches!(page, "ids" | "names") {
                        let (target, expected) = if page == "ids" {
                            (Target::FilterBiome, "windswept_hills")
                        } else {
                            (Target::ChangeBiome, "grove")
                        };
                        let results = &s.field_search[target as usize];
                        ensure!(results.hits[results.focus].id == expected);
                        let size = results.scroll.0.borrow().base_handle.bounds().size;
                        ensure!(size.height >= px(340.));
                        if page == "ids" {
                            for hit in target.hits("") {
                                let mut title = font("Segoe UI");
                                title.weight = FontWeight::MEDIUM;
                                for (text, face, em) in [
                                    (hit.label, title, hit.label_size()),
                                    (
                                        biomes::detail(hit),
                                        font("Consolas"),
                                        hit.detail_size(target),
                                    ),
                                ] {
                                    let run = gpui::TextRun {
                                        len: text.len(),
                                        font: face,
                                        color: rgb(FG).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    };
                                    let width = win
                                        .text_system()
                                        .shape_line(text.into(), em, &[run], None)
                                        .width;
                                    ensure!(
                                        width <= size.width - px(36.),
                                        "Clipped {} biome label {text} ({width:?} in {:?})",
                                        lang.code,
                                        size.width
                                    );
                                }
                            }
                        }
                    }
                    let frame = win.render_to_image()?;
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{page}-{}.png", lang.code)))?;
                    }
                }
                studio.update(cx, |s, cx| s.act(Action::Fields(Change::Use), win, cx));
                ensure!(studio.read(cx).tools.fields == "Biome=grove");
                Ok(())
            })??;
        }
        Ok(())
    })
}
