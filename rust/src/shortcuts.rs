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

    fn java_map(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Studio>, &mut VisualTestContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let world = Arc::new(World::open(&path).unwrap());
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(world);
            s.pending.insert((s.epoch, Region(0, 0)));
            s.map.java_keys = true;
            let mut selection = Selection::default();
            selection.set(1, 2, true);
            s.change(selection);
            s
        });
        (temp, view, cx)
    }

    fn worker_command(view: &Entity<Studio>, cx: &mut VisualTestContext, key: &str) {
        // Let the worker finish before advancing
        // the simulated event loop. Map reads are parked by java_map.
        let (tx, rx) = async_channel::unbounded();
        let previous = view.update(cx, |s, _| std::mem::replace(&mut s.tx, tx));
        cx.simulate_keystrokes(key);
        if key == "ctrl-o" {
            // Consent to open another world, then cancel in the file dialog.
            // The unsaved selection must survive unless a world actually opens.
            assert!(cx.has_pending_prompt());
            cx.simulate_prompt_answer("Discard selection");
            cx.run_until_parked();
        }
        view.update(cx, |s, cx| {
            assert!(s.busy, "{key}");
            s.tx = previous;
            s.inbox.push_back(rx.recv_blocking().unwrap());
            s.poll(cx);
            assert!(!s.busy && !s.error, "{key}: {}", s.status);
            cx.notify();
        });
        cx.run_until_parked();
    }

    // Isolate SQLite in a child process without changing the environment
    // of other GPUI tests running at the same time.
    fn isolated_profile(test: &str, database: &str) -> bool {
        const CHILD: &str = "MCA_SELECTOR_SHORTCUT_TEST_DIR";
        if let Some(dir) = std::env::var_os(CHILD) {
            assert_eq!(std::env::var_os("LOCALAPPDATA"), Some(dir));
            return true;
        }
        let tmp = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!("desktop::shortcuts::tests::{test}"))
            .arg("--nocapture")
            .env("LOCALAPPDATA", tmp.path())
            .env("APPDATA", tmp.path())
            .env(CHILD, tmp.path())
            .output()
            .unwrap();
        assert!(
            result.status.success() && tmp.path().join("MCA Selector").join(database).is_file(),
            "{result:?}"
        );
        false
    }

    #[gpui::test]
    fn java_cache_shortcuts_clear_only_the_requested_rows(cx: &mut TestAppContext) {
        use mca_selector::{
            fixture,
            region::Writer,
            tiles::{Tiles, cache_path},
        };
        if !isolated_profile(
            "java_cache_shortcuts_clear_only_the_requested_rows",
            "tiles.sqlite",
        ) {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("world");
        let layers = path.join("region");
        std::fs::create_dir_all(&layers).unwrap();
        let visible = Region(0, 0);
        let selected = Region(-64, 0);
        let other = Region(64, 0);
        for r in [visible, selected, other] {
            let mut writer = Writer::create(&layers.join(r.name())).unwrap();
            writer
                .push(0, 42, &fixture::chunk(r.0 * 32, 0, true).unwrap())
                .unwrap();
            writer.finish().unwrap();
        }
        let world = Arc::new(World::open(&path).unwrap());
        let db = cache_path().unwrap();
        let cache = Tiles::open_world(&world, &db, Display::default()).unwrap();
        for &r in world.regions.keys() {
            cache.tile(r).unwrap();
        }
        let sql = rusqlite::Connection::open(db).unwrap();
        let cached = || {
            sql.prepare("SELECT x FROM tiles ORDER BY x")
                .unwrap()
                .query_map([], |row| row.get::<_, i32>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(cached(), [-64, 0, 64]);
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(world);
            s.map.java_keys = true;
            s.camera = Camera::default();
            s.pending.insert((s.epoch, visible));
            let mut selection = Selection::default();
            selection.set(selected.0 * 32, 0, true);
            s.change(selection);
            s
        });
        for (key, expected) in [
            ("ctrl-j", &[0, 64][..]),
            ("ctrl-k", &[64][..]),
            ("ctrl-shift-k", &[][..]),
        ] {
            cx.simulate_keystrokes(key);
            view.update(cx, |s, cx| {
                assert!(matches!(s.cache_clear, CacheClear::Waiting(..)), "{key}");
                // Start the real worker. Park automatic redraws between
                // clears so that they cannot repopulate the inspected rows.
                let (tx, rx) = async_channel::unbounded();
                let previous = std::mem::replace(&mut s.tx, tx);
                s.pending.clear();
                s.poll_cache_clear();
                s.tx = previous;
                s.inbox.push_back(rx.recv_blocking().unwrap());
                s.poll(cx);
                assert!(!s.busy && !s.error, "{key}: {}", s.status);
                assert!(matches!(s.cache_clear, CacheClear::Idle));
                assert_eq!(cached(), expected, "{key}");
                assert!(s.selected.contains(selected.0 * 32, 0));
                s.pending.insert((s.epoch, visible));
            });
        }
    }

    #[gpui::test]
    fn java_copy_and_paste_across_windows(cx: &mut TestAppContext) {
        if !isolated_profile("java_copy_and_paste_across_windows", "clipboard.sqlite") {
            return;
        }
        let (_source, first, a) = java_map(cx);
        worker_command(&first, a, "ctrl-c");
        let owner = first.read_with(a, |s, _| s.world.as_ref().unwrap().base.clone());
        assert!(owner.ends_with("world"));
        let (_dest, second, b) = java_map(cx);
        second.update(b, |s, _| {
            assert_ne!(s.world.as_ref().unwrap().base, owner);
            assert!(s.tools.clipboard.is_none());
            s.camera.x = 32.5;
            s.camera.z = 3.5;
        });
        worker_command(&second, b, "ctrl-v");
        second.read_with(b, |s, _| {
            let clip = s.tools.clipboard.as_ref().unwrap();
            assert_eq!(clip.source_base(), owner);
            assert_eq!(clip.count, 1);
            assert!(clip.chunks.contains(1, 2));
            assert_eq!(s.tools.offset, Some((31, 1)));
            assert!(s.tools_open && s.can_import());
        });
        b.simulate_keystrokes("left");
        second.read_with(b, |s, _| assert!(!s.can_import()));
        b.simulate_keystrokes("right down");
        second.read_with(b, |s, _| {
            assert!(s.can_import());
            assert_eq!(s.tools.offset, Some((31, 2)));
        });
        b.simulate_keystrokes("escape");
        second.read_with(b, |s, _| {
            assert!(s.tools.offset.is_none() && !s.busy);
            assert_eq!(s.count, 1);
            assert!(s.selected.contains(1, 2));
        });
    }

    #[cfg(windows)]
    #[gpui::test]
    #[ignore = "requires Python and native Windows file dialogs on a private desktop"]
    fn java_file_dialogs_cancel_without_losing_selection(cx: &mut TestAppContext) {
        // RFD creates native dialogs on worker threads. The driver runs this
        // test on a private desktop and closes only the expected child dialogs.
        const CHILD: &str = "MCA_SELECTOR_DIALOG_DESKTOP";
        let Some(dir) = std::env::var_os(CHILD) else {
            let driver = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../scripts/verify_dialogs.py");
            let status = std::process::Command::new("python")
                .args(["-B", "-X", "utf8"])
                .arg(driver)
                .arg(std::env::current_exe().unwrap())
                .status()
                .unwrap();
            assert!(status.success(), "dialog check failed: {status}");
            return;
        };
        assert_eq!(std::env::var_os("LOCALAPPDATA").as_ref(), Some(&dir));
        let root = std::path::PathBuf::from(dir);
        assert_eq!(std::env::current_dir().unwrap(), root);
        let (_temp, view, cx) = java_map(cx);
        let (world, selection) = view.update(cx, |s, _| {
            let mut pair = Selection::default();
            pair.set(1, 2, true);
            pair.set(2, 3, true);
            s.change(pair);
            let world = s.world.clone().unwrap();
            s.tools.saves_folder = Some(world.base.clone().into());
            (world, s.selected.clone())
        });
        for key in [
            "ctrl-o",
            "ctrl-shift-i",
            "ctrl-i",
            "ctrl-e",
            "ctrl-shift-e",
            "ctrl-d",
            "ctrl-m",
        ] {
            worker_command(&view, cx, key);
            view.read_with(cx, |s, _| {
                assert_eq!(s.status, "Ready", "{key}");
                assert!(s.scan.is_none() && s.writing.is_none(), "{key}");
                assert!(
                    s.opening_from.is_none() && s.tools.clipboard.is_none(),
                    "{key}"
                );
                assert!(Arc::ptr_eq(s.world.as_ref().unwrap(), &world), "{key}");
                assert_eq!(s.selected, selection, "{key}");
                assert!(s.unsaved_selection(), "{key}");
                assert_eq!(s.count, 2, "{key}");
            });
        }
        // An exact test filter that fails to match would also exit successfully.
        std::fs::File::create_new(root.join("completed")).unwrap();
    }

    #[gpui::test]
    fn java_navigation_keeps_the_selection_and_each_grid_independent(cx: &mut TestAppContext) {
        use map_controls::Section;
        let (_temp, view, cx) = java_map(cx);
        let state = |cx: &mut VisualTestContext| {
            view.read_with(cx, |s, _| {
                assert_eq!(s.count, 1);
                assert!(s.selected.contains(1, 2));
                (s.grid.chunks, s.grid.regions, s.map.structures)
            })
        };
        let (chunks, regions, markers) = state(cx);
        cx.simulate_keystrokes("ctrl-t");
        assert_eq!(state(cx), (!chunks, regions, markers));
        cx.simulate_keystrokes("ctrl-r");
        assert_eq!(state(cx), (!chunks, !regions, markers));
        cx.simulate_keystrokes("ctrl-y");
        assert_eq!(state(cx), (!chunks, !regions, !markers));
        cx.simulate_keystrokes("ctrl-,");
        view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == Section::World)
        });
        cx.simulate_keystrokes("e");
        view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == Section::Style)
        });
        view.update(cx, |s, _| {
            // Crossing the overview threshold invalidates the parked terrain
            // request in java_map. Render headers at every zoom so no Rayon
            // worker can wake the single-threaded GPUI test scheduler.
            s.map.style.level = 1;
            s.camera.scale = 0.03125;
        });
        cx.simulate_keystrokes("ctrl-g");
        cx.simulate_input("c -1 3");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == Section::Map);
            assert_eq!((s.camera.x, s.camera.z), (-0.5, 3.5));
            assert_eq!(s.camera.scale, 0.03125);
        });
        cx.simulate_keystrokes("ctrl-g");
        cx.simulate_input("r 1 -2");
        cx.simulate_keystrokes("shift-enter");
        view.read_with(cx, |s, _| {
            assert_eq!((s.camera.x, s.camera.z), (48., -48.));
            assert_eq!(s.camera.scale, 16.);
        });
        cx.simulate_keystrokes("ctrl-=");
        let scale = view.read_with(cx, |s, _| s.camera.scale);
        assert!(scale > 16.);
        cx.simulate_keystrokes("ctrl-g");
        cx.simulate_input("-17 4");
        cx.simulate_keystrokes("shift-enter");
        view.read_with(cx, |s, _| {
            assert_eq!((s.camera.x, s.camera.z), (-17. / 16., 0.25));
            assert_eq!(s.camera.scale, scale);
        });
        cx.simulate_keystrokes("ctrl-0");
        view.read_with(cx, |s, _| assert_eq!(s.camera.scale, 16.));
        cx.simulate_keystrokes("ctrl-y ctrl-t ctrl-r");
        assert_eq!(state(cx), (chunks, regions, markers));
        view.read_with(cx, |s, _| assert_eq!(s.batches, 0));
    }

    #[gpui::test]
    fn java_panel_shortcuts_route_edits_before_selection_commands(cx: &mut TestAppContext) {
        let (_temp, view, cx) = java_map(cx);
        for (key, field) in [
            ("ctrl-f", Field::Query),
            ("ctrl-n", Field::Changes),
            ("ctrl-h", Field::Low),
        ] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |s, _| {
                assert!(
                    s.editing.as_ref().is_some_and(|e| e.field == field),
                    "{key}"
                );
            });
            cx.simulate_keystrokes("ctrl-a escape");
            view.read_with(cx, |s, _| {
                assert!(s.editing.is_none());
                assert_eq!(s.count, 1);
            });
        }
        cx.simulate_keystrokes("ctrl-shift-u");
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 1023);
            assert!(!s.selected.inverted && !s.selected.contains(1, 2));
        });
        cx.simulate_keystrokes("ctrl-u");
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 1);
            assert!(s.selected.inverted && s.selected.contains(1, 2));
        });
        cx.simulate_keystrokes("ctrl-l");
        view.read_with(cx, |s, _| {
            assert_eq!(s.count, 0);
            assert!(!s.selected.inverted && s.selected.regions.is_empty());
        });
    }

    #[gpui::test]
    fn java_overlay_shortcuts_skip_disabled_ranges_and_return_to_terrain(cx: &mut TestAppContext) {
        use mca_selector::overlay::{Metric, Overlay};
        let (_temp, view, cx) = java_map(cx);
        view.update(cx, |s, _| {
            // Each preset invalidates the terrain. Stay in the overview so
            // Rayon workers cannot race GPUI's single-threaded test clock.
            s.camera.scale = viewport::TERRAIN_SCALE / 2.;
            for high in ["1 hour", "2 hours", "3 hours"] {
                s.map.high = high.into();
                s.map.remember().unwrap();
            }
            s.map.presets.toggle(1);
            s.map
                .install(Overlay::preset(Metric::Blocks), "stone".into());
            s.map.remember().unwrap();
            s.map.active = false;
        });
        cx.simulate_keystrokes("n");
        view.read_with(cx, |s, _| {
            assert!(s.map.active && s.map.overlay.high == 72000)
        });
        cx.simulate_keystrokes("o");
        view.read_with(cx, |s, _| assert_eq!(s.map.overlay.high, 216000));
        cx.simulate_keystrokes("n");
        view.read_with(cx, |s, _| {
            assert_eq!(s.map.overlay.metric, Metric::Blocks);
            assert_eq!(s.map.data, "stone");
        });
        cx.simulate_keystrokes("n o");
        view.read_with(cx, |s, _| {
            assert!(!s.map.active);
            assert_eq!(s.count, 1);
        });
    }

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
