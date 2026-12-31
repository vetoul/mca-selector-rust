use super::*;
use crate::language::LANGUAGES;
use field_editor::Edit as Change;
use rule_builder::{Edit as Filter, Pick};

#[test]
fn each_localized_title_and_id_selects_its_original_field() {
    let catalog = include_str!("../data/native.tsv");
    let keys: HashSet<_> = catalog
        .lines()
        .filter_map(|line| line.split_once('\t').map(|r| r.0))
        .collect();
    for (locale, lang) in LANGUAGES.iter().enumerate() {
        ui_language::set(locale);
        for (target, size) in [
            (Target::Change, CHANGES.len()),
            (Target::Filter, FILTERS.len()),
        ] {
            let all = target.hits("");
            assert_eq!(all.len(), size);
            for (index, hit) in all.iter().enumerate() {
                assert_eq!(hit.index, index);
                if locale == 0 {
                    assert!(
                        keys.contains(hit.label),
                        "Missing field label for {}",
                        hit.id
                    );
                }
                for query in [hit.id, hit.label] {
                    let result = target.hits(query);
                    assert_eq!(result[0].index, index, "{} {query}", lang.code);
                    assert_eq!(result[0].id, hit.id);
                }
            }
        }
    }
    ui_language::set(0);
    assert_eq!(Target::Filter.hits(" #ENTITIES ")[0].id, "#Entities");
    assert_eq!(
        Target::Change.hits("fix_height-maps")[0].id,
        "FixHeightmaps"
    );
    assert_eq!(Target::Filter.hits("last up")[0].id, "LastUpdate");
    assert!(Target::Filter.hits("DeleteEntities").is_empty());
    assert!(Target::Change.hits("PlayerLocation").is_empty());
}

#[gpui::test]
fn navigate_filtered_rules_without_rewriting_query_until_apply(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = World::open(tmp.path()).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(Arc::new(world));
        studio
    });
    view.update_in(cx, |s, win, cx| {
        ui_language::set(0);
        s.filter.query = "xPos = 3".into();
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::Replace)), win, cx);
    });
    cx.simulate_input("biome");
    cx.simulate_keystrokes("escape enter");
    view.update_in(cx, |s, win, cx| {
        s.act(Action::Rules(Filter::Use), win, cx);
        assert_eq!(s.filter.query, "xPos = 3");
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::Replace)), win, cx);
    });
    cx.simulate_input("entities");
    cx.simulate_keystrokes("down down up enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.filter.query, "xPos = 3");
        assert!(s.editing.is_none());
        s.act(Action::Rules(Filter::Use), win, cx);
        assert_eq!(s.filter.query, "#Entities = 0");
        s.act(Action::Rules(Filter::Open), win, cx);
        s.act(Action::Rules(Filter::Pick(Pick::And)), win, cx);
    });
    cx.simulate_input("not a valid field");
    cx.simulate_keystrokes("down enter");
    view.read_with(cx, |s, _| {
        assert!(
            s.editing
                .as_ref()
                .is_some_and(|e| e.field == Field::Find(Target::Filter))
        );
    });
    cx.simulate_keystrokes("escape escape");
    view.update_in(cx, |s, win, cx| {
        assert!(s.editing.is_none());
        s.act(Action::Rules(Filter::Use), win, cx);
        assert_eq!(s.filter.query, "#Entities = 0");
        assert!(!s.busy && !s.error);
    });
}

#[gpui::test]
fn composing_a_field_name_only_selects_after_commit_and_never_writes(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = World::open(tmp.path()).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(Arc::new(world));
        studio.tools_open = true;
        studio
    });
    view.update_in(cx, |s, win, cx| {
        ui_language::set(crate::language::index("zh_CN").unwrap());
        s.tools.fields = "LastUpdate=900".into();
        s.act(Action::Fields(Change::Open), win, cx);
        s.act(Action::Fields(Change::Choose), win, cx);
        s.replace_and_mark_text_in_range(None, "删除实体", None, win, cx);
        s.type_key(&Keystroke::parse("enter").unwrap(), win, cx);
        assert!(!s.changes.as_ref().unwrap().editing_value());
        s.unmark_text(win, cx);
    });
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        let draft = s.changes.as_ref().unwrap();
        assert!(draft.editing_value() && draft.value().is_empty());
        assert_eq!(s.tools.fields, "LastUpdate=900");
        s.act(Action::Fields(Change::Value("0")), win, cx);
        s.act(Action::Fields(Change::Choose), win, cx);
    });
    cx.simulate_input("delete entities");
    cx.simulate_keystrokes("enter");
    view.update_in(cx, |s, win, cx| {
        assert_eq!(s.changes.as_ref().unwrap().value(), "0");
        s.act(Action::Fields(Change::Use), win, cx);
        assert_eq!(s.tools.fields, "LastUpdate=900,DeleteEntities=0");
        assert!(s.changes.is_none() && !s.busy && !s.error && s.writing.is_none());
        ui_language::set(0);
    });
}

