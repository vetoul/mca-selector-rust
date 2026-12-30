//! Map commands are only considered after text fields and the NBT editor
//! have handled their own shortcuts.
use super::*;

impl Studio {
    pub(super) fn accepts_repeat(&self, key: &Keystroke) -> bool {
        if let Some(edit) = &self.editing {
            return edit.accepts_repeat(key);
        }
        // Hold to navigate, adjust a value or zoom. Map panning has its own
        // frame clock. All other commands require a new physical press.
        matches!(
            key.key.as_str(),
            "up" | "down"
                | "left"
                | "right"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "tab"
                | "backspace"
                | "f3"
                | "+"
                | "="
                | "-"
        )
    }

    pub(super) fn focus_panel(&mut self, field: Field, win: &mut Window, cx: &mut Context<Self>) {
        if self.world.is_none() {
            return;
        }
        self.tools_open = field == Field::Changes;
        self.map.open = field == Field::Low;
        if self.map.open {
            self.control(Control::Section(map_controls::Section::Overlay));
        }
        self.tools.offset = None;
        self.grab = None;
        if field == Field::Query && self.builder.is_some() {
            self.rules(rule_builder::Edit::Query);
            return;
        }
        if field == Field::Changes
            && let Some(draft) = &self.changes
        {
            if draft.editing_value() || draft.command().is_some() {
                self.fields(field_editor::Edit::Command);
            }
            return;
        }
        self.edit(field);
        let panel = match field {
            // The filter group measures its own heading and action row
            // after layout. An input-only anchor would hide the heading.
            Field::Query => {
                cx.notify();
                return;
            }
            Field::Changes => ScrollPanel::Tools,
            Field::Low => ScrollPanel::View,
            _ => return,
        };
        let anchor = ScrollAnchor::for_handle(self.panel_scroll(panel).clone());
        self.jump_anchor = Some(anchor.clone());
        // The new panel needs one layout to record the anchor. GPUI applies
        // its offset on the following frame, which needs a redraw when idle.
        win.on_next_frame(move |win, cx| {
            anchor.scroll_to(win, cx);
            win.on_next_frame(|win, _| win.refresh());
        });
        cx.notify();
    }
}

