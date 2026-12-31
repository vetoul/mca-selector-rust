use super::tests::editor_fixture;
use super::*;

#[gpui::test]
fn keyboard_tabs_keep_independent_paths_and_share_the_tag_clipboard(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = editor_fixture(cx, "{payload:{levels:[{count:7},{count:17}]}}");
    // Copy the compound first, then leave Terrain on its second list entry.
    cx.simulate_keystrokes("home ctrl-c right home right end right home enter ctrl-a");
    cx.simulate_input("99");
    cx.simulate_keystrokes("escape ctrl-shift-tab");
    for layer in ["entities", "poi"] {
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(!s.error, "{}", s.status);
            assert_eq!(e.layer, layer);
            assert!(!e.doc.has_root(layer));
            assert!(e.path.is_empty() && e.selected.is_none());
            assert!(s.tags.name.is_empty() && s.tags.value.is_empty());
        });
        if layer == "entities" {
            cx.simulate_keystrokes("ctrl-shift-tab");
        }
    }
    cx.simulate_keystrokes("ctrl-v home right home right home");
    let check = |s: &Studio, layer: &str, path: &[&str], value: &str| {
        let e = s.inspector.as_ref().unwrap();
        assert!(!s.error, "{}", s.status);
        assert_eq!(e.layer, layer);
        assert_eq!(e.path, path);
        assert_eq!(e.selected.as_deref(), Some("count"));
        assert_eq!(s.tags.name, "count");
        assert_eq!(s.tags.value, value);
        assert_eq!(e.history.cursor, 1);
    };
    view.read_with(cx, |s, _| check(s, "poi", &["levels", "0"], "7"));
    cx.simulate_keystrokes("ctrl-tab ctrl-tab");
    view.read_with(cx, |s, _| {
        check(s, "region", &["sample", "payload", "levels", "1"], "17");
    });
    cx.simulate_keystrokes("ctrl-tab");
    view.update(cx, |s, _| {
        check(s, "poi", &["levels", "0"], "7");
        s.tag_action(Tool::Layer("poi"));
        assert!(s.inspector.as_ref().unwrap().root_selected());
    });
}

#[gpui::test]
fn cross_tab_history_follows_the_edit_and_cut_confirmation_stays_local(cx: &mut TestAppContext) {
    let (_tmp, view, cx) = editor_fixture(cx, "{owner:{count:7}}");
    cx.simulate_keystrokes("home ctrl-c right home ctrl-tab ctrl-v ctrl-x ctrl-tab");
    view.read_with(cx, |s, _| {
        let e = s.inspector.as_ref().unwrap();
        assert_eq!(e.layer, "poi");
        assert!(e.prompt == Some(Prompt::CutRoot));
        assert!(e.doc.has_root("poi"));
        assert_eq!(e.history.cursor, 1);
    });
    cx.simulate_keystrokes("escape");
    for (shortcut, present) in [("ctrl-z", false), ("ctrl-y", true)] {
        cx.simulate_keystrokes("ctrl-shift-tab");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.layer, "region");
            assert_eq!(e.path, ["sample", "owner"]);
            assert_eq!(e.selected.as_deref(), Some("count"));
            assert_eq!(s.tags.value, "7");
        });
        cx.simulate_keystrokes(shortcut);
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(!s.error, "{}", s.status);
            assert_eq!(e.layer, "poi");
            assert!(e.path.is_empty() && e.prompt.is_none());
            assert_eq!(e.doc.has_root("poi"), present);
            assert_eq!(e.history.cursor, usize::from(present));
        });
    }
}

#[gpui::test]
fn switching_layers_restores_one_packed_field_but_no_bulk_or_hidden_targets(
    cx: &mut TestAppContext,
) {
    let words = (0..64)
        .map(|i| format!("{i}L"))
        .collect::<Vec<_>>()
        .join(",");
    let (_tmp, view, cx) = editor_fixture(cx, &format!("{{words:[L;{words}]}}"));
    view.update(cx, |s, _| {
        let e = s.inspector.as_mut().unwrap();
        let input = &mut s.tags;
        let switch = |e: &mut Editor, input: &mut Inputs| {
            e.apply(Tool::Layer("poi"), input).unwrap();
            assert!(e.packing.is_none() && e.selected.is_none() && e.marked.count == 0);
            input.bits = "9".into();
            e.apply(Tool::Layer("region"), input).unwrap();
            assert_eq!(e.path, ["sample", "words"]);
            assert_eq!(e.packing, Some(Packing::new(5, false).unwrap()));
            assert_eq!(input.bits, "5");
        };
        e.apply(Tool::Row(0), input).unwrap();
        e.apply(Tool::Child, input).unwrap();
        input.bits = "5".into();
        e.apply(Tool::Split(false), input).unwrap();
        // Twelve 5-bit fields per padded word. Field 360 is the start of word 30.
        e.apply(Tool::Row(360), input).unwrap();
        let first = e.view.first;
        assert!(first > 0);
        input.value = "17".into();
        switch(e, input);
        assert_eq!(e.view.first, first);
        assert_eq!(e.selected.as_deref(), Some("360"));
        assert_eq!(e.marked.count, 1);
        assert_eq!(input.value, "30");

        e.apply(Tool::Mark(363, Pick::Extend), input).unwrap();
        assert_eq!(e.marked.count, 4);
        switch(e, input);
        assert!(e.selected.is_none() && e.marked.count == 0 && input.value.is_empty());
        input.value = "8".into();
        assert!(e.apply(Tool::Set, input).is_err());

        e.apply(Tool::Row(360), input).unwrap();
        e.apply(Tool::Page(2), input).unwrap();
        assert!(e.selected.is_none());
        switch(e, input);
        e.apply(Tool::Page(-2), input).unwrap();
        assert!(e.selected.is_none() && e.marked.count == 0 && input.value.is_empty());
        assert!(e.history.entries.is_empty());
    });
}

#[gpui::test]
fn switching_layers_keeps_the_search_and_rebuilds_snbt_from_the_staged_value(
    cx: &mut TestAppContext,
) {
    let (_tmp, view, cx) = editor_fixture(cx, "{firstScore:7L,nextScore:13L}");
    view.update(cx, |s, _| {
        let e = s.inspector.as_mut().unwrap();
        let input = &mut s.tags;
        input.index = "score".into();
        e.apply(Tool::Jump, input).unwrap();
        input.value = "42".into();
        e.apply(Tool::Set, input).unwrap();
        input.index = "score".into();
        e.apply(Tool::Jump, input).unwrap();
        e.apply(Tool::Snbt(true), input).unwrap();
        assert_eq!(input.value, "42L");
        input.name = "draft".into();
        input.value = "99L".into();
        e.apply(Tool::Layer("entities"), input).unwrap();
        assert!(input.index.is_empty());
        e.apply(Tool::Layer("region"), input).unwrap();
        assert!(e.snbt);
        assert_eq!(input.name, "firstScore");
        assert_eq!(input.value, "42L");
        assert_eq!(input.index, "score");
        e.apply(Tool::FindNext, input).unwrap();
        assert_eq!(input.name, "nextScore");
        assert_eq!(e.history.cursor, 1);
    });
}