#[gpui::test]
fn clicking_a_filtered_row_opens_the_matching_assignment(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("region")).unwrap();
    let world = World::open(tmp.path()).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut studio = Studio::empty(None, window, cx);
        studio.world = Some(Arc::new(world));
        studio.tools_open = true;
        studio
    });
    view.update_in(cx, |s, win, cx| {
        ui_language::set(0);
        s.tools.fields = "InhabitedTime=900,LastUpdate=42".into();
        s.act(Action::Fields(Change::Open), win, cx);
        s.act(Action::Fields(Change::Choose), win, cx);
    });
    cx.simulate_input("update");
    let bounds = view.read_with(cx, |s, _| {
        let search = &s.field_search[Target::Change as usize];
        assert_eq!(search.focused_id(), Some("LastUpdate"));
        search.scroll.0.borrow().base_handle.bounds()
    });
    assert!(bounds.size.height > px(50.));
    cx.simulate_click(bounds.origin + point(px(45.), px(24.)), Default::default());
    view.read_with(cx, |s, _| {
        let draft = s.changes.as_ref().unwrap();
        assert!(draft.editing_value());
        assert_eq!(draft.value(), "42");
        assert!(!s.busy && !s.error && s.writing.is_none());
    });
}

#[cfg(windows)]
pub(super) fn check_labels(
    win: &Window,
    target: Target,
    width: Pixels,
    locale: &str,
) -> anyhow::Result<()> {
    for hit in target.hits("") {
        let mut title = font("Segoe UI");
        title.weight = FontWeight::MEDIUM;
        let lines = label_lines(hit.label);
        let main = lines.map(|line| (line, title.clone(), hit.label_size()));
        let detail = hit
            .detail(target)
            .map(|text| (text, font("Consolas"), hit.detail_size(target)));
        for (text, face, em) in main.chain(detail) {
            let run = gpui::TextRun {
                len: text.len(),
                font: face,
                color: rgb(FG).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let actual = win
                .text_system()
                .shape_line(text.into(), em, &[run], None)
                .width;
            anyhow::ensure!(
                actual <= width - px(36.),
                "Clipped {locale} label {text} ({actual:?} in {width:?})"
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_field_search_in_every_language() -> anyhow::Result<()> {
    use anyhow::{Result, ensure};
    compact_layout::compact_async(
        "MCA_SELECTOR_SEARCH_FRAMES",
        async move |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("Isles");
            mca_selector::fixture::generate(&folder, 1, false)?;
            let world = Arc::new(World::open(&folder)?);
            let target = Target::Change;
            let slot = target as usize;
            let down = Keystroke::parse("down").unwrap();
            for (locale, lang) in LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(locale);
                        s.accept_index(world.clone());
                        if !s.tools_open {
                            s.act(Action::Tools, win, cx);
                        }
                        s.tools.fields = "LastUpdate=100".into();
                        s.act(Action::Fields(Change::Open), win, cx);
                        s.act(Action::Fields(Change::Choose), win, cx);
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let scroll = studio.read(cx).field_search[slot]
                        .scroll
                        .0
                        .borrow()
                        .base_handle
                        .clone();
                    ensure!(scroll.bounds().size.height >= px(350.));
                    for hit in target.hits("").into_iter().chain(Target::Filter.hits("")) {
                        let mut face = font("Segoe UI");
                        face.weight = FontWeight::MEDIUM;
                        let run = gpui::TextRun {
                            len: hit.label.len(),
                            font: face,
                            color: rgb(FG).into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let width = win
                            .text_system()
                            .shape_line(hit.label.into(), px(13.), &[run], None)
                            .width;
                        ensure!(
                            width <= scroll.bounds().size.width - px(44.),
                            "Clipped {} label {}",
                            lang.code,
                            hit.label
                        );
                    }
                    studio.update(cx, |s, cx| {
                        for _ in 0..CHANGES.len() {
                            s.type_key(&down, win, cx);
                        }
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    ensure!(
                        scroll.offset().y < px(0.)
                            && (scroll.offset().y + scroll.max_offset().y).abs() < px(1.)
                    );
                    ensure!(studio.read(cx).field_search[slot].focus == CHANGES.len() - 1);
                    let frame = win.render_to_image()?;
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("end-{}.png", lang.code)))?;
                    }
                    studio.update(cx, |s, cx| {
                        s.replace_text_in_range(None, title("LastUpdate"), win, cx);
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let search = &studio.read(cx).field_search[slot];
                    ensure!(
                        scroll.offset().y == px(0.) && search.focused_id() == Some("LastUpdate")
                    );
                    let frame = win.render_to_image()?;
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("match-{}.png", lang.code)))?;
                    }
                    studio.update(cx, |s, cx| {
                        s.type_key(&Keystroke::parse("enter").unwrap(), win, cx)
                    });
                    let s = studio.read(cx);
                    let draft = s.changes.as_ref().unwrap();
                    ensure!(draft.editing_value() && draft.value() == "100");
                    ensure!(
                        !s.error
                            && !s.busy
                            && s.writing.is_none()
                            && s.tools.fields == "LastUpdate=100"
                    );
                    studio.update(cx, |s, cx| s.act(Action::Fields(Change::Cancel), win, cx));
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}