pub(super) fn shortcut(key: &str, shift: bool, java: bool, mode: Combine) -> Option<Action> {
    Some(match (key, shift) {
        ("c", false) => Action::Copy,
        ("v", false) => Action::ClipboardPaste,
        ("e", true) => Action::Job(Command::Export),
        ("e", false) if java => Action::Job(Command::Save),
        ("e" | "b", false) => Action::Tag(Tool::Open),
        ("s", false) => Action::Job(Command::Save),
        ("i", true) => Action::Job(Command::Source),
        ("i", false) => Action::LoadSelection(mode),
        ("g", false) => Action::Map(Control::Focus),
        ("p", false) => Action::Screenshot,
        ("t", false) => Action::ChunkGrid,
        ("r", false) => Action::RegionGrid,
        ("0", false) => Action::Map(Control::ResetZoom),
        ("z", false) if java => Action::Map(Control::ToggleCoordinates),
        ("y", false) if java => Action::Map(Control::Markers),
        ("z", false) => Action::Undo,
        ("y", false) | ("z", true) => Action::Redo,
        ("u", false) => Action::Invert,
        ("u", true) => Action::InvertRegions,
        ("l", false) => Action::Clear,
        ("d", false) => Action::Job(Command::Delete),
        ("m", false) => Action::Job(Command::Swap),
        ("k", true) => Action::ClearCache(Scope::Dimension),
        ("k", false) => Action::ClearCache(Scope::Visible),
        ("j", false) => Action::ClearCache(Scope::Selected),
        ("f", false) => Action::FocusPanel(Field::Query),
        ("n", false) => Action::FocusPanel(Field::Changes),
        ("h", false) => Action::FocusPanel(Field::Low),
        ("," | "comma", false) => Action::Map(Control::Section(map_controls::Section::World)),
        ("o", false) => Action::Job(Command::Open),
        ("o", true) => Action::History,
        ("a", false) => Action::All,
        ("=" | "+", _) => Action::Zoom(1.4),
        ("-", _) => Action::Zoom(1. / 1.4),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn chooser_arrival_releases_hidden_text_input(cx: &mut TestAppContext) {
        use mca_selector::{query::Progress, tiles::PngBounds, world::DimensionList};
        let tmp = tempfile::tempdir().unwrap();
        for folder in ["region", "DIM-1/region"] {
            std::fs::create_dir_all(tmp.path().join(folder)).unwrap();
        }
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(Arc::new(World::open(tmp.path()).unwrap()));
            let mut selection = Selection::default();
            selection.set(0, 0, true);
            s.change(selection);
            s
        });
        for png in [true, false] {
            view.update_in(cx, |s, win, cx| {
                let response = if png {
                    let bounds =
                        PngBounds::measure(s.world.as_ref().unwrap(), &s.selected).unwrap();
                    Update::PngSize(s.selected.clone(), bounds)
                } else {
                    Update::Dimensions(
                        DimensionList::discover(tmp.path(), &Progress::default()).unwrap(),
                    )
                };
                s.busy = true;
                s.act(Action::FocusPanel(Field::Query), win, cx);
                assert!(s.editing.is_some());
                let query = s.filter.query.clone();
                s.inbox.push_back(Message::Job(Ok(response)));
                s.poll(cx);
                assert_eq!(s.png.is_some(), png);
                assert_eq!(s.dimension_picker.is_some(), !png);
                // The OS can still call the previous frame's text handler.
                s.replace_text_in_range(None, "late input", win, cx);
                assert_eq!(s.filter.query, query);
                assert!(s.selected_text_range(false, win, cx).is_none());
            });
            cx.simulate_keystrokes("escape");
        }
    }

    #[gpui::test]
    fn chooser_keys_preserve_the_selection_until_escape(cx: &mut TestAppContext) {
        use mca_selector::tiles::PngBounds;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        std::fs::create_dir_all(path.join("DIM-1/region")).unwrap();
        let world = Arc::new(World::open(&path).unwrap());
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut app = Studio::empty(None, win, cx);
            app.world = Some(world);
            app.pending.insert((app.epoch, Region(0, 0)));
            app
        });
        for java in [false, true] {
            for png in [false, true] {
                cx.simulate_keystrokes("ctrl-a");
                let selection = view.update_in(cx, |s, win, cx| {
                    s.map.java_keys = java;
                    assert_eq!(s.count, 1024);
                    let selection = s.selected.clone();
                    if png {
                        let bounds =
                            PngBounds::measure(s.world.as_ref().unwrap(), &selection).unwrap();
                        s.accept_png_size(&selection, bounds);
                    } else {
                        s.act(Action::Dimensions, win, cx);
                    }
                    assert_eq!(s.png.is_some(), png);
                    assert_eq!(s.dimension_picker.is_some(), !png);
                    selection
                });
                for key in [
                    "ctrl-l",
                    "ctrl-u",
                    "ctrl-shift-u",
                    "ctrl-z",
                    "ctrl-f",
                    "ctrl-shift-o",
                    "alt-f5",
                ] {
                    cx.simulate_keystrokes(key);
                    view.read_with(cx, |s, _| {
                        assert!(
                            Arc::ptr_eq(&s.selected, &selection),
                            "selection changed on {key}"
                        );
                        assert_eq!(s.png.is_some(), png, "{key}");
                        assert_eq!(s.dimension_picker.is_some(), !png, "{key}");
                        assert!(!s.busy && s.editing.is_none(), "{key}");
                    });
                }
                cx.simulate_keystrokes("ctrl-q");
                assert_eq!(cx.pending_prompt().unwrap().0, "Unsaved selection");
                cx.simulate_prompt_answer("Keep open");
                cx.run_until_parked();
                view.read_with(cx, |s, _| {
                    assert!(Arc::ptr_eq(&s.selected, &selection));
                    assert_eq!(s.png.is_some(), png);
                    assert_eq!(s.dimension_picker.is_some(), !png);
                });
                cx.simulate_keystrokes("down up escape ctrl-l");
                view.read_with(cx, |s, _| {
                    assert!(s.png.is_none() && s.dimension_picker.is_none());
                    assert_eq!(s.count, 0);
                });
            }
        }
    }

    #[test]
    fn shifted_commands_cannot_be_shadowed_by_plain_bindings() {
        let command = |key, shift| shortcut(key, shift, false, Combine::Add);
        assert!(matches!(
            command("i", false),
            Some(Action::LoadSelection(Combine::Add))
        ));
        assert!(matches!(
            command("i", true),
            Some(Action::Job(Command::Source))
        ));
        assert!(matches!(
            command("e", true),
            Some(Action::Job(Command::Export))
        ));
        assert!(matches!(
            command("k", false),
            Some(Action::ClearCache(Scope::Visible))
        ));
        assert!(matches!(
            command("k", true),
            Some(Action::ClearCache(Scope::Dimension))
        ));
        assert!(matches!(
            command("j", false),
            Some(Action::ClearCache(Scope::Selected))
        ));
        assert!(command("d", true).is_none());
    }
    #[test]
    fn java_bindings_are_opt_in() {
        let command = |key, java| shortcut(key, false, java, Combine::Replace);
        assert!(matches!(
            command("e", true),
            Some(Action::Job(Command::Save))
        ));
        assert!(matches!(command("e", false), Some(Action::Tag(Tool::Open))));
        assert!(matches!(
            command("z", true),
            Some(Action::Map(Control::ToggleCoordinates))
        ));
        assert!(matches!(command("z", false), Some(Action::Undo)));
        assert!(matches!(
            command("y", true),
            Some(Action::Map(Control::Markers))
        ));
        assert!(matches!(command("y", false), Some(Action::Redo)));
    }
}
